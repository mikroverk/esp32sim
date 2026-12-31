//! Analog Devices ADXL345 I2C accelerometer (datasheet Rev. G, register map and data formatting).
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use esp_periph::i2c::I2cDevice;
use super::imu_motion::{motion_script_screen, ImuMotion};

/// ADXL345 register file and guest-time sampling, with acceleration in g.
pub struct Adxl345 {
    regs: [u8; 256], ptr: u8, first: bool, motion: Arc<ImuMotion>, hz: u64,
    next: Option<u64>, input: [f64; 3],
}
impl Adxl345 {
    pub fn new(motion: Arc<ImuMotion>, hz: u64) -> Self {
        let mut regs = [0; 256]; regs[0] = 0xe5; regs[0x2c] = 0x0a; regs[0x30] = 0x02; // Rev. G, Table 19: FIFO watermark reset.
        Self { regs, ptr: 0, first: true, motion, hz: hz.max(1), next: None, input: [0.0, 0.0, 1.0] }
    }
    fn now(&self) -> u64 { self.motion.cycle.load(Relaxed) }
    // Rev. G, BW_RATE: 0.10 Hz * 2^rate; sleep wakeup rates are 8, 4, 2, 1 Hz.
    fn period(&self) -> u64 {
        let power = self.regs[0x2d];
        let (num, den) = if power & 4 != 0 { (1u128 << (power & 3), 8u128) }
            else { (256u128, 25u128 << (self.regs[0x2c] & 15)) };
        ((u128::from(self.hz) * num / den).max(1).min(u128::from(u64::MAX))) as u64
    }
    /// Set the resting acceleration in g; non-finite inputs are ignored.
    pub fn set_acceleration(&mut self, input: [f64; 3]) {
        if input.iter().all(|v| v.is_finite()) { self.sync(); self.input = input.map(|v| v.clamp(-16.0, 16.0)); }
    }
    fn sync(&mut self) {
        let Some(next) = self.next else { return }; let now = self.now();
        if now < next { return; }
        let period = self.period(); let count = 1u64.saturating_add((now - next) / period);
        let a = if self.motion.mode.load(Relaxed) != 0 {
            motion_script_screen(now as f64 / self.hz as f64).0
        } else { self.input };
        let format = self.regs[0x31]; let range = format & 3;
        let full = format & 8 != 0; let limit = if full { 512i32 << range } else { 512 };
        let counts_per_g = if full { 256.0 } else { 256.0 / (1u32 << range) as f64 };
        for (axis, acceleration) in a.into_iter().enumerate() {
            // OFS registers are signed 15.6 mg/LSB regardless of DATA_FORMAT (Rev. G, OFSX/Y/Z).
            let offset = self.regs[0x1e + axis] as i8 as f64 * 0.0156;
            let mut raw = ((acceleration + offset) * counts_per_g).round().clamp(-(limit as f64), (limit - 1) as f64) as i16;
            // Rev. G, Data Formatting of Upper Data Rates: only full-res or fixed ±2 g lose the LSB.
            if self.regs[0x2d] & 4 == 0 && self.regs[0x2c] & 15 >= 14 && (full || range == 0) { raw &= !1; }
            let aligned = if format & 4 != 0 { raw.wrapping_shl(if full { 6 - range } else { 6 } as u32) } else { raw };
            self.regs[0x32 + axis * 2..0x34 + axis * 2].copy_from_slice(&aligned.to_le_bytes());
        }
        if self.regs[0x2d] & 4 == 0 {
            if self.regs[0x30] & 0x80 != 0 || count > 1 { self.regs[0x30] |= 1; }
            self.regs[0x30] |= 0x80;
        }
        self.next = Some(next.saturating_add(count.saturating_mul(period)));
    }
    fn write_register(&mut self, reg: u8, value: u8) {
        self.sync();
        match reg {
            0x1d..=0x2a | 0x2e | 0x2f | 0x31 | 0x38 => self.regs[reg as usize] = value,
            0x2c | 0x2d => {
                let old = self.regs[reg as usize]; self.regs[reg as usize] = value;
                if old != value {
                    self.next = if self.regs[0x2d] & 8 == 0 { None } else {
                        Some(self.now().saturating_add(self.period()))
                    };
                }
            }
            _ => (),
        }
    }
}
impl I2cDevice for Adxl345 {
    fn start(&mut self, read: bool) -> bool { self.sync(); if !read { self.first = true; } true }
    fn write(&mut self, value: u8) -> bool {
        if self.first { self.ptr = value; self.first = false; }
        else { self.write_register(self.ptr, value); self.ptr = self.ptr.wrapping_add(1); }
        true
    }
    fn read(&mut self) -> u8 {
        let reg = self.ptr; let value = self.regs[reg as usize];
        // Rev. G INT_SOURCE: DATA_READY and overrun clear on data reads.
        if (0x32..=0x37).contains(&reg) { self.regs[0x30] &= !0x81; }
        self.ptr = self.ptr.wrapping_add(1); value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(d: &mut Adxl345, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); (0..n).map(|_| d.read()).collect() }
    fn write(d: &mut Adxl345, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); }
    fn raw(d: &mut Adxl345) -> i16 { let b = read(d, 0x32, 2); i16::from_le_bytes([b[0], b[1]]) }
    #[test]
    fn adxl345_adafruit_sequence_and_reset() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Adxl345::new(clock.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0, 1), [0xe5]); assert_eq!(read(&mut d, 0x2c, 2), [10, 0]);
        write(&mut d, 0, 0); assert_eq!(read(&mut d, 0, 1), [0xe5]);
        // Adafruit begin checks DEVID and enables MEASURE; the sketch then sets the range.
        write(&mut d, 0x31, 0x0b); write(&mut d, 0x2d, 8);
        clock.cycle.store(10_000, Relaxed); assert_eq!(read(&mut d, 0x30, 1)[0] & 0x80, 0x80);
        assert_eq!(read(&mut d, 0x32, 6), [0, 0, 0, 0, 0, 1]);
        assert_eq!(read(&mut d, 0x30, 1)[0] & 0x81, 0);
        let mut reset = Adxl345::new(clock, 1_000_000); assert_eq!(read(&mut reset, 0x31, 1), [0]);
    }
    #[test]
    fn adxl345_format_vectors_offsets_and_clamping() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Adxl345::new(clock.clone(), 1_000_000);
        d.set_acceleration([1.0, 0.0, 0.0]); write(&mut d, 0x2d, 8);
        for (format, expected) in [(0, 256), (3, 32), (0x0b, 256), (7, 2048), (0x0f, 2048)] {
            write(&mut d, 0x31, format); clock.cycle.fetch_add(10_000, Relaxed); assert_eq!(raw(&mut d), expected);
        }
        write(&mut d, 0x31, 0); write(&mut d, 0x1e, 1); clock.cycle.fetch_add(10_000, Relaxed); assert_eq!(raw(&mut d), 260);
        d.set_acceleration([1000.0, 0.0, 0.0]); clock.cycle.fetch_add(10_000, Relaxed); assert_eq!(raw(&mut d), 511);
        d.set_acceleration([-1000.0, 0.0, 0.0]); write(&mut d, 0x1e, 0); clock.cycle.fetch_add(10_000, Relaxed); assert_eq!(raw(&mut d), -512);
        d.set_acceleration([f64::NAN, 0.0, 0.0]); clock.cycle.fetch_add(10_000, Relaxed); assert_eq!(raw(&mut d), -512);
        for r in 0..=255 { write(&mut d, r, 255); let _ = read(&mut d, r, 2); }
    }
    #[test]
    fn adxl345_upper_rate_lsb_depends_on_format() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Adxl345::new(clock.clone(), 1_000_000);
        d.set_acceleration([3.0 / 128.0, 0.0, 0.0]); write(&mut d, 0x2c, 14); write(&mut d, 0x2d, 8);
        for (format, expected) in [(0, 6), (1, 3), (9, 6), (13, 192)] {
            write(&mut d, 0x31, format); clock.cycle.fetch_add(625, Relaxed); assert_eq!(raw(&mut d), expected);
        }
        for (format, input, expected) in [(0, 7.0 / 256.0, 6), (0x0b, 7.0 / 256.0, 6), (1, 10.0 / 256.0, 5)] {
            d.set_acceleration([input, 0.0, 0.0]); write(&mut d, 0x31, format); clock.cycle.fetch_add(625, Relaxed); assert_eq!(raw(&mut d), expected);
        }
    }
    #[test]
    fn adxl345_review_registers_timing_and_flags() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Adxl345::new(clock.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0x30, 1), [2]);
        write(&mut d, 0x28, 7); write(&mut d, 0x29, 30); assert_eq!(read(&mut d, 0x28, 2), [7, 30]);
        write(&mut d, 0x1e, 0xfc); write(&mut d, 0x2d, 8);
        clock.cycle.store(20_001, Relaxed); assert_eq!(read(&mut d, 0x30, 1)[0] & 0x81, 0x81);
        read(&mut d, 0x34, 1); assert_eq!(read(&mut d, 0x30, 1), [2]); assert_eq!(raw(&mut d), -16);
        clock.cycle.store(30_000, Relaxed); assert_eq!(read(&mut d, 0x30, 1)[0] & 0x80, 0x80);
        read(&mut d, 0x37, 1); assert_eq!(read(&mut d, 0x30, 1), [2]);
        write(&mut d, 0x2d, 0x0c); d.set_acceleration([1.0, 0.0, 0.0]);
        clock.cycle.store(154_999, Relaxed); assert_eq!(raw(&mut d), -16);
        clock.cycle.store(155_000, Relaxed); assert_eq!(read(&mut d, 0x30, 1)[0] & 0x80, 0); assert_eq!(raw(&mut d), 240);
    }
    #[test]
    fn adxl345_standby_and_motion() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Adxl345::new(clock.clone(), 1_000_000);
        clock.cycle.store(1_000_000, Relaxed); assert_eq!(read(&mut d, 0x32, 6), [0; 6]);
        clock.mode.store(1, Relaxed); clock.cycle.store(6_000_000, Relaxed); write(&mut d, 0x2d, 8);
        clock.cycle.store(6_010_000, Relaxed); let before = read(&mut d, 0x32, 6);
        clock.cycle.store(8_000_000, Relaxed); let after = read(&mut d, 0x32, 6); assert_ne!(before, after);
        write(&mut d, 0x2d, 0); clock.cycle.store(10_000_000, Relaxed); assert_eq!(read(&mut d, 0x32, 6), after);
    }
}
