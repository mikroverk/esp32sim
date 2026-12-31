//! TI INA226 I2C power monitor; register behaviour from SBOS547C (August 2026), sections 6.5 and 7.1.
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

const CONVERSION_US: [u64; 8] = [140, 204, 332, 588, 1100, 2116, 4156, 8244];
const AVERAGES: [u64; 8] = [1, 4, 16, 64, 128, 256, 512, 1024];

/// The host supplies bus voltage and shunt voltage; conversions follow guest time.
pub struct Ina226 {
    regs: [u16; 8], ptr: u8, bytes: u8, msb: u8, out: u16,
    clock: Arc<ImuMotion>, hz: u64, next: Option<u64>, bus_v: f64, shunt_mv: f64,
}
impl Ina226 {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 8], ptr: 0, bytes: 0, msb: 0, out: 0, clock, hz: hz.max(1), next: None, bus_v: 5.0, shunt_mv: 10.0 };
        d.reset(); d
    }
    fn now(&self) -> u64 { self.clock.cycle.load(Relaxed) }
    fn period(&self) -> u64 {
        let c = self.regs[0];
        let shunt = if c & 1 != 0 { CONVERSION_US[((c >> 3) & 7) as usize] } else { 0 };
        let bus = if c & 2 != 0 { CONVERSION_US[((c >> 6) & 7) as usize] } else { 0 };
        let us = AVERAGES[((c >> 9) & 7) as usize] * (shunt + bus);
        ((u128::from(us) * u128::from(self.hz)).div_ceil(1_000_000)).min(u128::from(u64::MAX)) as u64
    }
    fn schedule(&mut self) { self.next = (self.regs[0] & 3 != 0).then(|| self.now().saturating_add(self.period().max(1))); }
    fn reset(&mut self) { self.regs = [0; 8]; self.regs[0] = 0x4127; self.schedule(); }
    /// Stage values for the next conversion; non-finite inputs are ignored.
    pub fn set_input(&mut self, bus_v: f64, shunt_mv: f64) {
        if !bus_v.is_finite() || !shunt_mv.is_finite() { return; }
        self.sync(); self.bus_v = bus_v.clamp(0.0, 36.0); self.shunt_mv = shunt_mv.clamp(-81.92, 81.9175);
    }
    fn capture(&mut self) {
        let mode = self.regs[0] & 3;
        let mut overflow = false;
        if mode & 1 != 0 {
            let raw = (self.shunt_mv / 0.0025).round().clamp(-32768.0, 32767.0) as i16;
            self.regs[1] = raw as u16;
            let current = i64::from(raw) * i64::from(self.regs[5]) / 2048;
            overflow |= !(-32768..=32767).contains(&current);
            self.regs[4] = current.clamp(-32768, 32767) as i16 as u16;
        }
        if mode & 2 != 0 {
            self.regs[2] = (self.bus_v / 0.00125).round().clamp(0.0, 32767.0) as u16;
            let power = i64::from(self.regs[4] as i16).abs() * i64::from(self.regs[2]) / 20000;
            overflow |= power > 65535;
            self.regs[3] = power.min(65535) as u16;
        }
        let mask = self.regs[6]; let limit = self.regs[7];
        let alert = if mask & 0x8000 != 0 { mode & 1 != 0 && (self.regs[1] as i16) > limit as i16 }
            else if mask & 0x4000 != 0 { mode & 1 != 0 && (self.regs[1] as i16) < limit as i16 }
            else if mask & 0x2000 != 0 { mode & 2 != 0 && self.regs[2] > limit }
            else if mask & 0x1000 != 0 { mode & 2 != 0 && self.regs[2] < limit }
            else { mask & 0x0800 != 0 && mode & 2 != 0 && self.regs[3] > limit };
        self.regs[6] = (mask & !0x1c) | if alert || mask & 0x11 == 0x11 { 0x10 } else { 0 } | 8 | if overflow { 4 } else { 0 };
    }
    fn sync(&mut self) {
        let Some(next) = self.next else { return };
        let now = self.now(); if now < next { return; }
        self.capture();
        self.next = if self.regs[0] & 4 == 0 { None } else {
            let p = self.period().max(1); Some(next.saturating_add(((now - next) / p).saturating_add(1).saturating_mul(p)))
        };
    }
    fn register(&self) -> u16 {
        match self.ptr { 0..=7 => self.regs[self.ptr as usize], 0xfe => 0x5449, 0xff => 0x2260, _ => 0 }
    }
    fn write_word(&mut self, v: u16) {
        self.sync();
        match self.ptr {
            0 if v & 0x8000 != 0 => self.reset(),
            0 => { self.regs[0] = (v & 0x0fff) | 0x4000; if v & 3 != 0 { self.regs[6] &= !8; } self.schedule(); }
            5 => self.regs[5] = v & 0x7fff,
            6 => self.regs[6] = (v & 0xfc03) | (self.regs[6] & 0x1c),
            7 => self.regs[7] = v,
            _ => (),
        }
    }
}
impl I2cDevice for Ina226 {
    fn start(&mut self, read: bool) -> bool {
        self.sync(); self.bytes = 0;
        if read { self.out = self.register(); if self.ptr == 6 { self.regs[6] &= !8; if self.regs[6] & 1 != 0 { self.regs[6] &= !0x10; } } }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        match self.bytes { 0 => self.ptr = b, 1 => self.msb = b, _ => self.write_word(u16::from_be_bytes([self.msb, b])) }
        self.bytes = self.bytes.saturating_add(1); true
    }
    fn read(&mut self) -> u8 { let b = if self.bytes & 1 == 0 { (self.out >> 8) as u8 } else { self.out as u8 }; self.bytes = self.bytes.wrapping_add(1); b }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(d: &mut Ina226, r: u8) -> u16 { d.start(false); d.write(r); d.start(true); u16::from_be_bytes([d.read(), d.read()]) }
    fn write(d: &mut Ina226, r: u8, v: u16) { d.start(false); d.write(r); d.write((v >> 8) as u8); d.write(v as u8); }
    #[test]
    fn config_ready_and_reserved_writes() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
        write(&mut d, 5, 0xffff); assert_eq!(read(&mut d, 5), 0x7fff); write(&mut d, 5, 2048);
        write(&mut d, 0, 0x4123); clock.cycle.store(2200, Relaxed);
        write(&mut d, 6, 0xffff); assert_eq!(read(&mut d, 6) & 0x1c, 8);
        write(&mut d, 0, 0x4123); clock.cycle.store(4400, Relaxed);
        assert_eq!(read(&mut d, 6) & 8, 8);
        write(&mut d, 0, 0x4123); clock.cycle.store(6600, Relaxed);
        write(&mut d, 0, 0x4123); assert_eq!(read(&mut d, 6) & 8, 0);
        clock.cycle.store(8800, Relaxed); write(&mut d, 0, 0x4120);
        assert_eq!(read(&mut d, 6) & 8, 8);
    }
    #[test]
    fn negative_shunt_current_and_unsigned_power() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
        d.set_input(11.98, -80.0); write(&mut d, 5, 2560); write(&mut d, 0, 0x4123);
        clock.cycle.store(2200, Relaxed);
        assert_eq!(read(&mut d, 1), 0x8300); assert_eq!(read(&mut d, 4) as i16, -32768);
        assert_eq!(read(&mut d, 3), 15702);
    }
    #[test]
    fn single_channel_timing_and_registers() {
        for (mode, shunt, bus) in [(1, 4000, 0), (2, 0, 4000)] {
            let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
            d.set_input(5.0, 10.0); write(&mut d, 0, 0x4120 | mode);
            clock.cycle.store(1099, Relaxed); assert_eq!(read(&mut d, 6) & 8, 0);
            clock.cycle.store(1100, Relaxed); assert_eq!(read(&mut d, 6) & 8, 8);
            assert_eq!(read(&mut d, 1), shunt); assert_eq!(read(&mut d, 2), bus);
        }
    }
    #[test]
    fn alert_functions_and_priority() {
        for (mask, limit, expected) in [(0x4000, 5000, true), (0x4000, 3000, false),
            (0x2000, 3000, true), (0x2000, 5000, false),
            (0x1000, 5000, true), (0x1000, 3000, false),
            (0x0800, 500, true), (0x0800, 1000, false), (0x6000, 3000, false)] {
            let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
            d.set_input(5.0, 10.0); write(&mut d, 5, 2048); write(&mut d, 7, limit); write(&mut d, 6, mask);
            write(&mut d, 0, 0x4123); clock.cycle.store(2200, Relaxed);
            assert_eq!(read(&mut d, 6) & 0x10 != 0, expected, "mask {mask:04x} limit {limit}");
        }
    }
    #[test]
    fn alert_latch_averaging_and_reserved_registers() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
        write(&mut d, 5, 0x7fff); write(&mut d, 7, 1000); write(&mut d, 6, 0x8001);
        d.set_input(5.0, 80.0); write(&mut d, 0, 0x4327);
        clock.cycle.store(8799, Relaxed); assert_eq!(read(&mut d, 6) & 8, 0);
        clock.cycle.store(8800, Relaxed); assert_eq!(read(&mut d, 6) & 0x1c, 0x1c);
        clock.cycle.store(17600, Relaxed); d.set_input(5.0, 0.0);
        clock.cycle.store(26400, Relaxed); assert_eq!(read(&mut d, 6) & 0x14, 0x10);
        assert_eq!(read(&mut d, 6) & 0x10, 0);
        write(&mut d, 0xfe, 0); assert_eq!(read(&mut d, 0xfe), 0x5449);
        assert_eq!(read(&mut d, 0x80), 0);
    }
    #[test]
    fn datasheet_example_and_triggered_ready() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Ina226::new(clock.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0), 0x4127); assert_eq!(read(&mut d, 0xfe), 0x5449); assert_eq!(read(&mut d, 0xff), 0x2260);
        d.set_input(11.98, 20.0); write(&mut d, 5, 2560); write(&mut d, 0, 0x4123);
        clock.cycle.store(2199, Relaxed); assert_eq!(read(&mut d, 6) & 8, 0);
        clock.cycle.store(2200, Relaxed); assert_eq!(read(&mut d, 6) & 8, 8); assert_eq!(read(&mut d, 6) & 8, 0);
        assert_eq!(read(&mut d, 1), 8000); assert_eq!(read(&mut d, 2), 9584); assert_eq!(read(&mut d, 4), 10000); assert_eq!(read(&mut d, 3), 4792);
        write(&mut d, 0, 0x8000); assert_eq!(read(&mut d, 0), 0x4127); assert_eq!(read(&mut d, 5), 0);
    }
}
