//! Bosch BMI160 six-axis IMU on I2C (0x68/0x69). Register layout, reset values,
//! commands and scaling: Bosch BST-BMI160-DS000-09 rev 1.0 §§2.11.4, 2.11.6,
//! 2.11.8, 2.11.12, 2.11.14, 2.11.24–2.11.28 and 2.11.37–2.11.38.
//! Power transitions and data-ready are immediate (no ODR/start-up delay or FIFO model).
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use esp_periph::i2c::I2cDevice;
use super::imu_motion::{motion_script_screen, ImuMotion};

pub struct Bmi160 {
    regs: [u8; 256],
    ptr: u8,
    first: bool,
    motion: Arc<ImuMotion>,
    clock_hz: u64,
}

impl Bmi160 {
    pub fn new(motion: Arc<ImuMotion>, clock_hz: u64) -> Self {
        let mut d = Self { regs: [0; 256], ptr: 0, first: true, motion, clock_hz: clock_hz.max(1) };
        d.reset();
        d
    }
    fn reset(&mut self) {
        self.regs = [0; 256];
        self.regs[0x00] = 0xd1;
        self.regs[0x1b] = 0x10; // nvm_rdy
        self.regs[0x20] = 0x00; self.regs[0x21] = 0x80; // invalid temperature
        for (r, v) in [(0x40, 0x28), (0x41, 0x03), (0x42, 0x28), (0x44, 0x0b),
            (0x45, 0x88), (0x46, 0x80), (0x47, 0x10), (0x4b, 0x20), (0x4c, 0x80),
            (0x4d, 0x42), (0x4e, 0x4c), (0x5a, 0x07), (0x5b, 0x30), (0x5c, 0x81),
            (0x5d, 0x0b), (0x5e, 0xc0), (0x60, 0x14), (0x61, 0x14), (0x62, 0x24),
            (0x63, 0x04), (0x64, 0x0a), (0x65, 0x18), (0x66, 0x48), (0x67, 0x08),
            (0x68, 0x11), (0x7a, 0x15), (0x7b, 0x03)] { self.regs[r] = v; }
    }
    fn latch(&mut self) {
        let seconds = self.motion.cycle.load(Relaxed) as f64 / self.clock_hz as f64;
        let (accel, gyro) = if self.motion.mode.load(Relaxed) != 0 { motion_script_screen(seconds) } else { ([0.0, 0.0, 1.0], [0.0; 3]) };
        let pmu = self.regs[0x03];
        let acc_on = (pmu >> 4) & 3 != 0;
        let gyr_on = (pmu >> 2) & 3 == 1;
        let acc_lsb = match self.regs[0x41] & 15 { 5 => 8192.0, 8 => 4096.0, 12 => 2048.0, _ => 16384.0 };
        let gyr_lsb = 16.4 * f64::from(1u32 << (self.regs[0x43] & 7).min(4));
        let q = |v: f64| { let rounded = if v < 0.0 { v - 0.5 } else { v + 0.5 }; (rounded.clamp(-32768.0, 32767.0) as i16).to_le_bytes() };
        for axis in 0..3 {
            let g = if gyr_on { q(gyro[axis] * gyr_lsb) } else { [0; 2] };
            let a = if acc_on { q(accel[axis] * acc_lsb) } else { [0; 2] };
            self.regs[0x0c + 2 * axis..0x0e + 2 * axis].copy_from_slice(&g);
            self.regs[0x12 + 2 * axis..0x14 + 2 * axis].copy_from_slice(&a);
        }
        self.regs[0x1b] = (self.regs[0x1b] & 0x08) | 0x10 | if acc_on { 0x80 } else { 0 } | if gyr_on { 0x40 } else { 0 };
        let ticks = ((self.motion.cycle.load(Relaxed) as u128 * 25_600 / u128::from(self.clock_hz)) & 0xff_ffff) as u32;
        self.regs[0x18..0x1b].copy_from_slice(&ticks.to_le_bytes()[..3]);
        let temp: i16 = if acc_on || gyr_on { 2 * 512 } else { i16::MIN };
        self.regs[0x20..0x22].copy_from_slice(&temp.to_le_bytes());
    }
    fn store(&mut self, b: u8) {
        match self.ptr {
            0x7e => match b {
                0x03 => self.regs[0x1b] |= 0x08, // immediate FOC completion; offsets remain zero
                0x10..=0x12 => self.regs[0x03] = (self.regs[0x03] & !0x30) | ((b & 3) << 4),
                0x14 | 0x15 => self.regs[0x03] = (self.regs[0x03] & !0x0c) | ((b & 1) << 2),
                0x17 => self.regs[0x03] = (self.regs[0x03] & !0x0c) | 0x0c,
                0xb6 => self.reset(),
                _ => {}
            },
            r @ 0x40..=0x7b => self.regs[usize::from(r)] = b,
            _ => {}
        }
        self.ptr = self.ptr.wrapping_add(1);
    }
}
impl I2cDevice for Bmi160 {
    fn start(&mut self, read: bool) -> bool { if read { self.latch(); } else { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool { if self.first { self.ptr = b; self.first = false; } else { self.store(b); } true }
    fn read(&mut self) -> u8 { let v = self.regs[usize::from(self.ptr)]; self.ptr = self.ptr.wrapping_add(1); v }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Bmi160, reg: u8, data: &[u8]) { d.start(false); d.write(reg); for &b in data { d.write(b); } d.stop(); }
    fn rd(d: &mut Bmi160, reg: u8, n: usize) -> Vec<u8> { d.start(false); d.write(reg); d.start(true); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }
    #[test]
    fn bmi160_register_reset_map_and_foc() {
        let mut d = Bmi160::new(Arc::default(), 1_000_000);
        // BST-BMI160-DS000-09 rev 1.0 §2.11 register map, including STEP_CONF.
        let expected = [
            0x28,0x03,0x28,0x00,0x0b,0x88,0x80,0x10,0x00,0x00,0x00,0x20,0x80,0x42,0x4c,0x00,
            0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x07,0x30,0x81,0x0b,0xc0,0x00,
            0x14,0x14,0x24,0x04,0x0a,0x18,0x48,0x08,0x11,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
            0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x15,0x03,
        ];
        assert_eq!(rd(&mut d, 0x40, 60), expected);
        wr(&mut d, 0x7b, &[0x0b]); assert_eq!(rd(&mut d, 0x7b, 1), [0x0b]);
        wr(&mut d, 0x7e, &[0x03]); assert_eq!(rd(&mut d, 0x1b, 1)[0] & 8, 8);
        wr(&mut d, 0x7e, &[0xb6]); assert_eq!(rd(&mut d, 0x40, 60), expected);
        assert_eq!(rd(&mut d, 0x1b, 1)[0] & 8, 0);
    }
    #[test]
    fn bmi160_ranges_power_and_read_only() {
        let motion = Arc::new(ImuMotion::default());
        let mut d = Bmi160::new(motion.clone(), 1_000_000);
        assert_eq!(rd(&mut d, 0x20, 2), [0, 0x80]);
        wr(&mut d, 0x7e, &[0x11]); wr(&mut d, 0x7e, &[0x15]);
        assert_eq!(rd(&mut d, 0x20, 2), [0, 4]);
        for (r, z) in [(3, 16384i16), (5, 8192), (8, 4096), (12, 2048)] {
            wr(&mut d, 0x41, &[r]); assert_eq!(rd(&mut d, 0x16, 2), z.to_le_bytes());
        }
        motion.mode.store(1, Relaxed); motion.cycle.store(6_500_000, Relaxed);
        for (r, x, z) in [(0, -100i16, -559i16), (1, -201, -1119), (2, -401, -2238), (3, -803, -4475), (4, -1605, -8950)] {
            wr(&mut d, 0x43, &[r]); let v = rd(&mut d, 0x0c, 6);
            assert_eq!(i16::from_le_bytes([v[0], v[1]]), x);
            assert_eq!(i16::from_le_bytes([v[2], v[3]]), 0);
            assert_eq!(i16::from_le_bytes([v[4], v[5]]), z);
        }
        let gyro = rd(&mut d, 0x0c, 6); wr(&mut d, 0x0c, &[0xff]);
        assert_eq!(d.regs[0x0c], gyro[0]); assert_eq!(rd(&mut d, 0x0c, 6), gyro);
        wr(&mut d, 0x7e, &[0x10]); assert_eq!(rd(&mut d, 0x12, 6), [0; 6]); assert_ne!(rd(&mut d, 0x0c, 6), [0; 6]);
        wr(&mut d, 0x7e, &[0x12]); wr(&mut d, 0x7e, &[0x17]); assert_eq!(rd(&mut d, 0x03, 1), [0x2c]);
        assert_eq!(rd(&mut d, 0x0c, 6), [0; 6]); assert_ne!(rd(&mut d, 0x12, 6), [0; 6]);
        wr(&mut d, 0x7e, &[0x10]); wr(&mut d, 0x7e, &[0x14]); assert_eq!(rd(&mut d, 0x20, 2), [0, 0x80]);
    }
    #[test]
    fn bmi160_reset_and_arduino_sequence() {
        let mut d = Bmi160::new(Arc::default(), 1_000_000);
        assert_eq!(rd(&mut d, 0, 1), [0xd1]);
        assert_eq!(rd(&mut d, 0x40, 4), [0x28, 0x03, 0x28, 0]);
        assert_eq!(rd(&mut d, 0x03, 1), [0]);
        wr(&mut d, 0x7e, &[0x11]); wr(&mut d, 0x7e, &[0x15]);
        assert_eq!(rd(&mut d, 0x03, 1), [0x14]);
        assert_eq!(rd(&mut d, 0x1b, 1), [0xd0]);
        assert_eq!(rd(&mut d, 0x0c, 12), [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40]);
        wr(&mut d, 0x41, &[8]); assert_eq!(rd(&mut d, 0x16, 2), [0, 0x10]);
        wr(&mut d, 0x7e, &[0xb6]);
        assert_eq!(rd(&mut d, 0x03, 1), [0]); assert_eq!(rd(&mut d, 0x41, 1), [3]);
        assert_eq!(rd(&mut d, 0, 1), [0xd1]);
    }
    #[test]
    fn bmi160_motion_time_ranges_and_guest_values() {
        let motion = Arc::new(ImuMotion::default());
        let mut d = Bmi160::new(motion.clone(), 1_000_000);
        wr(&mut d, 0x7e, &[0x11]); wr(&mut d, 0x7e, &[0x15]);
        motion.mode.store(1, Relaxed); motion.cycle.store(6_500_000, Relaxed);
        let v = rd(&mut d, 0x0c, 12); assert_ne!(v, [0; 12]);
        assert_eq!(rd(&mut d, 0x18, 3), [0x00, 0x8a, 0x02]);
        for r in 0..=255 { wr(&mut d, 0x43, &[r]); let _ = rd(&mut d, 0x0c, 12); }
        wr(&mut d, 0x41, &[0xff]); let _ = rd(&mut d, 0xff, 512);
    }
}
