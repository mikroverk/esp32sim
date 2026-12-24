//! I2C master controller (I2C0/I2C1) and the `I2cDevice` trait the board's bus devices implement.
//! The controller executes the command list (RSTART/WRITE/READ/STOP/END) written by the driver
//! after `trans_start`, clocking bytes between the FIFOs and addressed devices, and raises the
//! NACK / END_DETECT / TRANS_COMPLETE / TIME_OUT interrupts the IDF `i2c_master` driver waits for.
use crate::device::{Device, WriteEffect};
use crate::regram::RegRam;
use std::collections::VecDeque;
use emu_core::ClockDomain;

pub mod m5;

pub trait I2cDevice {
    /// Current 7-bit address, sampled after each data write. Defaults to the attached address.
    fn address(&self, configured: u8) -> u8 { configured }
    /// Match the address and start the transfer; override for aliases or general calls.
    fn start_address(&mut self, configured: u8, address: u8, read: bool) -> bool {
        self.address(configured) == address && self.start(read)
    }
    /// Optional physical (SDA, SCL) attachment. None keeps controller-only addressing.
    fn pins(&self) -> Option<(u8, u8)> { None }
    /// Address phase: the master addressed this device for a read (`read`) or a write. Return ACK.
    fn start(&mut self, _read: bool) -> bool { true }
    /// One data byte from the master. Return ACK.
    fn write(&mut self, b: u8) -> bool;
    /// One data byte to the master.
    fn read(&mut self) -> u8;
    fn stop(&mut self) {}
    /// Nanoseconds the device holds SCL low after the byte just exchanged (address, write or read),
    /// before the master's next clock. Asked after each of those callbacks by the scheduled controller
    /// (S3/C3/C6/P4/S31); the classic ESP32's synchronous one ignores it. Zero keeps the byte schedule.
    fn stretch_ns(&mut self) -> u64 { 0 }
    /// Nanoseconds the device holds SCL low after the eighth bit of the byte it just received (address or
    /// write), before the ACK clock: the SCD30's stretch (Interface Description v1.0 §1.1). The ACK the
    /// callback returned reaches the master after the hold. Asked after `start`/`write` by the scheduled
    /// controller, before `stretch_ns`; not after a read, whose ACK is the master's. Zero keeps the byte schedule.
    fn stretch_before_ack_ns(&mut self) -> u64 { 0 }
}

pub const INT_END_DETECT: u32 = 1 << 3;
pub const INT_TRANS_COMPLETE: u32 = 1 << 7;
pub const INT_TIMEOUT: u32 = 1 << 8;
pub const INT_NACK: u32 = 1 << 10;

pub struct I2c<const N: usize = 8> {
    pub regs: RegRam,
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
    pub int_raw: u32,
    pub int_ena: u32,
    /// Boxed so the controller keeps main's size and field layout.
    program: Box<Program<N>>,
    devices: Vec<(u8, Box<dyn I2cDevice>)>,
    cur: Vec<usize>,
    /// Controller clock ticks until the current command step completes; `None` while idle.
    remaining: Option<u64>,
    pins: Option<(u8, u8)>,
    expect_addr: bool,
    nack: bool,
    pub log: bool,
    pub transactions: u64,
    command_index: u8,
    byte_index: u8,
}

struct Program<const N: usize> {
    cmd: [u32; N],
    /// C6 supplies its PCR divider in the S3/C3 CLK_CONF layout.
    external_clock_config: Option<u32>,
    /// Ticks a device holds SCL low before the next step; `timed_out` when that step is TIME_OUT instead.
    stretch: u64,
    timed_out: bool,
    /// The ACK of the byte just received, held while the device stretches before the ACK clock.
    held_ack: Option<bool>,
}

impl I2c { pub fn new() -> Self { Self::with_slots() } }
/// IDF v5.5.4 esp32 i2c_reg.h: sixteen slots; i2c_ll.h: opcodes 0/1/2/3/4.
impl I2c<16> { pub fn new_classic() -> Self { Self::with_slots() } }
// Non-generic method bodies keep one modern implementation across S3/C3/C6.
macro_rules! i2c_impl { ($n:literal) => {
impl I2c<$n> {
    fn with_slots() -> Self {
        I2c { regs: RegRam::new(), tx: VecDeque::new(), rx: VecDeque::new(), int_raw: 0, int_ena: 0, program: Box::new(Program { cmd: [0; $n], external_clock_config: None, stretch: 0, timed_out: false, held_ack: None }),
              devices: Vec::new(), cur: Vec::new(), remaining: None, pins: None, expect_addr: false, nack: false, log: false, transactions: 0,
              command_index: 0, byte_index: 0 }
    }
    /// C6 supplies its PCR divider in the S3/C3 CLK_CONF layout.
    pub fn set_external_clock_config(&mut self, config: Option<u32>) { self.program.external_clock_config = config; }
    /// A device attached at an occupied address and pin pair replaces the one there: a board swapped before
    /// boot (`esp32sim_set_measured_te`) must not leave the old board's devices answering.
    pub fn attach(&mut self, addr: u8, dev: Box<dyn I2cDevice>) {
        match self.devices.iter_mut().find(|(attached, old)| *attached == addr && old.pins() == dev.pins()) {
            Some(slot) => slot.1 = dev,
            None => self.devices.push((addr, dev)),
        }
    }
    pub fn has_pinned_devices(&self) -> bool { self.devices.iter().any(|(_, d)| d.pins().is_some()) }
    /// Current controller route, supplied by the SoC before starting a command list.
    pub fn set_pins(&mut self, pins: Option<(u8, u8)>) {
        if self.pins != pins { self.cur.clear(); }
        self.pins = pins;
    }
    /// Remove a device, returning it so the host can move it to another bus or address.
    /// Other selected recipients remain active. With none left, writes NACK and reads return 0xff.
    pub fn detach(&mut self, addr: u8) -> Option<Box<dyn I2cDevice>> {
        let index = self.devices.iter().position(|(attached, _)| *attached == addr)?;
        self.cur.retain_mut(|cur| { if *cur == index { return false; } *cur -= usize::from(*cur > index); true });
        Some(self.devices.remove(index).1)
    }
    /// Remove every device without resetting registers, FIFOs or interrupt status.
    pub fn clear_devices(&mut self) {
        self.cur.clear();
        self.devices.clear();
    }
    pub fn has_device(&self, addr: u8) -> bool { self.devices.iter().any(|(attached, _)| *attached == addr) }
    /// The block's reset line (SYSTEM_PERIP_RST_EN0.I2C_EXT0_RST bit 7, S3 also I2C_EXT1_RST bit 18; IDF
    /// v5.5.4 system_reg.h S3:446-448 and :512-514, C3:465-467): stops a transaction, including one held
    /// by a stretching device, and clears registers, FIFOs, commands and interrupts. Attached devices,
    /// the pin route and an external (PCR) clock stay. Those chips define no SOC_I2C_SUPPORT_HW_FSM_RST
    /// (soc_caps.h S3:215, C3:201), so i2c_master.c `s_i2c_hw_fsm_reset` (:117-153) pulses this after
    /// a timeout instead of CTR.FSM_RST, then reprograms the block.
    pub fn reset(&mut self) {
        self.idle();
        self.regs = RegRam::new(); self.tx.clear(); self.rx.clear(); self.int_raw = 0; self.int_ena = 0;
        self.program.cmd = [0; $n]; self.nack = false; self.command_index = 0; self.byte_index = 0;
    }
    #[inline(always)]
    pub fn is_active(&self) -> bool { self.remaining.is_some() }
    pub fn irq(&self) -> bool { self.int_raw & self.int_ena != 0 }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            // IDF v5.5.4 S3 i2c_reg.h:173-179: BUS_BUSY bit 4. RESP_REC (bit 0; same position in
            // components/soc/{esp32s3,esp32c3,esp32c6}/register/soc/i2c_reg.h, IDF v5.5.4) is set while
            // the slave has acknowledged. The S3 and C6 headers describe it the other way round
            // ("0: ACK, 1: NACK"); an ESP32-C3 (rev v0.4) reads 1 after an acknowledged read and 0 after
            // a NACK, and esp-hal's blocking driver (1.0.0-rc.0, `check_errors`, every chip but the
            // classic ESP32) reports a data NACK when TRANS_COMPLETE is set and RESP_REC is clear. The
            // model had it inverted, so every esp-hal transaction whose completion the driver looked at
            // failed. The classic controller keeps its old value: nothing reads it there.
            0x08 => (if $n == 16 { self.nack } else { !self.nack } as u32) | ((self.is_active() as u32) << 4) | (u32::from($n == 16 && self.int_raw & INT_TIMEOUT != 0) << 2) | ((self.rx.len() as u32 & 0x3f) << 8) | ((self.tx.len() as u32 & 0x3f) << 18),   // SR: resp_rec, bus_busy, rxfifo_cnt, txfifo_cnt
            0x14 => ((self.rx.len() as u32 & 0x1f) << 5) | ((self.tx.len() as u32 & 0x1f) << 15),                        // FIFO_ST: waddr = count, raddr = 0
            0x1c => self.rx.pop_front().unwrap_or(0) as u32,
            0x20 => self.int_raw,
            0x28 => self.int_ena,
            0x2c => self.int_raw & self.int_ena,
            0x58..=0x74 => self.program.cmd[((off - 0x58) / 4) as usize],
            0x78..=0x94 if $n == 16 => self.program.cmd[((off - 0x58) / 4) as usize],
            _ => self.regs.read(off),
        }
    }

    /// FIFO reset bits are independent and may both be set by one write.
    #[allow(clippy::possible_missing_else)]
    pub fn write(&mut self, off: u32, v: u32) {
        match off {
            // IDF v5.5.4 components/soc/esp32s3/register/soc/i2c_reg.h:
            // TRANS_START bit 5 (72-78), FSM_RST bit 10 (111-117).
            // Reset cancellation of a pending callback is inferred.
            0x04 => {
                // Classic IDF v5.5.4 components/soc/esp32/register/soc/i2c_reg.h:
                // CTR has no FSM_RST field. Preserve unmodeled bit 10 in register RAM;
                // this readback policy is inferred, not a silicon claim for a reserved bit.
                let reset_mask = if $n == 16 { 0 } else { 1 << 10 };
                let reset = v & reset_mask != 0;
                self.regs.write(off, v & !((1 << 5) | reset_mask));
                if reset { self.idle(); self.nack = false; }
                if v & (1 << 5) != 0 { self.run(); }
            }               // CTR.TRANS_START
            0x18 => { if v & (1 << 13) != 0 { self.tx.clear(); } if v & (1 << 12) != 0 { self.rx.clear(); } self.regs.write(off, v & !(3 << 12)); }
            0x1c => { if self.tx.len() < 32 { self.tx.push_back(v as u8); } }
            0x24 => self.int_raw &= !v,
            0x28 => self.int_ena = v,
            0x58..=0x74 => self.program.cmd[((off - 0x58) / 4) as usize] = v & !(1 << 31),
            0x78..=0x94 if $n == 16 => self.program.cmd[((off - 0x58) / 4) as usize] = v & !(1 << 31),
            // SCL_SP_CONF.SCL_RST_SLV_EN (bit 0) is R/W/SC: IDF v5.5.4 i2c_reg.h S3:1308-1313, C3:977-1000,
            // C6:1336-1344. Nothing models a slave stuck on SDA, so the clear-bus pulses finish at once. C3 and
            // C6 i2c_ll_master_is_bus_clear_done (C3:819-822, C6:793-796) poll the bit, and i2c_master.c:97-104
            // otherwise spins 50 ms and fails the reset that follows a TIME_OUT.
            0x80 if $n == 8 => self.regs.write(off, v & !1),
            _ => self.regs.write(off, v),
        }
    }

    fn op(&self) -> u32 {
        { let op = (self.program.cmd[usize::from(self.command_index)] >> 11) & 7;
          if $n == 16 { match op { 0 => 6, 2 => 3, 3 => 2, op => op } } else { op } }
    }

    // IDF v5.5.4 components/hal/esp32s3/include/hal/i2c_ll.h:205-235:
    // divider = NUM + 1 + B/A (the register-header A/B prose is reversed).
    // components/soc/esp32s3/register/soc/i2c_reg.h:1043-1074; C3 has the same fields.
    // C6 uses PCR instead. clk_tree_defs.h:39 (C6:47) gives nominal 17.5 MHz
    // RC_FAST; XTAL is modeled at 40 MHz and APB at 80 MHz. IDF 4.4 uses a
    // nominal 20 MHz RC clock; this model does not reproduce oscillator calibration.
    fn clock_ticks(&self, cycles: u64) -> u64 {
        let c = self.program.external_clock_config.unwrap_or_else(|| self.regs.read(0x54));
        let a = u128::from((c >> 8) & 63);
        let b = u128::from((c >> 14) & 63);
        let denominator = a.max(1);
        let divisor = (u128::from(c & 255) + 1) * denominator + if a > 0 { b } else { 0 };
        let hz = if c & (1 << 20) != 0 { 17_500_000 } else { 40_000_000 };
        // u128: a 2^31-cycle timeout through the largest divider overflows u64 before the division.
        u64::try_from((u128::from(cycles) * divisor * 80_000_000).div_ceil(hz * denominator)).unwrap_or(u64::MAX).max(1)
    }

    // Inferred byte/ACK timing, not measured on hardware. IDF v5.5.4
    // components/hal/{esp32s3,esp32c3,esp32c6}/include/hal/i2c_ll.h
    // master_set_bus_timing (S3:175-201, C6:173-200): low/setup/hold are
    // programmed minus one; high and wait-high are literal. IDF v4.4.7
    // S3:160-171 and C3:164-175 use the same convention.
    // S3 i2c_reg.h:16-26, 932-1006 gives 9-bit periods and 7-bit wait-high.
    fn schedule(&mut self) {
        if usize::from(self.command_index) >= $n { self.remaining = None; return; }
        let mask = 0x1ff;
        let cycles = match self.op() {
            1 | 3 if self.program.cmd[usize::from(self.command_index)] & 255 != 0 => {
                let high = self.regs.read(0x38);
                let extra = (high >> 9) & 127;
                ((self.regs.read(0) & mask) + 1 + (high & mask) + extra) * 9
            }
            op @ (6 | 2) => {
                let off = if op == 6 { 0x40 } else { 0x48 };
                (self.regs.read(off) & mask) + (self.regs.read(off + 4) & mask) + 2
            }
            _ => 0,
        };
        let ticks = self.clock_ticks(cycles.into());
        self.remaining = Some(if $n == 8 && self.program.stretch != 0 { self.stretched(ticks) } else { ticks });
    }

    // A device holding SCL low delays the next step by the hold. TO.TIME_OUT_VALUE is "2^tout in core
    // clock cycle" (IDF v5.5.4 i2c_ll.h i2c_ll_set_tout, S3:359-369, C3:351-361, C6:325-335; v4.4.7 S3:309-312,
    // C3:295-298), enabled by TIME_OUT_EN: bits 4:0 and 5 at 0xc in i2c_reg.h S3:232-247, C6:232-247, C3:177-189
    // (C3 names the value field I2C_TIME_OUT_REG). The S3/C6 register prose says APB cycles; i2c_ll.h derives
    // tout from I2C_SCLK half-periods (S3:110-112), which this follows. A hold past the timeout raises
    // TIME_OUT_INT that many cycles into it; ending the command list there is inferred. A hold before the ACK
    // replaces the byte's step with the hold (the byte's nine clocks already ran; on the bus the ninth follows
    // the hold, so the byte still ends `stretch` late) and its SCL-low time began a clock period, ticks / 9, ago.
    fn stretched(&mut self, ticks: u64) -> u64 {
        let stretch = std::mem::take(&mut self.program.stretch);
        let held = self.program.held_ack.is_some();
        let to = self.regs.read(0x0c);
        if to & (1 << 5) != 0 {
            let limit = self.clock_ticks(1 << (to & 31));
            if stretch > limit { self.program.timed_out = true; return if held { limit.saturating_sub(ticks / 9) } else { limit }; }
        }
        if held { stretch } else { ticks.saturating_add(stretch) }
    }

    /// Longest hold the selected devices ask for after the byte just exchanged, at 80 ticks a microsecond.
    fn ask_stretch(&mut self) {
        let mut ns = 0;
        for &k in &self.cur { ns = ns.max(self.devices[k].1.stretch_ns()); }
        self.program.stretch = ns.saturating_mul(80).div_ceil(1000);
    }

    fn idle(&mut self) {
        self.remaining = None; self.cur.clear(); self.expect_addr = false;
        self.program.stretch = 0; self.program.timed_out = false; self.program.held_ack = None;
    }

    fn run(&mut self) {
        if self.is_active() { return; }
        self.nack = false;
        self.program.stretch = 0; self.program.timed_out = false;
        self.transactions += 1;
        self.command_index = 0;
        self.byte_index = 0;
        self.schedule();
        // Classic adapter retains its synchronous transaction model; modern controllers
        // retain #199's scheduled byte callbacks and clock selection.
        if $n == 16 { self.advance(u64::MAX); }
    }

    fn advance(&mut self, mut ticks: u64) {
        while let Some(remaining) = self.remaining {
            if ticks < remaining { self.remaining = Some(remaining - ticks); return; }
            ticks -= remaining;
            self.step();
            if self.is_active() { self.schedule(); }
        }
    }

    fn step(&mut self) {
        // The FSM stops where the slave held SCL: no further callbacks, no STOP, command not done.
        if $n == 8 && self.program.timed_out { self.idle(); self.int_raw |= INT_TIMEOUT; return; }
        let i = usize::from(self.command_index);
        let c = self.program.cmd[i];
        let n = c as u8;
        match self.op() {
            6 => self.expect_addr = true,
            1 if self.byte_index < n => {
                // The second step of a byte held before its ACK: the device answered when the hold began.
                let ack = if let Some(ack) = self.program.held_ack.take() { ack } else {
                    let b = self.tx.pop_front().unwrap_or(0);
                    // Asked inside the callback loops: a second pass over `cur` cost ~12 more host instructions a byte.
                    let mut hold = 0;
                    let ack = if self.expect_addr {
                        self.expect_addr = false;
                        let addr = b >> 1; let rd = b & 1 != 0;
                        self.cur.clear();
                        for (k, (configured, device)) in self.devices.iter_mut().enumerate() {
                            if (device.pins().is_none() || device.pins() == self.pins) && device.start_address(*configured, addr, rd) {
                                self.cur.push(k);
                                if $n == 8 { hold = hold.max(device.stretch_before_ack_ns()); }
                            }
                        }
                        if self.log { eprintln!("[i2c] start addr {addr:#04x} read={rd}"); }
                        !self.cur.is_empty()
                    } else {
                        if self.log { eprintln!("[i2c]   write {b:#04x}"); }
                        let mut ack = false;
                        for &k in &self.cur {
                            let (addr, device) = &mut self.devices[k];
                            ack |= device.write(b);
                            *addr = device.address(*addr);
                            if $n == 8 { hold = hold.max(device.stretch_before_ack_ns()); }
                        }
                        ack
                    };
                    // The longest hold wins, as for `stretch_ns`; `stretch` is zero here (`schedule` took it).
                    if hold != 0 { self.program.stretch = hold.saturating_mul(80).div_ceil(1000); self.program.held_ack = Some(ack); return; }
                    ack
                };
                if !ack && c & (1 << 8) != 0 {
                    self.nack = true; self.int_raw |= INT_NACK; self.program.cmd[i] |= 1 << 31;
                    self.cur.clear(); self.remaining = None;
                    return;
                }
                if $n == 8 { self.ask_stretch(); }
                self.byte_index += 1;
                if self.byte_index < n { return; }
            }
            3 if self.byte_index < n => {
                let mut b = 0xff;
                for &k in &self.cur { b &= self.devices[k].1.read(); }
                if self.log { eprintln!("[i2c]   read  {b:#04x}"); }
                if self.rx.len() < 32 { self.rx.push_back(b); }
                if $n == 8 { self.ask_stretch(); }
                self.byte_index += 1;
                if self.byte_index < n { return; }
            }
            1 | 3 => {}
            2 => {
                for &k in &self.cur { self.devices[k].1.stop(); }
                self.cur.clear(); self.int_raw |= INT_TRANS_COMPLETE; self.remaining = None;
            }
            4 => { self.int_raw |= INT_END_DETECT; self.remaining = None; }
            _ => self.remaining = None,
        }
        self.program.cmd[i] |= 1 << 31;
        self.command_index += 1;
        self.byte_index = 0;
    }

}

impl Device for I2c<$n> {
    fn read(&mut self, off: u32) -> u32 { I2c::<$n>::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { I2c::<$n>::write(self, off, v); WriteEffect::NONE }
    fn irq_sources(&self) -> u64 { self.irq() as u64 }
    fn clock(&self) -> Option<ClockDomain> { self.is_active().then_some(ClockDomain::Apb) }
    fn tick(&mut self, ticks: u64) { self.advance(ticks); }
    fn has_deadline(&self) -> bool { self.is_active() }
    fn next_deadline(&self) -> Option<u64> { self.remaining }
    fn debug(&mut self, on: bool) { self.log = on; }
}

} }
i2c_impl!(8);
i2c_impl!(16);

impl Default for I2c { fn default() -> Self { Self::new() } }

// ------------------------------------------------------------------ devices

/// Generic 8-bit-register device (audio codecs etc.): first written byte selects the register,
/// following bytes / reads auto-increment.
pub struct Reg8Device { pub name: &'static str, pub regs: [u8; 256], ptr: u8, first: bool }
impl Reg8Device {
    pub fn new(name: &'static str, defaults: &[(u8, u8)]) -> Self { let mut d = Reg8Device { name, regs: [0; 256], ptr: 0, first: true }; for &(r, v) in defaults { d.regs[r as usize] = v; } d }
}
impl I2cDevice for Reg8Device {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool { if self.first { self.ptr = b; self.first = false; } else { self.regs[self.ptr as usize] = b; self.ptr = self.ptr.wrapping_add(1); } true }
    fn read(&mut self) -> u8 { let v = self.regs[self.ptr as usize]; self.ptr = self.ptr.wrapping_add(1); v }
}


#[cfg(test)]
mod classic_tests {
    use super::*;
    #[test]
    fn classic_executes_sixteen_slots_and_old_stop_opcode() {
        let mut classic = I2c::new_classic();
        for i in 0..15 { classic.write(0x58 + 4 * i, 0); }
        classic.write(0x94, 3 << 11);
        classic.write(4, 1 << 5);
        assert_ne!(classic.read(0x94) & (1 << 31), 0);
        assert_ne!(classic.int_raw & INT_TRANS_COMPLETE, 0);
        let mut modern = I2c::new();
        modern.write(0x94, 3 << 11);
        modern.write(0x58, 2 << 11);
        modern.write(4, 1 << 5);
        modern.advance(u64::MAX);
        assert_eq!(modern.read(0x94), 3 << 11);
        assert_ne!(modern.int_raw & INT_TRANS_COMPLETE, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    /// Answers 0xa5, NACKs 0xee, logs start (0x100 | read), written bytes, reads (0x200) and stop (0x300), and
    /// after each exchanged byte holds SCL low for the next planned time (`pre`: before the ACK).
    struct Stretcher { plan: VecDeque<u64>, log: Rc<RefCell<Vec<u32>>>, pre: VecDeque<u64> }
    impl I2cDevice for Stretcher {
        fn start(&mut self, read: bool) -> bool { self.log.borrow_mut().push(0x100 | read as u32); true }
        fn write(&mut self, b: u8) -> bool { self.log.borrow_mut().push(b.into()); b != 0xee }
        fn read(&mut self) -> u8 { self.log.borrow_mut().push(0x200); 0xa5 }
        fn stop(&mut self) { self.log.borrow_mut().push(0x300); }
        fn stretch_ns(&mut self) -> u64 { self.plan.pop_front().unwrap_or(0) }
        fn stretch_before_ack_ns(&mut self) -> u64 { self.pre.pop_front().unwrap_or(0) }
    }
    // 40 MHz XTAL, divider 1: 2 ticks a cycle. RSTART/STOP 199 + 199 + 2 cycles; a byte 9 x (199 + 1 + 200).
    const RSTART: u64 = 800; const BYTE: u64 = 7200; const STOP: u64 = 800; const BIT: u64 = BYTE / 9;
    const READ_ONE: [u32; 4] = [6 << 11, (1 << 11) | (1 << 8) | 1, (3 << 11) | 1, 2 << 11];
    const WRITE_TWO: [u32; 3] = [6 << 11, (1 << 11) | (1 << 8) | 3, 2 << 11];
    fn bus(plan: &[u64], to: Option<u32>) -> (I2c, Rc<RefCell<Vec<u32>>>) { held_bus(&[], plan, to) }
    fn held_bus(pre: &[u64], plan: &[u64], to: Option<u32>) -> (I2c, Rc<RefCell<Vec<u32>>>) {
        let mut i = I2c::new();
        timing(&mut i);
        if let Some(to) = to { i.write(0x0c, to); }
        let log = Rc::default();
        i.attach(0x42, Box::new(Stretcher { plan: plan.iter().copied().collect(), log: Rc::clone(&log), pre: pre.iter().copied().collect() }));
        (i, log)
    }
    fn timing(i: &mut I2c) {
        for (off, value) in [(0, 199), (0x38, 200), (0x40, 199), (0x44, 199), (0x48, 199), (0x4c, 199)] { i.write(off, value); }
    }
    fn start(i: &mut I2c, tx: &[u8], cmds: &[u32]) {
        for &b in tx { i.write(0x1c, b.into()); }
        for (n, &cmd) in cmds.iter().enumerate() { i.write(0x58 + 4 * n as u32, cmd); }
        i.write(4, 1 << 5);
    }
    fn rx_count(i: &mut I2c) -> u32 { i.read(8) >> 8 & 63 }

    #[test]
    fn non_stretching_device_keeps_byte_deadlines_and_interrupts() {
        let (mut i, log) = bus(&[], Some((1 << 5) | 20));
        start(&mut i, &[0x85], &READ_ONE);
        assert_eq!(i.next_deadline(), Some(RSTART));
        i.advance(RSTART);
        assert_eq!(i.next_deadline(), Some(BYTE));
        i.advance(2 * BYTE - 1);
        assert_eq!(rx_count(&mut i), 0);
        i.advance(1);
        assert_eq!(i.read(0x1c), 0xa5);
        i.advance(STOP - 1);
        assert_eq!(i.int_raw, 0);
        i.advance(1);
        assert_eq!((i.int_raw, i.is_active()), (INT_TRANS_COMPLETE, false));
        assert_eq!(*log.borrow(), [0x101, 0x200, 0x300]);
    }

    #[test]
    fn stretch_after_address_delays_the_read_by_its_length() {
        let (mut i, log) = bus(&[100_000], None);
        start(&mut i, &[0x85], &READ_ONE);
        // 100 us at 80 ticks a microsecond.
        i.advance(RSTART + BYTE + 8000 + BYTE - 1);
        assert_eq!((rx_count(&mut i), log.borrow().clone()), (0, vec![0x101]));
        i.advance(1);
        assert_eq!(i.read(0x1c), 0xa5);
        i.advance(STOP);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
        assert_eq!(i.read(8) & 1, 1, "address ACKed");
        assert_eq!(*log.borrow(), [0x101, 0x200, 0x300]);
    }

    #[test]
    fn stretch_after_a_data_byte_delays_the_next_byte_and_keeps_acks() {
        let (mut i, log) = bus(&[0, 50_000], None);
        start(&mut i, &[0x84, 0x10, 0x20], &WRITE_TWO);
        i.advance(RSTART + 2 * BYTE + 4000 + BYTE - 1);
        assert_eq!(*log.borrow(), [0x100, 0x10]);
        i.advance(1);
        assert_eq!(*log.borrow(), [0x100, 0x10, 0x20]);
        i.advance(STOP - 1);
        assert_eq!(i.int_raw, 0);
        i.advance(1);
        assert_eq!((i.int_raw, i.read(8) & 1), (INT_TRANS_COMPLETE, 1));
        assert_eq!(*log.borrow(), [0x100, 0x10, 0x20, 0x300]);
    }

    #[test]
    fn stretch_within_the_timeout_completes() {
        // TO = 20: 2^20 cycles = 2^21 ticks (26 ms); 1 ms = 80_000 ticks.
        let (mut i, _) = bus(&[1_000_000], Some((1 << 5) | 20));
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + 2 * BYTE + 80_000 + STOP - 1);
        assert_eq!(i.int_raw, 0);
        i.advance(1);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
    }

    #[test]
    fn stretch_with_timeout_disabled_waits_for_the_device() {
        let (mut i, _) = bus(&[30_000_000], Some(20));
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + 2 * BYTE + 2_400_000 + STOP - 1);
        assert_eq!(i.int_raw, 0);
        i.advance(1);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
    }

    #[test]
    fn stretch_beyond_the_timeout_raises_time_out_and_idles_the_fsm() {
        let (mut i, log) = bus(&[30_000_000], Some((1 << 5) | 20));
        i.write(0x28, INT_TIMEOUT);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + BYTE + (1 << 21) - 1);
        assert_eq!((i.int_raw, i.is_active()), (0, true));
        i.advance(1);
        assert_eq!((i.int_raw, i.irq(), i.is_active()), (INT_TIMEOUT, true, false));
        assert_eq!(i.read(8) >> 4 & 1, 0, "bus not busy");
        assert_eq!(rx_count(&mut i), 0);
        assert_eq!(i.read(0x60) >> 31, 0, "read command not done");
        i.advance(u64::MAX);
        assert_eq!(*log.borrow(), [0x101], "no read, no STOP");
        // The driver clears the interrupt, resets the FSM and retries; the device has stopped stretching.
        i.write(0x24, INT_TIMEOUT);
        i.write(4, 1 << 10);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + 2 * BYTE + STOP);
        assert_eq!((i.int_raw, i.read(0x1c)), (INT_TRANS_COMPLETE, 0xa5));
    }

    #[test]
    fn fsm_reset_drops_a_pending_stretch_and_timeout() {
        let (mut i, _) = bus(&[30_000_000], Some((1 << 5) | 20));
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + BYTE);
        i.write(4, 1 << 10);
        assert!(!i.is_active());
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + 2 * BYTE + STOP);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
    }

    #[test]
    fn extreme_guest_timeout_divider_and_stretch_do_not_panic() {
        let (mut i, _) = bus(&[u64::MAX], Some(u32::MAX));
        i.write(0x54, u32::MAX);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(u64::MAX);
        assert_eq!(i.int_raw, INT_TIMEOUT);
        let (mut i, _) = bus(&[u64::MAX, u64::MAX], None);
        i.write(0x54, u32::MAX);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(u64::MAX);
        i.advance(u64::MAX);
        // Before the ACK: the shortest timeout, under one bit of the slowest clock, and no timeout.
        for (to, clk) in [(Some(u32::MAX), u32::MAX), (Some(1 << 5), u32::MAX), (Some(1 << 5), 0), (None, u32::MAX)] {
            let (mut i, _) = held_bus(&[u64::MAX; 3], &[u64::MAX; 3], to);
            i.write(0x54, clk);
            start(&mut i, &[0x84, 0x10, 0x20], &WRITE_TWO);
            for _ in 0..8 { i.advance(u64::MAX); }
        }
    }

    #[test]
    fn classic_controller_ignores_stretch() {
        let mut i = I2c::new_classic();
        let log = Rc::default();
        i.attach(0x42, Box::new(Stretcher { plan: [u64::MAX; 4].into(), log: Rc::clone(&log), pre: [u64::MAX; 4].into() }));
        i.write(0x0c, (1 << 5) | 1);
        i.write(0x1c, 0x85);
        for (n, cmd) in [0, (1 << 11) | (1 << 8) | 1, (2 << 11) | 1, 3 << 11].into_iter().enumerate() { i.write(0x58 + 4 * n as u32, cmd); }
        i.write(4, 1 << 5);
        assert_eq!((i.int_raw, i.read(0x1c)), (INT_TRANS_COMPLETE, 0xa5));
        assert_eq!(*log.borrow(), [0x101, 0x200, 0x300]);
    }

    #[test]
    fn scl_reset_pulses_self_clear() {
        let mut i = I2c::new();
        i.write(0x80, (9 << 1) | 1);
        assert_eq!(i.read(0x80), 9 << 1);
    }

    /// The S3/C3 recovery from a timeout: the block's reset line, not FSM_RST, ends a hold.
    #[test]
    fn block_reset_ends_a_hold_and_a_retry_completes() {
        let (mut i, log) = bus(&[30_000_000], Some((1 << 5) | 20));
        i.write(0x28, INT_TIMEOUT);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + BYTE + 1000);
        assert!(i.is_active(), "held");
        i.reset();
        assert_eq!((i.is_active(), i.read(8), i.int_raw, i.int_ena, i.read(0x0c), i.read(0x5c)), (false, 1, 0, 0, 0, 0), "idle, FIFOs empty, registers cleared");
        // The driver reprograms the block and retries; the device has stopped stretching.
        timing(&mut i);
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + 2 * BYTE + STOP);
        assert_eq!((i.int_raw, i.read(0x1c), rx_count(&mut i)), (INT_TRANS_COMPLETE, 0xa5, 0));
        i.advance(u64::MAX);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
        assert_eq!(*log.borrow(), [0x101, 0x101, 0x200, 0x300], "the held transaction never resumes");
    }

    /// Two devices answer 0x42; the bus waits for the one holding SCL longest, in either attach order.
    #[test]
    fn longest_hold_of_two_devices_on_one_address_wins() {
        struct Alias(Stretcher);
        impl I2cDevice for Alias {
            fn address(&self, _: u8) -> u8 { 0x42 }
            fn start(&mut self, read: bool) -> bool { self.0.start(read) }
            fn write(&mut self, b: u8) -> bool { self.0.write(b) }
            fn read(&mut self) -> u8 { self.0.read() }
            fn stretch_ns(&mut self) -> u64 { self.0.stretch_ns() }
            fn stretch_before_ack_ns(&mut self) -> u64 { self.0.stretch_before_ack_ns() }
        }
        for (before_ack, plan) in [(false, [300_000, 100_000]), (false, [100_000, 300_000]), (true, [300_000, 100_000]), (true, [100_000, 300_000])] {
            let (first, second) = if before_ack { (&[][..], &[plan[1]][..]) } else { (&[plan[1]][..], &[][..]) };
            let (mut i, log) = if before_ack { held_bus(&[plan[0]], &[], None) } else { bus(&[plan[0]], None) };
            i.attach(0x43, Box::new(Alias(Stretcher { plan: first.iter().copied().collect(), log: Rc::clone(&log), pre: second.iter().copied().collect() })));
            start(&mut i, &[0x85], &READ_ONE);
            // 300 us at 80 ticks a microsecond.
            i.advance(RSTART + BYTE + 24_000 + BYTE - 1);
            assert_eq!(rx_count(&mut i), 0, "{plan:?}");
            i.advance(1);
            assert_eq!(rx_count(&mut i), 1, "{plan:?}");
            assert_eq!(*log.borrow(), [0x101, 0x101, 0x200, 0x200]);
        }
        // Before a write data byte's ACK: the second data byte waits for the longer hold.
        for plan in [[300_000, 100_000], [100_000, 300_000]] {
            let (mut i, log) = held_bus(&[0, plan[0]], &[], None);
            i.attach(0x43, Box::new(Alias(Stretcher { plan: [].into(), log: Rc::clone(&log), pre: [0, plan[1]].into() })));
            start(&mut i, &[0x84, 0x10, 0x20], &WRITE_TWO);
            i.advance(RSTART + 2 * BYTE + 24_000 + BYTE - 1);
            assert_eq!(log.borrow().len(), 4, "{plan:?}");
            i.advance(1);
            assert_eq!(*log.borrow(), [0x100, 0x100, 0x10, 0x10, 0x20, 0x20], "{plan:?}");
        }
    }

    /// The SCD30 case: the slave holds SCL after the address byte's eighth bit; its ACK, and the read, follow the hold.
    #[test]
    fn hold_before_ack_on_the_address_byte_delays_the_ack() {
        // A second planned hold would delay the read byte if a read's ACK were held too.
        let (mut i, log) = held_bus(&[100_000, 100_000], &[], Some((1 << 5) | 20));
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + BYTE);
        assert_eq!((log.borrow().clone(), i.is_active(), i.read(0x5c) >> 31), (vec![0x101], true, 0), "address seen, ACK held");
        // 100 us at 80 ticks a microsecond, before the ACK clock; the byte then completes.
        i.advance(8000 + BYTE - 1);
        assert_eq!((rx_count(&mut i), i.read(0x5c) >> 31), (0, 1));
        i.advance(1);
        assert_eq!(i.read(0x1c), 0xa5);
        i.advance(STOP - 1);
        assert_eq!(i.int_raw, 0);
        i.advance(1);
        assert_eq!((i.int_raw, i.read(8) & 1), (INT_TRANS_COMPLETE, 1));
        assert_eq!(*log.borrow(), [0x101, 0x200, 0x300]);
    }

    #[test]
    fn hold_before_ack_on_a_write_byte_completes_within_the_timeout() {
        // TO = 20: 2^21 ticks (26 ms); 1 ms = 80_000 ticks held before the first data byte's ACK.
        let (mut i, log) = held_bus(&[0, 1_000_000], &[], Some((1 << 5) | 20));
        start(&mut i, &[0x84, 0x10, 0x20], &WRITE_TWO);
        i.advance(RSTART + 2 * BYTE + 80_000 + BYTE - 1);
        assert_eq!((log.borrow().clone(), i.int_raw), (vec![0x100, 0x10], 0));
        i.advance(1);
        assert_eq!(*log.borrow(), [0x100, 0x10, 0x20]);
        i.advance(STOP);
        assert_eq!((i.int_raw, i.read(8) & 1), (INT_TRANS_COMPLETE, 1));
        assert_eq!(*log.borrow(), [0x100, 0x10, 0x20, 0x300]);
    }

    /// A NACK the device decided on reaches the master after the hold, not before.
    #[test]
    fn nack_after_a_hold_before_ack_arrives_when_the_hold_ends() {
        let (mut i, log) = held_bus(&[0, 50_000], &[], None);
        start(&mut i, &[0x84, 0xee, 0x20], &WRITE_TWO);
        i.advance(RSTART + 2 * BYTE + 4000 - 1);
        assert_eq!((i.int_raw, i.is_active()), (0, true));
        i.advance(1);
        assert_eq!((i.int_raw, i.is_active(), i.read(8) & 1), (INT_NACK, false, 0));
        assert_eq!(*log.borrow(), [0x100, 0xee]);
    }

    /// TIME_OUT_INT fires 2^tout cycles after SCL went low at the eighth bit; no ACK, NACK or further callback.
    #[test]
    fn hold_before_ack_beyond_the_timeout_raises_time_out_and_idles() {
        for (pre, tx, cmds, done_at, held) in [
            (&[30_000_000][..], &[0x85][..], &READ_ONE[..], RSTART + BYTE, vec![0x101]),
            (&[0, 30_000_000][..], &[0x84, 0x10, 0x20][..], &WRITE_TWO[..], RSTART + 2 * BYTE, vec![0x100, 0x10]),
        ] {
            let (mut i, log) = held_bus(pre, &[], Some((1 << 5) | 20));
            i.write(0x28, INT_TIMEOUT);
            start(&mut i, tx, cmds);
            i.advance(done_at - BIT + (1 << 21) - 1);
            assert_eq!((i.int_raw, i.is_active()), (0, true));
            i.advance(1);
            assert_eq!((i.int_raw, i.irq(), i.is_active(), i.read(8) >> 4 & 1), (INT_TIMEOUT, true, false, 0), "{held:x?}");
            assert_eq!(i.read(0x5c) >> 31, 0, "write command not done");
            i.advance(u64::MAX);
            assert_eq!(*log.borrow(), held, "no further byte, no STOP");
            // The driver clears the interrupt, resets the FSM and FIFOs and retries; the device has stopped stretching.
            i.write(0x24, INT_TIMEOUT);
            i.write(4, 1 << 10);
            i.write(0x18, 3 << 12);
            start(&mut i, &[0x85], &READ_ONE);
            i.advance(RSTART + 2 * BYTE + STOP);
            assert_eq!((i.int_raw, i.read(0x1c)), (INT_TRANS_COMPLETE, 0xa5));
        }
    }

    /// FSM_RST (C6/P4/S31) or the block reset (S3/C3) during the hold drops the held ACK: the retry's address
    /// byte reaches the device and the old transaction never resumes.
    #[test]
    fn fsm_or_block_reset_during_a_hold_before_ack_ends_it() {
        for block in [false, true] {
            let (mut i, log) = held_bus(&[30_000_000], &[], Some((1 << 5) | 20));
            start(&mut i, &[0x85], &READ_ONE);
            i.advance(RSTART + BYTE + 1000);
            assert!(i.is_active(), "held");
            if block { i.reset(); timing(&mut i); } else { i.write(4, 1 << 10); }
            assert!(!i.is_active());
            start(&mut i, &[0x85], &READ_ONE);
            i.advance(RSTART + 2 * BYTE + STOP);
            assert_eq!((i.int_raw, i.read(0x1c), rx_count(&mut i)), (INT_TRANS_COMPLETE, 0xa5, 0), "block reset {block}");
            i.advance(u64::MAX);
            assert_eq!(*log.borrow(), [0x101, 0x101, 0x200, 0x300], "block reset {block}");
        }
    }

    /// Holds before and after one ACK add up; the timeout applies to each SCL-low period on its own.
    #[test]
    fn holds_before_and_after_one_ack_add_up() {
        // TO = 13: 2^14 ticks (205 us); each hold is 150 us (12_000 ticks), together 300 us.
        let (mut i, log) = held_bus(&[150_000], &[150_000], Some((1 << 5) | 13));
        start(&mut i, &[0x85], &READ_ONE);
        i.advance(RSTART + BYTE + 24_000 + BYTE - 1);
        assert_eq!((rx_count(&mut i), i.int_raw), (0, 0));
        i.advance(1);
        assert_eq!(i.read(0x1c), 0xa5);
        i.advance(STOP);
        assert_eq!(i.int_raw, INT_TRANS_COMPLETE);
        assert_eq!(*log.borrow(), [0x101, 0x200, 0x300]);
    }
}
