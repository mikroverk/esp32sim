//! ST LSM303DLHC accelerometer and magnetometer I2C dies (datasheet DocID 018771 Rev 2, sections 5–8).
//!
//! The two dies have independent pointers and are attached separately. Conversions are latched on
//! read rather than timed at the programmed ODR. Temperature is a constant 25 C (zero offset).
use super::imu_motion::{motion_script_screen, rotate_screen, ImuMotion};
use esp_periph::i2c::I2cDevice;
use std::sync::{Arc, atomic::Ordering::Relaxed};

pub const ACCEL_ADDRESS: u8 = 0x19;
pub const MAG_ADDRESS: u8 = 0x1e;
const GAIN: [(f64, f64); 8] = [(1100., 980.), (1100., 980.), (855., 760.), (670., 600.), (450., 400.), (400., 355.), (330., 295.), (230., 205.)];

/// One die; the board can retain the same motion handle for both.
pub struct Lsm303dlhc {
    mag: bool, regs: [u8; 128], ptr: u8, increment: bool, first: bool,
    motion: Arc<ImuMotion>, hz: u64,
    /// Static accelerometer input in g and magnetometer input in microtesla.
    pub accel: [f64; 3], pub field: [f64; 3],
}
impl Lsm303dlhc {
    pub fn accel(motion: Arc<ImuMotion>, hz: u64) -> Self { Self::new(false, motion, hz) }
    pub fn mag(motion: Arc<ImuMotion>, hz: u64) -> Self { Self::new(true, motion, hz) }
    fn new(mag: bool, motion: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { mag, regs: [0; 128], ptr: 0, increment: false, first: true, motion, hz: hz.max(1), accel: [0., 0., 1.], field: [20., 0., -40.] };
        if mag { d.regs[0] = 0x10; d.regs[1] = 0x20; d.regs[2] = 3; } else { d.regs[0x20] = 7; }
        d
    }
    fn latch(&mut self) {
        let t = self.motion.cycle.load(Relaxed) as f64 / self.hz as f64;
        let moving = self.motion.mode.load(Relaxed) != 0;
        if self.mag {
            let mode = self.regs[2] & 3;
            if mode >= 2 { return; }
            let field = if moving { rotate_screen(self.field, t) } else { self.field };
            let (xy, z) = GAIN[usize::from(self.regs[1] >> 5)];
            for (slot, axis) in [0, 2, 1].into_iter().enumerate() {
                let c = (field[axis] * if axis == 2 { z } else { xy } / 100.).round();
                let raw = if !c.is_finite() || !(-2048.0..=2047.0).contains(&c) { -4096i16 } else { c as i16 };
                self.regs[3 + slot * 2..5 + slot * 2].copy_from_slice(&raw.to_be_bytes());
            }
            self.regs[9] |= 1;
            if mode == 1 { self.regs[2] = 3; }
        } else {
            if self.regs[0x20] >> 4 == 0 { return; }
            let accel = if moving { motion_script_screen(t).0 } else { self.accel };
            let ctrl = self.regs[0x23];
            let mg = [1., 2., 4., 12.][usize::from((ctrl >> 4) & 3)];
            let drop = if self.regs[0x20] & 8 != 0 { 8 } else if ctrl & 8 != 0 { 4 } else { 6 };
            for (axis, a) in accel.into_iter().enumerate() {
                if self.regs[0x20] & (1 << axis) == 0 { continue; }
                let counts = if a.is_nan() { 0. } else { (a * 1000. / mg).round().clamp(-2048., 2047.) } as i16;
                let raw = ((counts as u16) << 4) & (0xffffu16 << drop);
                let bytes = if ctrl & 0x40 != 0 { raw.to_be_bytes() } else { raw.to_le_bytes() };
                self.regs[0x28 + 2 * axis..0x2a + 2 * axis].copy_from_slice(&bytes);
            }
            if self.regs[0x27] & 8 != 0 { self.regs[0x27] |= 0x80; }
            self.regs[0x27] |= 8 | (self.regs[0x20] & 7);
        }
    }
    fn advance(&mut self) {
        if self.mag { self.ptr = if self.ptr == 8 { 3 } else { self.ptr.wrapping_add(1) & 0x7f }; }
        else if self.increment { self.ptr = self.ptr.wrapping_add(1) & 0x7f; }
    }
}
impl I2cDevice for Lsm303dlhc {
    fn start(&mut self, read: bool) -> bool { if read { self.latch(); } else { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b & 0x7f; self.increment = b & 0x80 != 0; self.first = false; return true; }
        let r = usize::from(self.ptr);
        if self.mag { match r { 0 => self.regs[0] = b & 0x9c, 1 => self.regs[1] = b & 0xe0, 2 => self.regs[2] = b & 3, _ => {} } }
        else { match r { 0x20..=0x26 | 0x2e | 0x30 | 0x32..=0x34 | 0x36..=0x38 | 0x3a..=0x3d => self.regs[r] = if r == 0x24 { b & 0x7f } else { b }, _ => {} } }
        self.advance(); true
    }
    fn read(&mut self) -> u8 {
        let r = self.ptr;
        // WHO_AM_I at 0x0f is undocumented in ST DocID018771 Rev 2, but
        // Adafruit's accelerometer and Pololu's magnetometer drivers rely on it.
        let v = if r == 0x0f { if self.mag { 0x3c } else { 0x33 } }
            else if self.mag { match r { 0x0a => b'H', 0x0b => b'4', 0x0c => b'3', _ => self.regs[usize::from(r)] } } else { self.regs[usize::from(r)] };
        if self.mag && r == 8 { self.regs[9] &= !1; }
        if !self.mag && r == 0x2d { self.regs[0x27] = 0; }
        self.advance(); v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Lsm303dlhc, reg: u8, data: &[u8]) { d.start(false); d.write(reg); for &b in data { d.write(b); } d.stop(); }
    fn rd(d: &mut Lsm303dlhc, reg: u8, n: usize) -> Vec<u8> { d.start(false); d.write(reg); d.start(true); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }
    #[test]
    fn lsm303dlhc_accel_arduino_sequence_and_ranges() {
        let mut d = Lsm303dlhc::accel(Arc::default(), 1_000_000);
        assert_eq!(rd(&mut d, 0x20, 1), [7]);
        assert_eq!(rd(&mut d, 0x0f, 1), [0x33]);
        wr(&mut d, 0x20, &[0x57]); wr(&mut d, 0x23, &[0x08]);
        d.accel = [0.5, -0.5, 1.];
        let data = rd(&mut d, 0xa8, 6);
        assert_eq!(data.chunks(2).map(|v| i16::from_le_bytes([v[0], v[1]]) >> 4).collect::<Vec<_>>(), [500, -500, 1000]);
        assert_eq!(rd(&mut d, 0x28, 2)[0], rd(&mut d, 0x28, 2)[1]);
        wr(&mut d, 0x23, &[0x18]);
        let v = rd(&mut d, 0xa8, 2); assert_eq!(i16::from_le_bytes([v[0], v[1]]) >> 4, 250);
        d.accel[0] = f64::INFINITY; let v = rd(&mut d, 0xa8, 2); assert_eq!(i16::from_le_bytes([v[0], v[1]]) >> 4, 2047);
    }
    #[test]
    fn lsm303dlhc_accel_modes_status_and_axes() {
        let mut d = Lsm303dlhc::accel(Arc::default(), 1_000_000);
        d.accel = [0.123, 0.456, 0.789];
        assert_eq!(rd(&mut d, 0xa8, 6), [0; 6]); // powered down
        wr(&mut d, 0x20, &[0x51]); // normal, X only
        assert_eq!(rd(&mut d, 0xa8, 6), [0x80, 0x07, 0, 0, 0, 0]);
        assert_eq!(rd(&mut d, 0x27, 1), [9]);
        assert_eq!(rd(&mut d, 0x27, 1), [0x89]);
        wr(&mut d, 0x20, &[0x59]); // low power
        assert_eq!(rd(&mut d, 0xa8, 2), [0, 7]);
        wr(&mut d, 0x20, &[0x51]); wr(&mut d, 0x23, &[0x78]); // BLE, ±16 g, HR
        d.accel[0] = 1.2;
        assert_eq!(rd(&mut d, 0xa8, 2), [6, 0x40]);
        wr(&mut d, 0x20, &[7]);
        assert_eq!(rd(&mut d, 0x27, 1), [0x89]);
        let _ = rd(&mut d, 0xad, 1);
        assert_eq!(rd(&mut d, 0x27, 1), [0]);
    }
    #[test]
    fn lsm303dlhc_mag_masks_gains_wrap_and_status() {
        let mut d = Lsm303dlhc::mag(Arc::default(), 1_000_000);
        wr(&mut d, 0, &[0xff]); assert_eq!(rd(&mut d, 0, 1), [0x9c]);
        d.field = [10., 20., 100.]; wr(&mut d, 2, &[0]);
        for (gain, z) in [(0x40, 760i16), (0xe0, 205)] {
            wr(&mut d, 1, &[gain]);
            let v = rd(&mut d, 3, 8);
            assert_eq!(i16::from_be_bytes([v[2], v[3]]), z);
            assert_eq!(&v[0..2], &v[6..8]);
        }
        assert_eq!(rd(&mut d, 9, 1), [1]);
        wr(&mut d, 2, &[3]); let _ = rd(&mut d, 8, 1);
        assert_eq!(rd(&mut d, 9, 1), [0]);
    }
    #[test]
    fn lsm303dlhc_mag_identity_gain_and_order() {
        let mut d = Lsm303dlhc::mag(Arc::default(), 1_000_000);
        assert_eq!(rd(&mut d, 0, 3), [0x10, 0x20, 3]);
        assert_eq!(rd(&mut d, 0x0a, 3), b"H43");
        assert_eq!(rd(&mut d, 0x0f, 1), [0x3c]);
        d.field = [20., -10., 40.]; wr(&mut d, 2, &[0]);
        let v = rd(&mut d, 3, 6);
        assert_eq!(v.chunks(2).map(|x| i16::from_be_bytes([x[0], x[1]])).collect::<Vec<_>>(), [220, 392, -110]);
        d.field[0] = 300.; let v = rd(&mut d, 3, 2); assert_eq!(i16::from_be_bytes([v[0], v[1]]), -4096);
        wr(&mut d, 1, &[0xe0]); let v = rd(&mut d, 3, 2); assert_eq!(i16::from_be_bytes([v[0], v[1]]), 690);
        wr(&mut d, 2, &[1]); let _ = rd(&mut d, 3, 6); assert_eq!(rd(&mut d, 2, 1), [3]);
    }
}
