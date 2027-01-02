//! UART: TX to the host console, RX from it through the 128-byte receive FIFO; the transmit
//! side reads as idle (its FIFO count is 0 and TXFIFO_EMPTY/TX_DONE stay raised). The register
//! map differs a little between the chips — field widths, where rxfifo_rst sits — so the chip
//! crate picks a [`UartLayout`].
use std::collections::VecDeque;
use crate::device::{Device, WriteEffect};
use crate::regram::RegRam;

const RX_FIFO_SIZE: usize = 128;
/// Host bytes held back for the line rate (`Uart::host_input_queued`), beyond what the FIFO holds. esptool waits for
/// each reply, so one packet is the most it ever has outstanding: a 16 KiB flash block, at worst doubled by SLIP
/// escaping, plus its header. A host that can wait asks `input_room` first and never reaches it.
const HOST_QUEUE_MAX: usize = 64 * 1024;
/// Bytes still on a link's wire (`Uart::link_input`): 91 s at 115200 baud. The transmitter here sends without line rate,
/// so firmware that writes faster than its baud would grow it without limit.
pub const LINK_QUEUE_MAX: usize = 1 << 20;
const INT_RXFIFO_FULL: u32 = 1 << 0;
const INT_TXFIFO_EMPTY: u32 = 1 << 1;
pub const INT_FRM_ERR: u32 = 1 << 3;
const INT_RXFIFO_OVF: u32 = 1 << 4;
/// RXFIFO_TOUT (bit 8 on every map). The IDF / Arduino drivers rely on it to pick up short messages below
/// rxfifo_full_thrhd (a one-character command). Where the layout names the timeout registers (`ToutRegs`), it is
/// raised as on the boards measured in docs/evidence/uart-rx-timeout: once rx_tout_en is set and rx_tout_thrhd has
/// passed since the last byte entered the FIFO while bytes are still in it. It is a level from then on: INT_CLR does
/// not take it down while those bytes wait, a read that leaves bytes does not restart the count, and only the next
/// byte does. With rx_tout_thrhd = 0 and rx_tout_en set it is raised at once, empty FIFO or not. Without
/// `ToutRegs` (the S31) it is raised while the FIFO holds bytes, with no idle delay.
const INT_RXFIFO_TOUT: u32 = 1 << 8;
const INT_TX_DONE: u32 = 1 << 14;
/// TXFIFO_EMPTY and TX_DONE: always true here, so INT_CLR cannot take them down.
const INT_ALWAYS: u32 = INT_TXFIFO_EMPTY | INT_TX_DONE;

/// What differs between the chips' UART register maps (IDF `uart_reg.h` per chip).
#[derive(Clone, Copy, Debug)]
pub struct UartLayout {
    /// CONF1 rxfifo_full_thrhd: mask of the field at bit 0; txfifo_empty_thrhd starts right above it
    pub thrhd_mask: u32,
    /// CONF0 (CONF0_SYNC on the C6) rxfifo_rst bit
    pub rxfifo_rst: u32,
    /// STATUS rxfifo_cnt: mask of the field at bit 0
    pub rxfifo_cnt_mask: u32,
    /// CONF0 autobaud_en bit, or 0 where the autobaud detector is not modelled. The mask ROM's UART download mode
    /// polls RXD_CNT (0x30) for edges and derives the divisor from LOWPULSE/HIGHPULSE (0x28/0x2c).
    pub autobaud_en: u32,
    /// Offset of LOWPULSE; HIGHPULSE and RXD_CNT follow at +4 and +8 (0x28 on S3/C3, 0x7c on C6).
    pub autobaud_regs: u32,
    /// UART core clock the ROM runs the detector on when it is not in CLK_CONF (0x78), as on the C6 (PCR); 0 = CLK_CONF.
    pub autobaud_clock_hz: u32,
    /// UART_REG_UPDATE is bit 31 of UART_ID_REG (0x80), as on the S3 and C3. Software sets it to move the configuration into
    /// the core clock domain and spins until hardware clears it; the C6 and later have it in a register of its own (0x98).
    pub reg_update_in_id: bool,
    /// CONF0 (CONF0_SYNC on the C6 and later) at reset: 8 data bits (BIT_NUM 3, bits 3:2) and 1 stop bit (STOP_BIT_NUM 1,
    /// bits 5:4) on every chip, plus the chip's clock bits. ESP-IDF's driver reads the frame format back to turn a timeout
    /// in symbols into bits (`uart_hal_get_symb_len`), in `uart_driver_install` too, which IDF's examples call before
    /// `uart_param_config`: with 0 here a symbol was 7 bits, not 10. ESP-IDF v5.5.5
    /// `components/soc/<chip>/register/soc/uart_reg.h` (the P4's under `register/hw_ver1/soc` and `register/hw_ver3/soc`);
    /// v4.4.8 `components/soc/<chip>/include/soc/uart_reg.h` has the same values for the ESP32, S3 and C3:
    /// - ESP32: 0x0800001c, TICK_REF_ALWAYS_ON (bit 27) set.
    /// - ESP32-S3, C3: 0x1000001c, MEM_CLK_EN (bit 28) set.
    /// - ESP32-C6: 0x0010001c, MEM_CLK_EN (bit 20) set; on the C5, the P4 (both versions) and the S31 (v6.1) that bit resets to 0.
    pub conf0_reset: u32,
    /// The receive-timeout registers, or None to keep RXFIFO_TOUT raised while the FIFO holds bytes.
    pub rx_tout: Option<ToutRegs>,
}
impl UartLayout {
    pub const S3: UartLayout = UartLayout { thrhd_mask: 0x3ff, rxfifo_rst: 1 << 17, rxfifo_cnt_mask: 0x3ff, autobaud_en: 1 << 27, autobaud_regs: 0x28, autobaud_clock_hz: 0, reg_update_in_id: true, conf0_reset: 0x1000_001c, rx_tout: Some(ToutRegs::S3) };
    pub const C3: UartLayout = UartLayout { thrhd_mask: 0x1ff, rxfifo_rst: 1 << 17, rxfifo_cnt_mask: 0x3ff, autobaud_en: 1 << 27, autobaud_regs: 0x28, autobaud_clock_hz: 0, reg_update_in_id: true, conf0_reset: 0x1000_001c, rx_tout: Some(ToutRegs::C3) };
    pub const C6: UartLayout = UartLayout { thrhd_mask: 0xff, rxfifo_rst: 1 << 22, rxfifo_cnt_mask: 0xff, autobaud_en: 1 << 19, autobaud_regs: 0x7c, autobaud_clock_hz: 40_000_000, reg_update_in_id: false, conf0_reset: 0x0010_001c, rx_tout: Some(ToutRegs::C6) };
    /// The C5 and the P4: the C6's map, with MEM_CLK_EN clear at reset.
    pub const C5: UartLayout = UartLayout { conf0_reset: 0x1c, ..UartLayout::C6 };
}

/// Where rx_tout_en and rx_tout_thrhd sit, and the threshold's unit.
/// ESP-IDF v5.5.5 `components/soc/<chip>/register/soc/uart_reg.h` (the v4.4.8 headers have the same fields):
/// - ESP32: CONF1 (0x24) RX_TOUT_EN bit 31, RX_TOUT_THRHD bits 30:24, MEM_CONF (0x58) RX_TOUT_THRHD_H3 bits 20:18
///   (the threshold's bits 9:7, which IDF never writes); both reset to 0.
/// - ESP32-S3: CONF1 RX_TOUT_EN bit 23; MEM_CONF (0x60) RX_TOUT_THRHD bits 26:17, reset 10.
/// - ESP32-C3: CONF1 RX_TOUT_EN bit 21; MEM_CONF (0x60) RX_TOUT_THRHD bits 25:16, reset 10.
/// - ESP32-C6, and the C5 and P4 that use its map: TOUT_CONF_SYNC (0x64) RX_TOUT_EN bit 0, RX_TOUT_THRHD bits 11:2,
///   reset 10 (esp32c5 and esp32p4/register/hw_ver*/soc/uart_reg.h have the same register).
///
/// The unit is one bit time on the S3, C3 and C6 (the C5 header says so), and eight on the classic chip when its UART
/// runs from APB: `uart_ll_set_rx_tout` stores (bits + 7) / 8 there, and the boards agree (evidence above). From
/// REF_TICK (CONF0.tick_ref_always_on, bit 27, clear) `uart_ll_set_rx_tout` stores bits x 8 instead ("Hardware issue
/// workaround"), assuming a unit of an eighth of a bit time. Two boards measured it otherwise: one unit is a tenth of
/// CLKDIV's integer part in REF_TICK (1 MHz) cycles, so TOUT rose thr x int / 10 us after a single byte (threshold
/// 8 to 128 at 9600, 19200, 57600 and 115200 baud: the formula within 0.1 bit time; rounded to an eighth of a bit
/// time, the model within 0.13). After a burst it rose about 0.6 bit time earlier (thr 80 at 115200: 6.8).
/// Arduino-ESP32 3.x clocks every classic UART at or below 250000 baud from REF_TICK (`esp32-hal-uart.c`, 3.3.4
/// `:851-853`), so `Serial`'s one-symbol timeout is 80: 7.4 bit times at 115200 (CLKDIV 8 + 10/16), not 10 nor 640.
#[derive(Clone, Copy, Debug)]
pub struct ToutRegs {
    /// Offset and bit of rx_tout_en.
    pub en: (u32, u32),
    /// Offset, shift and mask of rx_tout_thrhd.
    pub thr: (u32, u32, u32),
    /// Offset, shift and mask of further high threshold bits (the classic chip's RX_TOUT_THRHD_H3); mask 0: none.
    pub thr_high: (u32, u32, u32),
    /// Eighths of a bit time per threshold unit.
    pub eighths_per_unit: u64,
    /// Offset and bit that select the APB clock; while it is clear the unit is a tenth of CLKDIV's integer part in
    /// source-clock cycles (the classic chip's REF_TICK). Bit 0: no such select.
    pub apb_select: (u32, u32),
    /// rx_tout_thrhd's reset value.
    pub reset: u32,
}
impl ToutRegs {
    pub const ESP32: ToutRegs = ToutRegs { en: (0x24, 1 << 31), thr: (0x24, 24, 0x7f), thr_high: (0x58, 18, 7), eighths_per_unit: 64, apb_select: (0x20, 1 << 27), reset: 0 };
    pub const S3: ToutRegs = ToutRegs { en: (0x24, 1 << 23), thr: (0x60, 17, 0x3ff), thr_high: (0, 0, 0), eighths_per_unit: 8, apb_select: (0, 0), reset: 10 };
    pub const C3: ToutRegs = ToutRegs { en: (0x24, 1 << 21), thr: (0x60, 16, 0x3ff), thr_high: (0, 0, 0), eighths_per_unit: 8, apb_select: (0, 0), reset: 10 };
    pub const C6: ToutRegs = ToutRegs { en: (0x64, 1), thr: (0x64, 2, 0x3ff), thr_high: (0, 0, 0), eighths_per_unit: 8, apb_select: (0, 0), reset: 10 };
}

// ------------------------------------------------------------------ UART
/// `idle` is the time since the last byte entered the FIFO, in CPU cycles x 8 x baud (eighths of a bit time times the
/// CPU clock, so a baud change counts the bits already waited at the old rate), and only advances while
/// `tout_counting`: the timeout is enabled, bytes wait and it has not yet expired (`tout_expired`).
pub struct Uart { pub tx_out: Vec<u8>, pub int_raw: u32, pub int_ena: u32, layout: UartLayout, rx: VecDeque<u8>, ram: RegRam, edges: u32, queue: VecDeque<u8>, credit: u64, link: VecDeque<u8>, link_credit: u64, idle: u64, tout_counting: bool, tout_expired: bool }
impl Uart {
    pub fn new(layout: UartLayout) -> Self {
        let mut ram = RegRam::new();
        ram.write(0x20, layout.conf0_reset);
        if let Some(t) = layout.rx_tout { ram.write(t.thr.0, t.reset << t.thr.1); }
        Uart { tx_out: Vec::new(), int_raw: INT_ALWAYS, int_ena: 0, layout, rx: VecDeque::new(), ram, edges: 0, queue: VecDeque::new(), credit: 0, link: VecDeque::new(), link_credit: 0, idle: 0, tout_counting: false, tout_expired: false }
    }
    /// Bytes from the host into the receive FIFO; what does not fit is dropped and flagged RXFIFO_OVF.
    pub fn host_input(&mut self, data: &[u8]) {
        if self.autobaud_on() { self.edges = self.edges.saturating_add(9 * data.len() as u32).min(0x3ff); }
        let before = self.rx.len();
        for &b in data {
            if self.rx.len() >= RX_FIFO_SIZE { self.int_raw |= INT_RXFIFO_OVF; break; }
            self.rx.push_back(b);
        }
        if self.rx.len() > before { self.byte_arrived(0); }
        self.refresh_rx_full();
    }
    /// Bytes injected by the host (a console, esptool through a bridge). The host has no line rate and can send far more
    /// than the 128-byte FIFO holds (an esptool stub upload is 6 KiB per packet), and firmware sized its buffers for bytes
    /// arriving at the baud rate. What fits goes into the FIFO now; the rest waits and `advance` releases it at the line
    /// rate, instead of being dropped with RXFIFO_OVF as `host_input` (a real wire) does. Chips that call this must call
    /// `advance` from their device tick (`pace_input`) and count `input_deadline` in their idle deadline.
    /// The wait is bounded by `HOST_QUEUE_MAX`: firmware that reads slower than the host sends would otherwise grow it
    /// without limit. A host that can hold its bytes sends no more than `input_room`; beyond it, bytes are dropped.
    pub fn host_input_queued(&mut self, data: &[u8]) {
        if self.autobaud_on() { self.edges = self.edges.saturating_add(9 * data.len() as u32).min(0x3ff); }
        self.enqueue(data);
        self.pump(usize::MAX);
    }
    /// Bytes from a board's wire (pin-driven input, already at line rate): straight into the FIFO, overflowing as on
    /// silicon. Only while host bytes are still queued do they wait behind them, so the order the two sources sent in
    /// is kept (the overflow check then happens when they are released).
    pub fn wire_input(&mut self, data: &[u8]) {
        if self.queue.is_empty() { self.host_input(data); } else { self.enqueue(data); }
    }
    /// Host bytes `host_input_queued` takes now without dropping any: `HOST_QUEUE_MAX` plus the FIFO, less what both
    /// already hold. A host that can wait (a socket, a buffering WASM host) sends no more and keeps the rest, as a
    /// USB-UART bridge's NAKs hold back its host until the bridge has room.
    pub fn input_room(&self) -> usize { (HOST_QUEUE_MAX + RX_FIFO_SIZE).saturating_sub(self.queue.len() + self.rx.len()) }
    /// Queue what `input_room` allows; the rest is lost, flagged RXFIFO_OVF as an overrun on a real wire is.
    fn enqueue(&mut self, data: &[u8]) {
        let take = data.len().min(self.input_room());
        self.queue.extend(&data[..take]);
        if take < data.len() { self.int_raw |= INT_RXFIFO_OVF; }
    }
    /// Bytes another chip's transmitter put on this UART's wire (`--uart1-link`). `advance` moves each into the FIFO one
    /// byte time after the one before it, the first included, whether or not the firmware reads: into a full FIFO it is
    /// lost, flagged RXFIFO_OVF, as on silicon. Returns how many were taken: `LINK_QUEUE_MAX` bounds what waits.
    pub fn link_input(&mut self, data: &[u8]) -> usize {
        let take = data.len().min(LINK_QUEUE_MAX - self.link.len());
        self.link.extend(&data[..take]);
        take
    }
    /// Move the link bytes that are due into the FIFO. Returns whether any was, and the CPU cycles since the last one
    /// that fitted.
    fn advance_link(&mut self, cycles: u64, per_byte: u64) -> (bool, Option<u64>) {
        self.link_credit += cycles;
        let due = (self.link_credit / per_byte).min(self.link.len() as u64);
        if due == 0 { return (false, None); }
        self.link_credit -= due * per_byte;
        if self.autobaud_on() { self.edges = self.edges.saturating_add(9 * due as u32).min(0x3ff); }
        let stored = due.min((RX_FIFO_SIZE - self.rx.len()) as u64);
        for (i, b) in self.link.drain(..due as usize).enumerate() { if (i as u64) < stored { self.rx.push_back(b); } }
        if stored < due { self.int_raw |= INT_RXFIFO_OVF; }
        let ago = (stored > 0).then(|| self.link_credit + (due - stored) * per_byte);
        if stored > 0 { self.byte_arrived(0); self.refresh_rx_full(); }
        if self.link.is_empty() { self.link_credit = 0; }
        (true, ago)
    }
    /// Host bytes waiting for room in the FIFO.
    pub fn has_queued(&self) -> bool { !self.queue.is_empty() }
    /// Whether `advance` has work: host or link bytes queued, or a receive timeout counting. Chips tick the UART only then.
    pub fn needs_time(&self) -> bool { self.tout_counting || !self.queue.is_empty() || !self.link.is_empty() }
    fn pump(&mut self, max: usize) -> usize {
        let mut moved = 0;
        while moved < max && self.rx.len() < RX_FIFO_SIZE {
            let Some(b) = self.queue.pop_front() else { break };
            self.rx.push_back(b);
            moved += 1;
        }
        if moved > 0 { self.byte_arrived(0); self.refresh_rx_full(); }
        moved
    }
    /// The configured baud, 115200 when none is.
    fn line_baud(baud: Option<u32>) -> u64 { baud.filter(|b| *b > 0).unwrap_or(115_200) as u64 }
    /// `idle` units per CPU cycle: eight times the baud.
    fn idle_rate(baud: Option<u32>) -> u64 { 8 * Self::line_baud(baud) }
    /// CPU cycles per byte at `baud` (10 bits per byte; 115200 when none is configured).
    fn cycles_per_byte(cpu_hz: u64, baud: Option<u32>) -> u64 { (cpu_hz * 10 / Self::line_baud(baud)).max(1) }
    /// Release queued host and link bytes at 10 bits per byte, and count the receive timeout. `baud` is the configured
    /// rate (115200 when none is set). The host's credit only accrues while a byte could move, so a full FIFO holds the
    /// line and no burst follows when it drains; a link's wire does not wait (`link_input`). Returns whether the receive
    /// interrupt level may have changed.
    pub fn advance(&mut self, cycles: u64, cpu_hz: u64, baud: Option<u32>) -> bool {
        let mut changed = false;
        let mut counted = false;
        if self.queue.is_empty() || self.rx.len() >= RX_FIFO_SIZE { self.credit = 0; } else {
            let per_byte = Self::cycles_per_byte(cpu_hz, baud);
            self.credit += cycles;
            let due = (self.credit / per_byte) as usize;
            if due > 0 {
                let moved = self.pump(due);
                self.credit = if moved < due { 0 } else { self.credit - moved as u64 * per_byte };
                // The last byte arrived `credit` cycles before the end of this step: the timeout counts from there.
                if moved > 0 { self.idle = self.credit.saturating_mul(Self::idle_rate(baud)); counted = true; changed = true; }
            }
        }
        if !self.link.is_empty() {
            let host = counted.then_some(self.idle);
            let (moved, ago) = self.advance_link(cycles, Self::cycles_per_byte(cpu_hz, baud));
            changed |= moved;
            if let Some(ago) = ago {
                let idle = ago.saturating_mul(Self::idle_rate(baud));
                self.idle = host.map_or(idle, |host| host.min(idle));
                counted = true;
            }
        }
        if self.tout_counting {
            if !counted { self.idle = self.idle.saturating_add(cycles.saturating_mul(Self::idle_rate(baud))); }
            if self.idle >= self.tout_eighths().unwrap_or(0).saturating_mul(cpu_hz) { self.tout_expired = true; self.refresh_tout(); changed = true; }
        }
        changed
    }
    /// CPU cycles until `advance` releases the next queued byte or the receive timeout expires, or None when neither
    /// can happen without a guest access (no queue, or a full FIFO that only a read can open to host bytes; no timeout
    /// counting).
    /// An idle core must not be fast-forwarded past it.
    pub fn input_deadline(&self, cpu_hz: u64, baud: Option<u32>) -> Option<u64> {
        let input = (!self.queue.is_empty() && self.rx.len() < RX_FIFO_SIZE)
            .then(|| Self::cycles_per_byte(cpu_hz, baud).saturating_sub(self.credit).max(1));
        let link = (!self.link.is_empty()).then(|| Self::cycles_per_byte(cpu_hz, baud).saturating_sub(self.link_credit).max(1));
        let tout = self.tout_counting.then(|| {
            let left = self.tout_eighths().unwrap_or(0).saturating_mul(cpu_hz).saturating_sub(self.idle);
            left.div_ceil(Self::idle_rate(baud)).max(1)
        });
        input.into_iter().chain(link).chain(tout).min()
    }
    /// rx_tout_thrhd in eighths of a bit time while rx_tout_en is set; None while it is clear or the layout has no
    /// timeout.
    fn tout_eighths(&self) -> Option<u64> {
        let t = self.layout.rx_tout?;
        if self.ram.read(t.en.0) & t.en.1 == 0 { return None; }
        let (off, shift, mask) = t.thr;
        let (hoff, hshift, hmask) = t.thr_high;
        let low = (self.ram.read(off) >> shift) & mask;
        let high = if hmask == 0 { 0 } else { (self.ram.read(hoff) >> hshift) & hmask };
        let thr = u64::from(low | high << mask.count_ones());
        let (soff, sbit) = t.apb_select;
        if sbit != 0 && self.ram.read(soff) & sbit == 0 {
            // REF_TICK: thr x int / 10 source cycles, where a bit time is int + frag / 16 of them (CLKDIV, 0x14), in
            // eighths of a bit time, rounded.
            let div = self.ram.read(0x14);
            let int = u64::from(div & 0xfffff);
            let bit16 = (int * 16 + u64::from((div >> 20) & 15)).max(1);
            // A nonzero threshold stays nonzero (0 raises TOUT at once), even with a zero divider.
            return Some(if thr == 0 { 0 } else { (thr * 8 * 16 * int * 2 / (10 * bit16)).div_ceil(2).max(1) });
        }
        Some(thr * t.eighths_per_unit)
    }
    /// A byte entered the FIFO `idle` (in `idle`'s units) ago: the timeout counts from it.
    fn byte_arrived(&mut self, idle: u64) { self.idle = idle; self.tout_expired = false; self.refresh_tout(); }
    /// rx_tout_en, rx_tout_thrhd or the clock select written: a count that starts here (the timeout enabled while
    /// bytes wait) starts from zero.
    fn tout_config_written(&mut self) {
        let was = self.tout_counting;
        self.refresh_tout();
        if !was && self.tout_counting { self.idle = 0; }
    }
    /// Re-derive whether the timeout counts and raise RXFIFO_TOUT while its level holds.
    fn refresh_tout(&mut self) {
        if self.layout.rx_tout.is_none() {
            if !self.rx.is_empty() { self.int_raw |= INT_RXFIFO_TOUT; }
            return;
        }
        let bits = self.tout_eighths();
        self.tout_counting = matches!(bits, Some(b) if b > 0) && !self.rx.is_empty() && !self.tout_expired;
        if bits == Some(0) || (bits.is_some() && self.tout_expired && !self.rx.is_empty()) { self.int_raw |= INT_RXFIFO_TOUT; }
    }
    /// CONF1 rxfifo_full_thrhd (the layout says how wide); the silicon reset value is 0x60, a
    /// driver that wants every byte sets 1. RXFIFO_FULL is a level here: it stays raised while the count is at or
    /// over the threshold, so a driver that clears it before draining is woken again.
    fn rx_full_threshold(&self) -> usize { ((self.ram.read(0x24) & self.layout.thrhd_mask) as usize).max(1) }
    /// RXFIFO_FULL follows the FIFO level on classic silicon: it falls when a read leaves fewer bytes than the threshold,
    /// without software writing INT_CLR. The mask ROM's UART interrupt handler relies on it: when the other UART of the
    /// pair interrupts, it only reads that UART's FIFO and never clears the interrupt. (`refresh_rx_full` still re-raises it
    /// on the next arrival or when INT_CLR leaves the count at or above the threshold.)
    fn lower_rx_full_when_drained(&mut self) {
        if self.rx.len() < self.rx_full_threshold() { self.int_raw &= !INT_RXFIFO_FULL; }
    }
    fn refresh_rx_full(&mut self) {
        if self.rx.len() >= self.rx_full_threshold() { self.int_raw |= INT_RXFIFO_FULL; }
        self.refresh_tout();
    }
    /// Configured baud, including the fractional UART and source-clock dividers.
    /// `clock` is CLK_CONF on S3/C3 or PCR_UARTn_SCLK_CONF on C6.
    pub fn baud(&self, clock: u32, rc_hz: u32) -> Option<u32> {
        let source = match (clock >> 20) & 3 { 1 => 80_000_000u64, 2 => rc_hz as u64, 3 => 40_000_000, _ => return None };
        self.baud_from(clock, source)
    }
    /// `baud` with the source clock already decoded from `clock` bits 21:20 (chips that number the
    /// sources differently, such as the C5).
    pub fn baud_from(&self, clock: u32, source: u64) -> Option<u32> {
        let div = self.ram.read(0x14);
        let uart_div = (div & 0xfff) as u64 * 16 + ((div >> 20) & 15) as u64;
        if uart_div == 0 { return None; }
        let denominator = (clock & 63) as u64;
        let numerator = ((clock >> 6) & 63) as u64;
        let integer = ((clock >> 12) & 255) as u64 + 1;
        let (n, d) = if denominator == 0 { (integer, 1) } else { (integer * denominator + numerator, denominator) };
        Some((source * 16 * d / (n * uart_div)) as u32)
    }
    pub fn clock_config(&self) -> u32 { self.ram.read(0x78) }
    pub fn rx_pending(&self) -> usize { self.rx.len() }
    /// Classic ESP32 has a 20-bit divider and selects APB or the 1 MHz reference tick.
    /// ESP-IDF v5.5.4: components/soc/esp32/register/soc/uart_reg.h
    /// (UART_CLKDIV, UART_CLKDIV_FRAG, UART_TICK_REF_ALWAYS_ON) and
    /// components/soc/esp32/include/soc/soc.h (APB_CLK_FREQ, REF_CLK_FREQ).
    /// These fields match v4.4.8, where uart_reg.h is under include/soc/.
    /// Uses the nominal 80 MHz APB clock.
    pub fn classic_baud(&self) -> Option<u32> {
        let div = self.ram.read(0x14);
        let divisor = u64::from(div & 0xfffff) * 16 + u64::from((div >> 20) & 15);
        let source = if self.ram.read(0x20) & (1 << 27) != 0 { 80_000_000u64 } else { 1_000_000 };
        (divisor != 0).then(|| (source * 16 / divisor) as u32)
    }
    fn autobaud_on(&self) -> bool { self.layout.autobaud_en != 0 && self.ram.read(0x20) & self.layout.autobaud_en != 0 }
    /// One bit time of the sender, in UART core-clock cycles, less one: the ROM's `((low + high) << 3) + 16` is then
    /// 16 * clock / baud. Host bytes have no line rate, so this reports esptool's sync rate, 115200.
    fn autobaud_pulse(&self) -> u32 {
        let core = if self.layout.autobaud_clock_hz != 0 { self.layout.autobaud_clock_hz } else {
            let clock = self.clock_config();
            let src = match (clock >> 20) & 3 { 2 => 17_500_000u32, 3 => 40_000_000, _ => 80_000_000 };
            src / (((clock >> 12) & 255) + 1)
        };
        (core / 115_200).saturating_sub(1).min(0xfff)
    }
    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            o if self.layout.autobaud_en != 0 && o >= self.layout.autobaud_regs && o <= self.layout.autobaud_regs + 8 => {
                if o == self.layout.autobaud_regs + 8 { self.edges }                            // RXD_CNT
                else if self.autobaud_on() || self.edges > 0 { self.autobaud_pulse() }          // LOWPULSE / HIGHPULSE
                else { self.ram.read(o) }
            }
            0x0 => {
                let b = self.rx.pop_front().map(|b| b as u32).unwrap_or(0);
                self.lower_rx_full_when_drained();
                if self.rx.is_empty() { self.tout_counting = false; }   // a drained FIFO times out no more
                b
            }
            0x4 => self.int_raw,
            0x8 => self.int_raw & self.int_ena,
            0xc => self.int_ena,
            0x1c => 0xe000_c000 | (self.rx.len() as u32 & self.layout.rxfifo_cnt_mask),   // STATUS: rxfifo_cnt, tx count 0, TXD/RTSN/DSRN idle levels as on silicon
            0x98 => 0,                              // REG_UPDATE (C6 and later): the driver sets it and spins until hardware clears it
            _ => self.ram.read(off),
        }
    }
    pub fn write(&mut self, off: u32, v: u32) {
        match off {
            0x0 => self.tx_out.push(v as u8),
            0xc => self.int_ena = v,
            0x10 => { self.int_raw &= !v | INT_ALWAYS; self.refresh_rx_full(); }
            0x20 => {
                if v & self.layout.rxfifo_rst != 0 { self.rx.clear(); self.tout_counting = false; }
                let ab = self.layout.autobaud_en;
                if ab != 0 && v & ab != 0 && self.ram.read(off) & ab == 0 { self.edges = 0; }   // detector restarts
                self.ram.write(off, v);
                if matches!(self.layout.rx_tout, Some(t) if t.apb_select.0 == off && t.apb_select.1 != 0) { self.tout_config_written(); }
            }   // CONF0 rxfifo_rst
            0x24 => {   // CONF1: rxfifo_full_thrhd, and rx_tout_en on the classic chip, the S3 and the C3
                self.ram.write(off, v);
                if self.layout.rx_tout.is_some() { self.tout_config_written(); }
                self.refresh_rx_full();
            }
            // UART_ID_REG on the S3 and C3: the model has no second clock domain, so the synchronisation that
            // UART_REG_UPDATE (bit 31, R/W/SC) asks for is done as soon as it is written, and the bit reads 0 (IDF v5.5.1
            // components/soc/esp32s3/register/soc/uart_reg.h; esp32c3/register/soc/uart_reg.h names it UART_UPDATE).
            0x80 if self.layout.reg_update_in_id => self.ram.write(off, v & !(1 << 31)),
            _ => {
                self.ram.write(off, v);
                // rx_tout_en / rx_tout_thrhd: a timeout enabled while bytes wait counts from here.
                if let Some(t) = self.layout.rx_tout { if off == t.thr.0 || off == t.en.0 || off == t.thr_high.0 && t.thr_high.2 != 0 { self.tout_config_written(); } }
            }
        }
    }
    pub fn irq(&self) -> bool { self.int_raw & self.int_ena != 0 }
}
impl Device for Uart {
    fn read(&mut self, off: u32) -> u32 { Uart::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { Uart::write(self, off, v); WriteEffect::NONE }
    fn irq_sources(&self) -> u64 { self.irq() as u64 }
}

/// Release queued host input on every UART (`Uart::advance`), each at its own baud. Returns whether a receive
/// interrupt level may have changed. One call per device tick, only while `Uart::has_queued` holds for some port.
pub fn pace_input<'a>(ports: impl IntoIterator<Item = (&'a mut Uart, Option<u32>)>, cycles: u64, cpu_hz: u64) -> bool {
    ports.into_iter().fold(false, |moved, (u, baud)| u.advance(cycles, cpu_hz, baud) | moved)
}
/// The earliest `Uart::input_deadline` of any port, for the chip's idle deadline.
pub fn input_deadline<'a>(ports: impl IntoIterator<Item = (&'a Uart, Option<u32>)>, cpu_hz: u64) -> Option<u64> {
    ports.into_iter().filter_map(|(u, baud)| u.input_deadline(cpu_hz, baud)).min()
}

/// Interrupt-delivery latency after a UART INT_ENA write. On silicon the interrupt matrix and the CPU's controller
/// take a few cycles; the mask ROMs' `uart_buff_switch` enables a UART's interrupt and stores which UART its handler
/// serves in the next instructions, so an interrupt taken in between runs the handler for the previous UART and faults.
/// The bus arms this on the write and presents the new level once `CYCLES` have passed, counted from the tick after
/// the one that ends the block holding the write: that tick can carry cycles spent before the write, so it does not
/// count, which makes the delay independent of where blocks and quanta end.
#[derive(Clone, Copy, Debug, Default)]
pub struct EnaLatency(Option<(bool, u64)>);
impl EnaLatency {
    pub const CYCLES: u64 = 16;
    pub fn arm(&mut self) { self.0 = Some((false, Self::CYCLES)); }
    /// An INT_ENA write from `old` to `new`. Only newly enabled bits wait for the latency (the ROM's case); a write that
    /// only disables or keeps sources is presented at once, so a driver that masks an interrupt takes no late one.
    /// Returns whether the bus should re-derive its interrupt lines now.
    pub fn on_write(&mut self, old: u32, new: u32) -> bool {
        if new & !old != 0 { self.arm(); false } else { true }
    }
    pub fn pending(&self) -> bool { self.0.is_some() }
    /// Advance by a tick of `cycles`; true when the level is due now (the bus re-derives its interrupt lines).
    pub fn tick(&mut self, cycles: u64) -> bool {
        match self.0 {
            None => false,
            Some((false, left)) => { self.0 = Some((true, left)); false }
            Some((true, left)) if cycles >= left => { self.0 = None; true }
            Some((true, left)) => { self.0 = Some((true, left - cycles)); false }
        }
    }
    /// Cycles an idle core may skip before the level is due.
    pub fn deadline(&self) -> Option<u64> { self.0.map(|(_, left)| left.max(1)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_baud_uses_its_divider_and_clock_source() {
        let mut u = Uart::new(UartLayout::S3);
        u.write(0x14, 0);
        assert_eq!(u.classic_baud(), None);
        u.write(0x20, 1 << 27);
        u.write(0x14, 694);
        assert_eq!(u.classic_baud(), Some(115273));
        u.write(0x20, 0);
        u.write(0x14, (2 << 20) | 104);
        assert_eq!(u.classic_baud(), Some(9603));
        u.write(0x20, 1 << 27);
        u.write(0x14, 1 << 16);
        assert_eq!(u.classic_baud(), Some(1220));
    }

    /// The Linux esp32_uart driver's receive path: threshold 1, RXFIFO_FULL enabled, count from
    /// STATUS, pop the FIFO, then INT_CLR — and the line must drop only once the FIFO is empty.
    #[test]
    fn receive_fifo_drives_rxfifo_full_as_a_level() {
        let mut u = Uart::new(UartLayout::S3);
        u.write(0x24, 1); u.write(0xc, INT_RXFIFO_FULL);
        assert!(!u.irq());
        u.host_input(b"ro");
        assert!(u.irq()); assert_eq!(u.read(0x1c) & 0x3ff, 2);
        u.write(0x10, INT_RXFIFO_FULL);          // cleared early: still two bytes waiting
        assert!(u.irq());
        assert_eq!((u.read(0x0), u.read(0x0)), (b'r' as u32, b'o' as u32));
        u.write(0x10, INT_RXFIFO_FULL);
        assert!(!u.irq()); assert_eq!(u.read(0x1c) & 0x3ff, 0); assert_eq!(u.read(0x0), 0);
        assert_eq!(u.read(0x4) & INT_ALWAYS, INT_ALWAYS);
    }
    #[test]
    fn queued_host_input_is_released_at_the_line_rate_instead_of_overflowing() {
        let mut u = Uart::new(UartLayout::C3);
        let data: Vec<u8> = (0..300u32).map(|i| i as u8).collect();
        u.host_input_queued(&data);
        assert_eq!(u.read(0x1c) & 0x3ff, RX_FIFO_SIZE as u32);
        assert_eq!(u.read(0x4) & INT_RXFIFO_OVF, 0);
        let per_byte = 160_000_000 * 10 / 115_200;
        assert!(!u.advance(per_byte * 5, 160_000_000, None), "a full FIFO holds the line");
        let mut got: Vec<u8> = (0..10).map(|_| u.read(0) as u8).collect();
        assert!(!u.advance(per_byte - 1, 160_000_000, None));
        assert!(u.advance(1, 160_000_000, None));
        assert_eq!(u.read(0x1c) & 0x3ff, RX_FIFO_SIZE as u32 - 9, "exactly one byte per byte time, nothing banked");
        while u.has_queued() || u.read(0x1c) & 0x3ff != 0 {
            while u.read(0x1c) & 0x3ff != 0 { got.push(u.read(0) as u8); }
            u.advance(per_byte * 200, 160_000_000, None);
        }
        assert_eq!(got, data);
    }

    #[test]
    fn input_deadline_is_the_next_byte_time_and_wire_input_keeps_order() {
        let mut u = Uart::new(UartLayout::C3);
        let per_byte = 160_000_000 * 10 / 115_200;
        assert_eq!(u.input_deadline(160_000_000, None), None);
        u.host_input_queued(&[1; 130]);
        assert_eq!(u.input_deadline(160_000_000, None), None, "full FIFO: only a read can make room");
        u.wire_input(&[2]);
        assert_eq!(u.read(0x4) & INT_RXFIFO_OVF, 0, "behind the queue, not overflowing it");
        let _ = u.read(0);
        assert_eq!(u.input_deadline(160_000_000, None), Some(per_byte));
        u.advance(per_byte - 10, 160_000_000, None);
        assert_eq!(u.input_deadline(160_000_000, None), Some(10));
        while u.rx_pending() > 0 { let _ = u.read(0); }
        for _ in 0..3 { u.advance(per_byte, 160_000_000, None); }
        let tail: Vec<u32> = (0..3).map(|_| u.read(0)).collect();
        assert_eq!(tail, [1, 1, 2], "the wire byte arrives after the host bytes queued before it");
        u.wire_input(&[3; RX_FIFO_SIZE + 1]);
        assert_ne!(u.read(0x4) & INT_RXFIFO_OVF, 0, "with nothing queued, wire input overflows as on silicon");
    }

    #[test]
    fn link_bytes_arrive_one_byte_time_apart_from_the_first() {
        const HZ: u64 = 160_000_000;
        let mut u = Uart::new(UartLayout::C3);
        let (baud, per_byte) = (Some(9600), HZ * 10 / 9600);
        assert_eq!(u.link_input(b"abc"), 3);
        assert_eq!((u.rx_pending(), u.needs_time()), (0, true), "nothing arrives at once");
        assert_eq!(u.input_deadline(HZ, baud), Some(per_byte));
        assert!(!u.advance(per_byte - 1, HZ, baud));
        assert_eq!(u.input_deadline(HZ, baud), Some(1));
        assert!(u.advance(1, HZ, baud));
        assert_eq!((u.rx_pending(), u.input_deadline(HZ, baud)), (1, Some(per_byte)));
        assert!(u.advance(2 * per_byte, HZ, baud));
        assert_eq!([u.read(0), u.read(0), u.read(0)], [b'a' as u32, b'b' as u32, b'c' as u32]);
        assert!(!u.needs_time());
        // An idle wire banks no time for the next byte.
        u.advance(100 * per_byte, HZ, baud);
        u.link_input(b"d");
        assert_eq!(u.input_deadline(HZ, baud), Some(per_byte));
    }

    #[test]
    fn link_bytes_nobody_reads_overflow_the_fifo_at_the_line_rate() {
        const HZ: u64 = 160_000_000;
        let mut u = Uart::new(UartLayout::C3);
        let per_byte = HZ * 10 / 115_200;
        let data: Vec<u8> = (0..200).collect();
        u.link_input(&data);
        for _ in 0..RX_FIFO_SIZE { u.advance(per_byte, HZ, None); }
        assert_eq!((u.rx_pending(), u.read(0x4) & INT_RXFIFO_OVF), (RX_FIFO_SIZE, 0));
        assert_eq!(u.input_deadline(HZ, None), Some(per_byte), "a full FIFO does not hold the wire");
        assert!(u.advance(per_byte, HZ, None));
        assert_ne!(u.read(0x4) & INT_RXFIFO_OVF, 0);
        // One long step does what single ones do: 69 more are lost, and a read lets the next byte in.
        u.advance(69 * per_byte, HZ, None);
        let first = u.read(0);
        u.advance(2 * per_byte, HZ, None);
        let mut got = vec![first as u8];
        while u.rx_pending() > 0 { got.push(u.read(0) as u8); }
        assert_eq!(got[..RX_FIFO_SIZE], data[..RX_FIFO_SIZE]);
        assert_eq!(got[RX_FIFO_SIZE..], [198]);
        assert!(!u.needs_time());
        // What waits is bounded; the caller learns how much was taken.
        assert_eq!(u.link_input(&vec![0; LINK_QUEUE_MAX + 5]), LINK_QUEUE_MAX);
        assert_eq!(u.link_input(&[0]), 0);
    }

    #[test]
    fn host_input_faster_than_the_firmware_reads_is_bounded_and_flagged() {
        let mut u = Uart::new(UartLayout::C3);
        let per_byte = 160_000_000 * 10 / 115_200;
        // Firmware that never reads, under a host that keeps typing: the backlog stops at the bound.
        for _ in 0..200 { u.host_input_queued(&[b'E'; 1024]); u.advance(per_byte * 1024, 160_000_000, None); }
        assert_eq!(u.queue.len(), HOST_QUEUE_MAX);
        assert_eq!(u.read(0x1c) & 0x3ff, RX_FIFO_SIZE as u32);
        assert_ne!(u.read(0x4) & INT_RXFIFO_OVF, 0, "dropped host bytes are an overrun");
        u.wire_input(&[1]);
        assert_eq!(u.queue.len(), HOST_QUEUE_MAX, "wire bytes behind a full queue are dropped too");
        // What was kept is the oldest input, in order: the bound plus the FIFO, which an empty UART takes in one call.
        let mut u = Uart::new(UartLayout::C3);
        assert_eq!(u.input_room(), HOST_QUEUE_MAX + RX_FIFO_SIZE);
        let data: Vec<u8> = (0..HOST_QUEUE_MAX + RX_FIFO_SIZE + 100).map(|i| i as u8).collect();
        u.host_input_queued(&data[..HOST_QUEUE_MAX + RX_FIFO_SIZE]);
        assert_eq!(u.read(0x4) & INT_RXFIFO_OVF, 0, "exactly the room is taken without loss");
        assert_eq!(u.input_room(), 0);
        u.host_input_queued(&data[HOST_QUEUE_MAX + RX_FIFO_SIZE..]);
        assert_ne!(u.read(0x4) & INT_RXFIFO_OVF, 0);
        let mut got = Vec::new();
        while u.has_queued() || u.read(0x1c) & 0x3ff != 0 {
            while u.read(0x1c) & 0x3ff != 0 { got.push(u.read(0) as u8); }
            assert_eq!(u.input_room(), HOST_QUEUE_MAX + RX_FIFO_SIZE - u.queue.len() - u.rx_pending());
            u.advance(per_byte * 200, 160_000_000, None);
        }
        assert_eq!(got, data[..HOST_QUEUE_MAX + RX_FIFO_SIZE]);
        assert_eq!(u.input_room(), HOST_QUEUE_MAX + RX_FIFO_SIZE, "a drained UART has all its room back");
    }

    #[test]
    fn ena_latency_does_not_count_the_tick_that_ends_the_writing_block() {
        let mut l = EnaLatency::default();
        assert!(!l.tick(1_000));
        l.arm();
        assert!(!l.tick(1_000), "the block that wrote INT_ENA may have spent these cycles before the write");
        for _ in 0..EnaLatency::CYCLES - 1 { assert!(!l.tick(1)); }
        assert!(l.tick(1));
        assert!(!l.pending());
    }

    #[test]
    fn autobaud_counts_edges_and_reports_a_115200_bit_time() {
        let mut u = Uart::new(UartLayout::C3);
        u.write(0x78, 1 << 20);                 // CLK_CONF: APB (80 MHz), divider 1
        u.write(0x20, 1 << 27);                 // AUTOBAUD_EN
        assert_eq!(u.read(0x30), 0);
        u.host_input_queued(&[0x07, 0x07, 0x12, 0x20].repeat(4));
        assert!(u.read(0x30) > 127, "the ROM's connection check needs more than 127 edges");
        let div = ((u.read(0x28) + u.read(0x2c)) << 3) + 16;   // uart_baudrate_detect
        assert_eq!(div, 16 * 80_000_000 / 115_200 / 16 * 16);
        u.write(0x20, 0);
        u.write(0x20, 1 << 27);                 // re-enabled: the detector starts over
        assert_eq!(u.read(0x30), 0);
        let mut c6 = Uart::new(UartLayout::C6);
        c6.write(0x20, 1 << 19);
        c6.host_input_queued(&[0x55; 16]);
        assert!(c6.read(0x84) > 127);
        assert_eq!(((c6.read(0x7c) + c6.read(0x80)) << 3) + 16, 16 * (40_000_000 / 115_200));
    }

    /// esp-hal 1.2.3's `sync_regs` (`src/uart/low_level/v1.rs`) clears UART_HIGH_SPEED, sets UART_REG_UPDATE in
    /// UART_ID_REG and spins until it reads back clear; on the C6 the same offset is HIGHPULSE, the autobaud detector's.
    #[test]
    fn reg_update_in_the_id_register_clears_on_the_s3_and_c3() {
        for layout in [UartLayout::S3, UartLayout::C3] {
            let mut u = Uart::new(layout);
            u.write(0x80, (1 << 31) | 0x500);
            assert_eq!(u.read(0x80), 0x500, "the ID and HIGH_SPEED (now 0) stay, REG_UPDATE is done");
            u.write(0x80, (1 << 30) | 0x500);
            assert_eq!(u.read(0x80), (1 << 30) | 0x500);
        }
        let mut c6 = Uart::new(UartLayout::C6);
        c6.write(0x80, 1 << 31);
        assert_eq!(c6.read(0x80), 1 << 31, "the C6's 0x80 is not UART_ID_REG");
    }

    #[test]
    fn receive_fifo_overflow_is_flagged_and_reset_by_conf0() {
        let mut u = Uart::new(UartLayout::S3);
        u.host_input(&[b'x'; RX_FIFO_SIZE + 3]);
        assert_eq!(u.read(0x1c) & 0x3ff, RX_FIFO_SIZE as u32);
        assert_ne!(u.read(0x4) & INT_RXFIFO_OVF, 0);
        u.write(0x20, 1 << 17);
        assert_eq!(u.read(0x1c) & 0x3ff, 0);
    }
    /// The C6 map: the IDF driver's default txfifo_empty_thrhd of 10 sits in bits 15:8 of CONF1,
    /// right above an 8-bit rxfifo_full_thrhd, and rxfifo_rst is bit 22 of CONF0_SYNC.
    #[test]
    fn c6_layout_reads_its_own_fields() {
        let mut u = Uart::new(UartLayout::C6);
        u.write(0x24, (10 << 8) | 1); u.write(0xc, INT_RXFIFO_FULL);
        u.host_input(b"x");
        assert!(u.irq());
        u.write(0x20, 1 << 17);   // the S3's rxfifo_rst bit means nothing here
        assert_eq!(u.read(0x1c) & 0xff, 1);
        u.write(0x20, 1 << 22);
        assert_eq!(u.read(0x1c) & 0xff, 0);
    }

    const HZ: u64 = 160_000_000;
    /// An S3 UART as ESP-IDF v5.5.5's driver leaves it: rxfifo_full_thrhd 120 (UART_FULL_THRESH_DEFAULT), RXFIFO_FULL
    /// and RXFIFO_TOUT enabled, rx_tout_thrhd `bits` (uart_hal_set_rx_timeout: symbols times 10 bits) with rx_tout_en.
    fn s3_driver(bits: u32) -> Uart {
        let mut u = Uart::new(UartLayout::S3);
        u.write(0x24, 120 | 1 << 23); u.write(0x60, bits << 17); u.write(0xc, INT_RXFIFO_FULL | INT_RXFIFO_TOUT);
        u
    }
    fn bit_cycles(n: u64) -> u64 { n * HZ / 115_200 }
    /// Advance `cycles` at 115200 baud in steps of at most `step`, as the chips' device ticks do.
    fn run(u: &mut Uart, cycles: u64, step: u64) { let mut left = cycles; while left > 0 { let c = left.min(step); u.advance(c, HZ, None); left -= c; } }

    /// A one-character command (below rxfifo_full_thrhd) still wakes the IDF / Arduino driver, but only once the line
    /// has been idle for rx_tout_thrhd bit times (the boards: 9-10 bit times for 10), not when the byte arrives.
    #[test]
    fn short_message_raises_rx_timeout_after_the_idle_threshold() {
        let mut u = s3_driver(10);
        u.host_input(b"?");
        assert!(!u.irq() && u.needs_time());
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(10) + 1), "the deadline is the threshold, rounded up");
        run(&mut u, bit_cycles(10), 1000);
        assert!(!u.irq(), "one cycle short");
        run(&mut u, 1, 1);
        assert!(u.irq() && u.read(0x4) & INT_RXFIFO_FULL == 0);
        assert!(!u.needs_time(), "an expired timeout stops counting");
        assert_eq!(u.read(0x0), b'?' as u32);   // the driver drains the byte
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(!u.irq());
        run(&mut u, bit_cycles(100), 4096);
        assert!(!u.irq(), "nothing waits, so nothing times out");
    }

    const CLASSIC: UartLayout = UartLayout { autobaud_en: 0, rx_tout: Some(ToutRegs::ESP32), ..UartLayout::S3 };
    /// The classic chip counts the threshold in units of eight bit times from APB, with three more bits in MEM_CONF.
    #[test]
    fn classic_threshold_is_in_eight_bit_units_with_high_bits() {
        let mut u = Uart::new(CLASSIC);
        assert_eq!(u.read(0x24), 0, "the classic threshold and enable reset to 0");
        u.write(0x20, 1 << 27);              // CONF0.tick_ref_always_on: APB, as uart_param_config sets it
        u.write(0x24, 1 << 31 | 2 << 24);    // uart_set_rx_timeout(1) at 8N1: (10 + 7) / 8 = 2
        u.host_input(b"x");
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(16) + 1));
        u.write(0x58, 1 << 18);              // RX_TOUT_THRHD_H3 = 1: threshold 130 units
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(1040) + 1));
    }

    /// From REF_TICK (tick_ref_always_on clear) the classic unit is a tenth of CLKDIV's integer part in REF_TICK
    /// cycles, as the boards show: Arduino-ESP32 3.x's one-symbol timeout (80) at 115200 (CLKDIV 8 + 10/16) is
    /// 80 x 0.8 us = 7.42 bit times (boards: 7.33-7.42), at 9600 (CLKDIV 104 + 3/16) 7.99 (boards: 7.97-7.99).
    #[test]
    fn classic_ref_tick_threshold_is_a_tenth_of_the_integer_divider() {
        let mut u = Uart::new(CLASSIC);
        u.write(0x14, 10 << 20 | 8);
        u.write(0x24, 1 << 31 | 80 << 24);
        u.host_input(b"x");
        assert_eq!(u.input_deadline(HZ, None), Some((59 * HZ).div_ceil(8 * 115_200)), "59 eighths: 7.375 bit times");
        u.write(0x14, 3 << 20 | 104);
        assert_eq!(u.input_deadline(HZ, None), Some((64 * HZ).div_ceil(8 * 115_200)), "64 eighths: 8 bit times");
        u.write(0x14, 0);                    // no divider: still a timeout, not the always-raised threshold 0
        assert!(u.needs_time());
        assert_eq!(u.input_deadline(HZ, None), Some(HZ.div_ceil(8 * 115_200)));
        u.write(0x20, 1 << 27);              // switched to APB while waiting: 80 units of eight bits
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(640) + 1));
    }

    /// A timeout enabled while bytes already wait counts from the enable, not from the bytes' arrival.
    #[test]
    fn enabling_the_timeout_while_bytes_wait_counts_from_the_enable() {
        let mut u = s3_driver(10);
        u.host_input(b"ab");
        run(&mut u, bit_cycles(5), 512);
        u.write(0x24, 120);                  // uart_set_rx_timeout(0): rx_tout_en clear
        run(&mut u, bit_cycles(50), 512);
        assert!(!u.irq() && !u.needs_time());
        u.write(0x24, 120 | 1 << 23);        // enabled again
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(10) + 1), "a fresh count, not the 55 bits already idle");
    }

    /// rx_tout_en clear: no timeout at all. Threshold 0 with the enable set: raised at once and kept, empty FIFO or not,
    /// as the boards do.
    #[test]
    fn disabled_timeout_never_fires_and_threshold_zero_always_does() {
        let mut u = Uart::new(UartLayout::C6);
        assert_eq!(u.read(0x64), 10 << 2, "TOUT_CONF_SYNC: rx_tout_thrhd resets to 10, rx_tout_en to 0");
        u.write(0xc, INT_RXFIFO_TOUT);
        u.host_input(b"abc");
        assert!(!u.needs_time());
        run(&mut u, bit_cycles(10_000), 1 << 20);
        assert!(!u.irq());
        let mut z = Uart::new(UartLayout::C6);
        z.write(0xc, INT_RXFIFO_TOUT);
        z.write(0x64, 1);
        assert!(z.irq() && !z.needs_time(), "nothing to count");
        z.write(0x10, INT_RXFIFO_TOUT);
        assert!(z.irq(), "INT_CLR cannot take it down");
    }

    /// Each byte restarts the count, so a stream with gaps shorter than the threshold times out once, after its last
    /// byte; a gap longer than it times out in the gap.
    #[test]
    fn a_new_byte_restarts_the_count() {
        let mut u = s3_driver(20);
        for _ in 0..5 { u.host_input(b"a"); run(&mut u, bit_cycles(15), 512); assert!(!u.irq()); }
        run(&mut u, bit_cycles(5) + 1, 512);
        assert!(u.irq());
        u.host_input(b"b");
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(!u.irq(), "a new byte ends the expired level: INT_CLR takes it down now");
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(20) + 1));
    }

    /// The boards keep the level while bytes wait: INT_CLR does not take it down, a read that leaves bytes does not
    /// restart the count, and only a read that empties the FIFO ends it.
    #[test]
    fn clear_and_reads_keep_the_level_until_the_fifo_is_empty() {
        let mut u = s3_driver(10);
        u.host_input(b"hello");
        run(&mut u, bit_cycles(11), 4096);
        assert!(u.irq());
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(u.irq(), "cleared with five bytes waiting: raised again at once");
        for left in (1..5).rev() {
            let _ = u.read(0x0);
            u.write(0x10, INT_RXFIFO_TOUT);
            assert!(u.irq(), "{left} bytes left: still timed out");
        }
        let _ = u.read(0x0);
        assert!(u.irq(), "INT_RAW keeps the bit until it is cleared");
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(!u.irq());
    }

    /// A FIFO drained before the threshold does not time out (the boards' "drain" case).
    #[test]
    fn a_fifo_drained_before_the_threshold_does_not_time_out() {
        let mut u = s3_driver(10);
        u.host_input(b"ab");
        run(&mut u, bit_cycles(5), 512);
        let _ = (u.read(0x0), u.read(0x0));
        assert!(!u.needs_time());
        run(&mut u, bit_cycles(50), 512);
        assert!(!u.irq());
    }

    /// The count is in bit times of the configured baud as they pass: half the threshold at one rate, then a switch to
    /// a tenth of it, leaves half the threshold at the new rate.
    #[test]
    fn a_baud_change_mid_wait_counts_the_rest_at_the_new_rate() {
        let mut u = s3_driver(10);
        u.host_input(b"x");
        u.advance(5 * 1_600, HZ, Some(100_000));                    // five bits at 1600 cycles each
        assert_eq!(u.input_deadline(HZ, Some(10_000)), Some(5 * 16_000));
        u.advance(5 * 16_000 - 1, HZ, Some(10_000));
        assert!(!u.irq());
        u.advance(1, HZ, Some(10_000));
        assert!(u.irq());
    }

    /// Host bytes released at the line rate: the timeout counts from the moment the last one entered the FIFO, not
    /// from the end of the device tick that released it.
    #[test]
    fn paced_host_bytes_time_out_from_their_arrival() {
        let mut u = s3_driver(10);
        u.host_input_queued(&[b'q'; RX_FIFO_SIZE + 1]);
        for _ in 0..RX_FIFO_SIZE { let _ = u.read(0x0); }
        let per_byte = 160_000_000 * 10 / 115_200;
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(u.advance(per_byte + 300, HZ, None), "the last byte arrives, 300 cycles before the step ends");
        assert!(!u.irq());
        assert_eq!(u.input_deadline(HZ, None), Some(bit_cycles(10) + 1 - 300));
    }

    /// The S31 keeps the old model: raised while the FIFO holds bytes.
    #[test]
    fn a_layout_without_timeout_registers_raises_it_while_bytes_wait() {
        let mut u = Uart::new(UartLayout { rx_tout: None, ..UartLayout::C6 });
        u.write(0xc, INT_RXFIFO_TOUT);
        u.host_input(b"?");
        assert!(u.irq() && !u.needs_time());
        let _ = u.read(0x0);
        u.write(0x10, INT_RXFIFO_TOUT);
        assert!(!u.irq());
    }
}
