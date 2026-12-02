//! Bosch BMI160 six-axis IMU on I2C (0x68/0x69). Register layout, reset values,
//! commands and scaling: Bosch BMI160 datasheet BST-BMI160-DS000 revision 1.0, sections 2 and 2.11.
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
            (0x4d, 0x42), (0x4e, 0x4c), (0x5e, 0x80), (0x61, 0x0a), (0x62, 0x14),
            (0x63, 0x24), (0x64, 0xc0)] { self.regs[r] = v; }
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
        self.regs[0x1b] = 0x10 | if acc_on { 0x80 } else { 0 } | if gyr_on { 0x40 } else { 0 };
        let ticks = ((self.motion.cycle.load(Relaxed) as u128 * 25_600 / u128::from(self.clock_hz)) & 0xff_ffff) as u32;
        self.regs[0x18..0x1b].copy_from_slice(&ticks.to_le_bytes()[..3]);
        let temp: i16 = if acc_on || gyr_on { 2 * 512 } else { i16::MIN };
        self.regs[0x20..0x22].copy_from_slice(&temp.to_le_bytes());
    }
    fn store(&mut self, b: u8) {
        match self.ptr {
            0x7e => match b {
                0x10..=0x12 => self.regs[0x03] = (self.regs[0x03] & !0x30) | ((b & 3) << 4),
                0x14 | 0x15 => self.regs[0x03] = (self.regs[0x03] & !0x0c) | ((b & 1) << 2),
                0x17 => self.regs[0x03] = (self.regs[0x03] & !0x0c) | 0x0c,
                0xb6 => self.reset(),
                _ => {}
            },
            r @ 0x40..=0x7a => self.regs[usize::from(r)] = b,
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
