//! AKM AK8963 magnetometer in the MPU-9250, I2C 0x0c (MS1356-E-02 §§6-8).
//! The bypass is controlled by the MPU's INT_PIN_CFG; the auxiliary master is not modelled.
//! Fuse ROM uses a plausible fixed 0xb0 on each axis, not a measured factory trim.
//! Continuous conversions follow guest time; single and self-test complete after 7.2 ms.
//! External-trigger mode waits for a trigger (the trigger pin is not modelled).
use super::imu_motion::{rotate_screen, ImuMotion};
use esp_periph::i2c::I2cDevice;
use std::sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}};

pub const AK8963_ADDRESS: u8 = 0x0c;
pub struct Ak8963 {
    motion: Arc<ImuMotion>, hz: u64, bypass: Arc<AtomicBool>,
    ptr: u8, first: bool, cntl: u8, astc: u8, i2cdis: u8,
    st1: u8, st2: u8, data: [i16; 3], next: Option<u64>,
    /// Magnetic field at rest in MPU axes, in microtesla.
    pub field: [f64; 3],
}
impl Ak8963 {
    pub fn new(motion: Arc<ImuMotion>, hz: u64, bypass: Arc<AtomicBool>) -> Self {
        Self { motion, hz: hz.max(1), bypass, ptr: 0, first: true, cntl: 0, astc: 0, i2cdis: 0, st1: 0, st2: 0, data: [0; 3], next: None, field: [20.0, 0.0, -40.0] }
    }
    fn ticks(&self, us: u64) -> u64 { (self.hz.saturating_mul(us) / 1_000_000).max(1) }
    fn reset(&mut self) {
        self.cntl = 0; self.astc = 0; self.i2cdis = 0; self.st1 = 0; self.st2 = 0; self.data = [0; 3]; self.next = None;
    }
    fn measure(&mut self, time: u64) {
        let field = if self.motion.mode.load(Relaxed) != 0 { rotate_screen(self.field, time as f64 / self.hz as f64) } else { self.field };
        // MPU-9250 product spec PS-MPU-9250A-01 rev 1.1 §9.1: AK x=y, y=x, z=-z.
        let field = [field[1], field[0], -field[2]];
        let bits16 = self.cntl & 0x10 != 0;
        let scale = if bits16 { 0.15 } else { 0.6 };
        let limit = if bits16 { 32760.0 } else { 8190.0 };
        let self_test = self.cntl & 0x0f == 8;
        self.data = if self_test { if bits16 { [40, -40, -1000] } else { [10, -10, -250] } } else {
            // Invert the fuse-ROM adjustment applied by common MPU9250 drivers.
            field.map(|v| (v / (scale * (1.0 + 48.0 / 256.0))).round().clamp(-limit, limit) as i16)
        };
        if self.st1 & 1 != 0 { self.st1 |= 2; }
        self.st1 |= 1;
        self.st2 = (if bits16 { 0x10 } else { 0 }) | if !self_test && field.iter().map(|v| v.abs()).sum::<f64>() > 4912.0 { 8 } else { 0 };
    }
    fn sync(&mut self) {
        let now = self.motion.cycle.load(Relaxed);
        let Some(at) = self.next else { return };
        if now < at { return; }
        let mode = self.cntl & 15;
        let period = match mode { 2 => Some(self.ticks(125_000)), 6 => Some(self.ticks(10_000)), _ => None };
        let count = period.map_or(1, |p| 1 + (now - at) / p);
        let last = period.map_or(at, |p| at.saturating_add((count - 1).saturating_mul(p)));
        if count > 1 { self.st1 |= 1; }
        self.measure(last);
        self.next = period.map(|p| last.saturating_add(p));
        if matches!(mode, 1 | 8) { self.cntl &= 0x10; }
    }
}
impl I2cDevice for Ak8963 {
    fn start(&mut self, read: bool) -> bool {
        if !self.bypass.load(Relaxed) { return false; }
        self.sync();
        if !read { self.first = true; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b; self.first = false; return true; }
        let r = self.ptr; self.ptr = r.wrapping_add(1);
        match r {
            0x0a => {
                self.cntl = b & 0x1f;
                self.next = if matches!(b & 15, 1 | 2 | 6 | 8) {
                    Some(self.motion.cycle.load(Relaxed).saturating_add(self.ticks(7_200)))
                } else { None };
            }
            0x0b if b & 1 != 0 => self.reset(),
            0x0c => self.astc = b & 0x40,
            0x0f => self.i2cdis = b,
            _ => {}
        }
        true
    }
    fn read(&mut self) -> u8 {
        let r = self.ptr; self.ptr = r.wrapping_add(1);
        match r {
            0x00 => 0x48, 0x01 => 0, 0x02 => self.st1,
            0x03..=0x08 => { self.st1 &= !3; let i = usize::from(r - 3); self.data[i / 2].to_le_bytes()[i % 2] }
            0x09 => { let v = self.st2; self.st1 &= !3; v }
            0x0a => self.cntl, 0x0b => 0, 0x0c => self.astc, 0x0f => self.i2cdis,
            0x10..=0x12 if self.cntl & 15 == 15 => 0xb0,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Ak8963, r: u8, b: u8) { assert!(d.start(false)); d.write(r); d.write(b); }
    fn rd(d: &mut Ak8963, r: u8, n: usize) -> Vec<u8> { assert!(d.start(false)); d.write(r); assert!(d.start(true)); (0..n).map(|_| d.read()).collect() }
    fn device() -> (Ak8963, Arc<ImuMotion>, Arc<AtomicBool>) { let m = Arc::new(ImuMotion::default()); let b = Arc::new(AtomicBool::new(true)); (Ak8963::new(m.clone(), 1_000_000, b.clone()), m, b) }
    #[test]
    fn ak8963_mpu_bypass_and_reset() {
        use super::super::mpu6500::{Mpu6500, MpuVariant};
        let m = Arc::new(ImuMotion::default()); let gate = Arc::new(AtomicBool::new(false));
        let mut ak = Ak8963::new(m.clone(), 1_000_000, gate.clone());
        let mut imu = Mpu6500::with_bypass(MpuVariant::Mpu9250, m, 1_000_000, gate);
        assert!(!ak.start(false));
        imu.start(false); imu.write(0x37); imu.write(0x20); assert!(!ak.start(false));
        imu.start(false); imu.write(0x37); imu.write(2);
        assert!(ak.start(false)); assert_eq!(rd(&mut ak, 0, 1), [0x48]);
        imu.start(false); imu.write(0x6a); imu.write(0x20); assert!(!ak.start(false));
        imu.start(false); imu.write(0x6a); imu.write(0); assert!(ak.start(false));
        imu.start(false); imu.write(0x6b); imu.write(0x80);
        assert!(!ak.start(false));
    }
    #[test]
    fn ak8963_id_fuse_reset_and_bypass() {
        let (mut d, _, b) = device();
        b.store(false, Relaxed); assert!(!d.start(false)); b.store(true, Relaxed);
        assert_eq!(rd(&mut d, 0, 2), [0x48, 0]);
        assert_eq!(rd(&mut d, 0x10, 3), [0; 3]);
        wr(&mut d, 0x0a, 15); assert_eq!(rd(&mut d, 0x10, 3), [0xb0; 3]);
        wr(&mut d, 0x0c, 0xff); wr(&mut d, 0x0b, 1); assert_eq!(rd(&mut d, 0x0a, 3), [0; 3]);
    }
    #[test]
    fn ak8963_arduino_single_and_continuous() {
        let (mut d, m, _) = device();
        d.field = [23.4375, -11.71875, 35.15625];
        wr(&mut d, 0x0a, 0x11); assert_eq!(rd(&mut d, 2, 1), [0]);
        m.cycle.store(7200, Relaxed); let v = rd(&mut d, 2, 8);
        assert_eq!(v[0], 1); assert_eq!(v[7], 0x10);
        let axes: Vec<i16> = v[1..7].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(axes, [-66, 132, -197]);
        assert_eq!(rd(&mut d, 2, 1), [0]); assert_eq!(rd(&mut d, 0x0a, 1), [0x10]);
        wr(&mut d, 0x0a, 0x16); m.cycle.store(14_400, Relaxed); assert_eq!(rd(&mut d, 2, 1), [1]);
        m.cycle.store(34_400, Relaxed); assert_eq!(rd(&mut d, 2, 1), [3]);
        let _ = rd(&mut d, 9, 1); assert_eq!(rd(&mut d, 2, 1), [0]);
    }
    #[test]
    fn ak8963_overflow_motion_and_register_bounds() {
        let (mut d, m, _) = device(); d.field = [5000.0, 0.0, 0.0];
        wr(&mut d, 0x0a, 1); m.cycle.store(7200, Relaxed); assert_eq!(rd(&mut d, 9, 1), [8]);
        d.field = [20.0, 0.0, -40.0]; m.mode.store(1, Relaxed); m.cycle.store(5_000_000, Relaxed);
        wr(&mut d, 0x0a, 0x11); m.cycle.store(5_007_200, Relaxed); let a = rd(&mut d, 3, 6);
        let f = rotate_screen(d.field, 5.0072);
        let expected = [f[1], f[0], -f[2]].map(|v| (v / (0.15 * 1.1875)).round() as i16);
        let actual: Vec<i16> = a.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(actual, expected); assert_ne!(actual, [0, 112, 225]);
        for r in 0..=255 { wr(&mut d, r, 255); let _ = rd(&mut d, r, 2); }
    }
    #[test]
    fn ak8963_timing_scales_limits_and_data_read_clear() {
        let (mut d, m, _) = device();
        d.field = [23.4375, -11.71875, 35.15625];
        m.cycle.store(100_000, Relaxed); wr(&mut d, 0x0a, 1);
        m.cycle.store(107_199, Relaxed); assert_eq!(rd(&mut d, 2, 1), [0]);
        m.cycle.store(107_200, Relaxed); assert_eq!(rd(&mut d, 2, 1), [1]);
        let bytes = rd(&mut d, 3, 6);
        let axes: Vec<i16> = bytes.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(axes, [-16, 33, -49]); assert_eq!(rd(&mut d, 2, 1), [0]);
        for (mode, limit) in [(1, 8190), (0x11, 32760)] {
            d.field = [100_000.0, -100_000.0, 0.0]; wr(&mut d, 0x0a, mode);
            let now = m.cycle.load(Relaxed) + 7200; m.cycle.store(now, Relaxed);
            let b = rd(&mut d, 3, 4);
            assert_eq!(i16::from_le_bytes([b[0], b[1]]), -limit);
            assert_eq!(i16::from_le_bytes([b[2], b[3]]), limit);
        }
        wr(&mut d, 0x0a, 2); let now = m.cycle.load(Relaxed) + 7200;
        m.cycle.store(now, Relaxed); assert_eq!(rd(&mut d, 2, 1), [1]);
        m.cycle.store(now + 124_999, Relaxed); assert_eq!(rd(&mut d, 2, 1), [1]);
        m.cycle.store(now + 125_000, Relaxed); assert_eq!(rd(&mut d, 2, 1), [3]);
        let _ = rd(&mut d, 3, 1); assert_eq!(rd(&mut d, 2, 1), [0]);
        // MS1356-E-02 §6.4.5 "Self-test Judgement" (p. 19): each axis after the §8.3.11 adjustment
        // (fuse 0xb0 gives x1.1875) lies within ±50/±50/[-800, -200] at 14 bits, ±200/±200/[-3200, -800] at 16.
        for (mode, xy, lo, hi) in [(8, 50.0, -800.0, -200.0), (0x18, 200.0, -3200.0, -800.0)] {
            wr(&mut d, 0x0a, mode); m.cycle.store(m.cycle.load(Relaxed) + 7200, Relaxed);
            let h: Vec<f64> = rd(&mut d, 3, 6).chunks(2).map(|b| f64::from(i16::from_le_bytes([b[0], b[1]])) * 1.1875).collect();
            assert!((-xy..=xy).contains(&h[0]) && (-xy..=xy).contains(&h[1]) && (lo..=hi).contains(&h[2]), "mode {mode:#x}: {h:?}");
        }
    }

}
