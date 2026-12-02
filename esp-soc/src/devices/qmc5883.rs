//! QST QMC5883L and QMC5883P I2C magnetometers (datasheets Rev. B and Rev. E).
use super::imu_motion::{rotate_screen, ImuMotion};
use esp_periph::i2c::I2cDevice;
use std::sync::{Arc, atomic::Ordering::Relaxed};

const ODR_US: [u64; 4] = [100_000, 20_000, 10_000, 5_000];

/// The two devices have different addresses and register maps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant { L, P }

/// Guest-clocked magnetometer; field is in microtesla in the board's resting frame.
pub struct Qmc5883 {
    variant: Variant, regs: [u8; 256], ptr: u8, first: bool, locked: bool,
    motion: Arc<ImuMotion>, hz: u64, next: Option<u64>, field: [f64; 3], temperature: f64,
}
impl Qmc5883 {
    pub fn new(variant: Variant, motion: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { variant, regs: [0; 256], ptr: 0, first: true, locked: false, motion, hz: hz.max(1), next: None, field: [20.0, 0.0, -40.0], temperature: 25.0 };
        d.reset(); d
    }
    fn now(&self) -> u64 { self.motion.cycle.load(Relaxed) }
    fn reset(&mut self) {
        self.regs = [0; 256]; self.locked = false; self.next = None;
        if self.variant == Variant::L { self.regs[0x0c] = 1; self.regs[0x0d] = 0xff; } else { self.regs[0] = 0x80; }
    }
    /// Stage a physical field, clamping finite values to the sensor's operating range.
    pub fn set_field(&mut self, field: [f64; 3]) {
        if field.iter().any(|v| !v.is_finite()) { return; }
        self.sync(); let limit = if self.variant == Variant::L { 800.0 } else { 3000.0 };
        self.field = field.map(|v| v.clamp(-limit, limit));
    }
    /// Stage the L's uncalibrated temperature (model offset is zero).
    pub fn set_temperature(&mut self, c: f64) { if c.is_finite() { self.sync(); self.temperature = c.clamp(-40.0, 85.0); } }
    fn period(&self) -> u64 {
        let c = self.regs[if self.variant == Variant::L { 9 } else { 10 }];
        let us = if self.variant == Variant::P && c & 3 != 1 { 667 } else { ODR_US[((c >> 2) & 3) as usize] };
        ((u128::from(us) * u128::from(self.hz)).div_ceil(1_000_000)).min(u128::from(u64::MAX)) as u64
    }
    fn schedule(&mut self) { self.next = Some(self.now().saturating_add(self.period().max(1))); }
    fn sync(&mut self) {
        let Some(at) = self.next else { return }; let now = self.now(); if now < at { return; }
        let single = self.variant == Variant::P && self.regs[10] & 3 == 2;
        let p = self.period().max(1); let count = if single { 1 } else { 1 + (now - at) / p };
        if self.variant == Variant::L && self.locked {
            // Rev. B 6.2.1.1/4: a partial read protects the old sample; missed conversions set DOR.
            self.regs[6] |= 4;
        } else {
            let field = if self.motion.mode.load(Relaxed) != 0 { rotate_screen(self.field, now as f64 / self.hz as f64) } else { self.field };
            let scale = if self.variant == Variant::L { if self.regs[9] & 0x10 == 0 { 12000.0 } else { 3000.0 } } else { [1000.0, 2500.0, 3750.0, 15000.0][((self.regs[11] >> 2) & 3) as usize] };
            let mut overflow = false; let start = usize::from(self.variant == Variant::P);
            for (axis, ut) in field.into_iter().enumerate() {
                let raw = (ut * scale / 100.0).round();
                overflow |= if self.variant == Variant::L { !(-32768.0..=32767.0).contains(&raw) } else { !(-30000.0..=30000.0).contains(&raw) };
                let bytes = (raw.clamp(-32768.0, 32767.0) as i16).to_le_bytes();
                self.regs[start + axis * 2..start + axis * 2 + 2].copy_from_slice(&bytes);
            }
            if self.variant == Variant::L {
                let temp = (self.temperature * 100.0).round() as i16; self.regs[7..9].copy_from_slice(&temp.to_le_bytes());
                let missed = self.regs[6] & 1 != 0 || count > 1;
                self.regs[6] = 1 | if overflow { 2 } else { 0 } | if missed { 4 } else { 0 };
            } else { self.regs[9] |= 1 | if overflow { 2 } else { 0 }; self.regs[11] &= !0x40; }
        }
        self.next = if single { self.regs[10] &= !3; None } else { Some(at.saturating_add(count.saturating_mul(p))) };
    }
    fn write_register(&mut self, r: u8, b: u8) {
        match (self.variant, r) {
            (Variant::L, 0x09) if b & 0x22 == 0 => {
                let old = self.regs[9]; self.regs[9] = b;
                if b & 3 == 0 { self.next = None; } else if old & 3 == 0 || (old ^ b) & 0x0c != 0 { self.schedule(); }
            }
            (Variant::L, 0x0a) if b & 0x3e == 0 => { if b & 0x80 != 0 { self.reset(); } else { self.regs[10] = b; } }
            (Variant::L, 0x0b) => self.regs[11] = b,
            (Variant::P, 0x0a) => {
                let old = self.regs[10]; self.regs[10] = b;
                if b & 3 == 0 { self.next = None; } else if old & 3 != b & 3 || (b & 3 == 1 && (old ^ b) & 0x0c != 0) { self.schedule(); }
            }
            (Variant::P, 0x0b) if b & 0x30 == 0 => { if b & 0x80 != 0 { self.reset(); } else { self.regs[11] = b; } }
            (Variant::P, 0x29) => self.regs[0x29] = b,
            _ => {}
        }
    }
}
impl I2cDevice for Qmc5883 {
    fn start(&mut self, read: bool) -> bool { self.sync(); if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        self.sync(); if self.first { self.ptr = b; self.first = false; } else { self.write_register(self.ptr, b); self.ptr = self.ptr.wrapping_add(1); } true
    }
    fn read(&mut self) -> u8 {
        self.sync(); let r = self.ptr; let value = self.regs[usize::from(r)];
        if self.variant == Variant::L && r <= 5 { self.regs[6] &= !5; self.locked = r != 5; }
        if self.variant == Variant::L && r == 6 { self.regs[6] &= !4; } // Rev. B §6.2.1.3–4: status read clears DOR.
        if self.variant == Variant::P && r == 9 { self.regs[9] = 0; }
        self.ptr = if self.variant == Variant::L && r == 6 && self.regs[10] & 0x40 != 0 { 0 } else { r.wrapping_add(1) }; value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Qmc5883, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); d.stop(); }
    fn rd(d: &mut Qmc5883, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }
    #[test]
    fn qmc5883l_compass_sequence_and_protection() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Qmc5883::new(Variant::L, clock.clone(), 1_000_000);
        assert_eq!(rd(&mut d, 0x0d, 1), [0xff]); d.set_field([50.0, -25.0, 300.0]);
        wr(&mut d, 0x0b, 1); wr(&mut d, 9, 0x1d);
        clock.cycle.store(5000, Relaxed); assert_eq!(rd(&mut d, 6, 1), [1]);
        assert_eq!(rd(&mut d, 0, 2), [0xdc, 5]); d.set_field([100.0, 0.0, 0.0]);
        clock.cycle.store(10000, Relaxed); assert_eq!(rd(&mut d, 6, 1), [4]);
        assert_eq!(rd(&mut d, 2, 4), [0x12, 0xfd, 0x28, 0x23]);
        clock.cycle.store(15000, Relaxed); assert_eq!(rd(&mut d, 0, 2), [0xb8, 0x0b]);
        wr(&mut d, 0x0a, 0x80); assert_eq!(rd(&mut d, 9, 5), [0, 0, 0, 1, 0xff]);
    }
    #[test]
    fn qmc5883p_datasheet_example_and_clamping() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Qmc5883::new(Variant::P, clock.clone(), 1_000_000);
        assert_eq!(rd(&mut d, 0, 1), [0x80]); d.set_field([100.0, -40.0, 9999.0]);
        wr(&mut d, 0x29, 6); wr(&mut d, 0x0b, 8); wr(&mut d, 0x0a, 0xcd);
        clock.cycle.store(4999, Relaxed); assert_eq!(rd(&mut d, 9, 1), [0]);
        clock.cycle.store(5000, Relaxed); assert_eq!(rd(&mut d, 9, 1), [3]); assert_eq!(rd(&mut d, 9, 1), [0]);
        assert_eq!(rd(&mut d, 1, 6), [0xa6, 0x0e, 0x24, 0xfa, 0xff, 0x7f]);
        wr(&mut d, 0x0b, 0x80); assert_eq!(rd(&mut d, 0, 1), [0x80]); assert_eq!(rd(&mut d, 10, 2), [0, 0]);
    }
}
