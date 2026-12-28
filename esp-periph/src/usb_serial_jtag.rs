//! USB Serial/JTAG controller: the console on every module with a USB port.
use crate::device::{Device, WriteEffect};
use crate::regram::RegRam;
use emu_core::ClockDomain;

// ------------------------------------------------------------------ USB Serial/JTAG
/// the USB full-speed bulk packet size the Serial/JTAG device presents to the host
pub const USB_PACKET: usize = 64;
/// Host bytes waiting for the guest at most, counting `RX_PACKET_COST` more per packet: a host
/// that sends faster than the firmware reads (a page's `bytes` messages, a long `--serial`) would
/// otherwise grow the queue without limit. 256 KiB holds about 2.7 of the page's largest messages
/// (64 KiB of bytes is 1024 packets, 96 KiB with their cost).
pub const RX_QUEUE_MAX: usize = 256 * 1024;
/// The bookkeeping a queued packet costs besides its bytes: its `Vec` and the allocation.
pub const RX_PACKET_COST: usize = 32;

pub struct UsbSerialJtag {
    pub connected: bool,          // emulate a host: SOF every 1 ms
    sof_period: u64,
    pub dbg: bool,
    pub sof_count: u64,
    sof_acc: u64,
    pub tx_fifo: Vec<u8>,         // bytes written since last WR_DONE
    pub tx_out: Vec<u8>,          // flushed bytes for the host
    pub rx: std::collections::VecDeque<u8>,
    pub int_raw: u32, pub int_ena: u32, pub conf0: u32,
    /// host bytes not yet in the FIFO, one USB packet each
    pub rx_packets: std::collections::VecDeque<Vec<u8>>,
    /// what `rx_packets` holds, with `RX_PACKET_COST` per packet (bounded by `RX_QUEUE_MAX`)
    pub rx_queued: usize,
    /// host bytes dropped because `rx_packets` was full; USB has no overrun flag to raise
    pub rx_dropped: u64,
    ram: RegRam,
}
impl UsbSerialJtag {
    pub fn new(cpu_hz: u64) -> Self { UsbSerialJtag { sof_period: cpu_hz / 4000, connected: true, dbg: false, sof_count: 0, sof_acc: 0, tx_fifo: Vec::new(), tx_out: Vec::new(), rx_packets: Default::default(), rx_queued: 0, rx_dropped: 0, rx: Default::default(), int_raw: 0, int_ena: 0, conf0: 0, ram: RegRam::new() } }
    /// advance by CPU cycles; raise SOF interrupt every 1 ms of emulated time. A tick over several
    /// periods (an idle machine's skip) leaves only the part of the last one: no backlog of raises.
    pub fn tick(&mut self, cycles: u64) { if !self.connected { return; } self.sof_acc += cycles; if self.sof_acc >= self.sof_period { if self.dbg { self.sof_count += self.sof_acc / self.sof_period; } self.sof_acc %= self.sof_period; self.int_raw |= 1 << 1; } /* 4x per tick: HWCDC's tick hook clears it each tick */ }
    /// CPU cycles until the next SOF, while its interrupt (INT_ENA bit 1) is enabled: only then can it
    /// wake a core. Not a `next_deadline`: the SOF is raised at the end of the round it falls in.
    pub fn sof_due(&self) -> Option<u64> { (self.connected && self.int_ena & 1 << 1 != 0).then(|| self.sof_period - self.sof_acc) }
    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x0 => { let b = self.rx.pop_front().map(|b| b as u32).unwrap_or(0); self.present_packet(); b }
            0x4 => (1 << 1) | if self.rx.is_empty() { 0 } else { 1 << 2 },
            0x8 => { if self.dbg { eprintln!("[usb] int_raw read -> {:#x}", self.raw()); } self.raw() }
            0xc => { if self.dbg { eprintln!("[usb] int_st read -> {:#x} (ena {:#x})", self.raw() & self.int_ena, self.int_ena); } self.raw() & self.int_ena }
            0x10 => self.int_ena,
            0x18 => self.conf0,
            _ => self.ram.read(off),
        }
    }
    pub fn write(&mut self, off: u32, v: u32) {
        match off {
            0x0 => { self.tx_fifo.push(v as u8); if self.tx_fifo.len() >= 64 { self.flush(); } }
            0x4 => if v & 1 != 0 { self.flush(); },
            0x10 => { if self.dbg && v != self.int_ena { eprintln!("[usb] int_ena {:#x} -> {:#x} (raw {:#x}, fifo {} bytes)", self.int_ena, v, self.raw(), self.tx_fifo.len()); } self.int_ena = v }
            0x14 => { if self.dbg && v & !2 != 0 { eprintln!("[usb] int_clr {:#x} (raw before {:#x})", v, self.raw()); } self.int_raw &= !v; }
            0x18 => self.conf0 = v,
            _ => self.ram.write(off, v),
        }
    }
    fn flush(&mut self) { if self.dbg { eprintln!("[usb] flush {} bytes: {:?}", self.tx_fifo.len(), String::from_utf8_lossy(&self.tx_fifo)); } self.tx_out.extend_from_slice(&self.tx_fifo); self.tx_fifo.clear(); self.int_raw |= 1 << 3; }
    fn raw(&self) -> u32 { self.int_raw }
    /// Bytes from the host. The interface is USB: a transfer arrives as packets of at most 64
    /// bytes, and `SERIAL_OUT_RECV_PKT` is raised once per packet. Drivers rely on that —
    /// Arduino's HWCDC drains up to 64 bytes per interrupt and never polls the FIFO afterwards,
    /// so a single interrupt for a longer line left its tail stranded and the line's newline
    /// never arrived (found with a 66-byte JSON action; every committed script action is
    /// shorter). The bytes queue as packets and the next packet's interrupt follows the
    /// previous one being read out. Past `RX_QUEUE_MAX` the rest of a transfer is dropped
    /// (`rx_dropped`): none of the hosts that send here (the page, scripts, `--serial`, Cooja)
    /// can be told to wait.
    pub fn host_input(&mut self, data: &[u8]) {
        for (i, chunk) in data.chunks(USB_PACKET).enumerate() {
            let cost = chunk.len() + RX_PACKET_COST;
            if self.rx_queued + cost > RX_QUEUE_MAX { self.rx_dropped += (data.len() - i * USB_PACKET) as u64; break; }
            self.rx_queued += cost; self.rx_packets.push_back(chunk.to_vec());
        }
        self.present_packet();
    }
    /// Move the next packet into the FIFO and raise RECV_PKT for it, once the FIFO is empty. The
    /// queue gives back its room once a burst is read out.
    fn present_packet(&mut self) {
        if self.rx.is_empty() { if let Some(p) = self.rx_packets.pop_front() {
            self.rx_queued = self.rx_queued.saturating_sub(p.len() + RX_PACKET_COST); self.rx.extend(p); self.int_raw |= 1 << 2;
            if self.rx_packets.is_empty() && self.rx_packets.capacity() > 64 { self.rx_packets.shrink_to(64); }
        } }
    }
    pub fn irq(&self) -> bool { self.raw() & self.int_ena != 0 }
    /// The end-of-run line, when host bytes were dropped (`rx_dropped`); nothing otherwise.
    pub fn report(&self) -> Option<String> {
        (self.rx_dropped > 0).then(|| format!("[emu] usb-serial-jtag: {} host bytes dropped, the guest did not read them in time", self.rx_dropped))
    }
}

impl Device for UsbSerialJtag {
    fn read(&mut self, off: u32) -> u32 { UsbSerialJtag::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { UsbSerialJtag::write(self, off, v); WriteEffect::NONE }
    fn irq_sources(&self) -> u64 { self.irq() as u64 }
    fn clock(&self) -> Option<ClockDomain> { Some(ClockDomain::Cpu) }
    fn tick(&mut self, cycles: u64) { UsbSerialJtag::tick(self, cycles) }
    fn debug(&mut self, on: bool) { self.dbg = on; }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One long tick leaves what the same time in short ones does: the raised bit, and the next SOF
    /// at the same distance.
    #[test]
    fn a_long_tick_leaves_the_sof_phase_of_short_ones() {
        let (mut long, mut short) = (UsbSerialJtag::new(160_000_000), UsbSerialJtag::new(160_000_000));
        assert_eq!(long.sof_due(), None, "nothing to wake for with the interrupt off");
        for u in [&mut long, &mut short] { u.write(0x10, 1 << 1); }
        assert_eq!(long.sof_due(), Some(40_000));
        long.tick(1_000_000 + 64);
        for _ in 0..1_000_064 / 64 { short.tick(64); }
        assert_eq!((long.sof_due(), long.int_raw), (short.sof_due(), short.int_raw));
        long.write(0x14, 1 << 1);
        long.tick(64);
        assert!(!long.irq(), "no backlog of start-of-frame interrupts");
    }

    /// A host that writes faster than the firmware reads fills the queue up to `RX_QUEUE_MAX`,
    /// counting each packet's cost; the rest is dropped and counted. What was queued comes out in
    /// order, a packet at a time, and the queue gives its memory back once it is read out.
    #[test]
    fn host_input_is_bounded_and_drained_in_order() {
        let mut u = UsbSerialJtag::new(160_000_000);
        let fits = RX_QUEUE_MAX / (1 + RX_PACKET_COST);
        for i in 0..fits + 1000 { u.host_input(&[i as u8]); }
        assert_eq!(u.rx_packets.len(), fits, "the first packet went into the FIFO, these wait");
        assert!(u.rx_queued <= RX_QUEUE_MAX);
        assert_eq!(u.rx_dropped, 1000 - 1);
        let mut u = UsbSerialJtag::new(160_000_000);
        let data: Vec<u8> = (0..RX_QUEUE_MAX * 2).map(|i| (i * 7) as u8).collect();
        u.host_input(&data);
        let kept = (RX_QUEUE_MAX / (USB_PACKET + RX_PACKET_COST)) * USB_PACKET;
        assert_eq!(u.rx_dropped, (data.len() - kept) as u64);
        let mut got = Vec::new();
        while u.read(0x4) & (1 << 2) != 0 { got.push(u.read(0) as u8); }
        assert_eq!(got, data[..kept], "the queued bytes, in order");
        assert_eq!((u.rx_queued, u.rx_packets.len()), (0, 0));
        assert!(u.rx_packets.capacity() <= 64, "capacity {} kept after the burst", u.rx_packets.capacity());
        u.host_input(b"again");
        assert_eq!(u.read(0), b'a' as u32, "room again once read out");
    }
}
