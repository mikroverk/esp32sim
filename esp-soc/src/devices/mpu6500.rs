//! InvenSense MPU-6500, MPU-6886 and MPU-9250 I2C accelerometer/gyro (AD0: 0x68/0x69).
//! MPU-6500 Register Map RM-MPU-6500A-00 rev 2.1 §3 and §4: configurable full scales,
//! big-endian accel/temperature/gyro, sleep and software reset. PWR_MGMT_1 resets to 0x01
//! (awake) on the MPU-6500 and MPU-9250; the MPU-6886 starts asleep (0x41) with CONFIG
//! 0x80 (DS-000193 rev 1.1 §7). Its factory self-test registers are not modelled.
//! MPU-9250 Register Map RM-MPU-9250A-00 rev 1.6 uses the same registers. The 9250's
//! auxiliary master, FIFO, interrupts and sample timing are not modelled. On custom boards the
//! AK8963 is attached separately and gated by INT_PIN_CFG.BYPASS_EN.
use esp_periph::i2c::I2cDevice;
use std::sync::{atomic::Ordering, Arc};
use super::imu_motion::{motion_script_screen, ImuMotion};

pub const MPU6500_ADDRESS: u8 = 0x68;
#[derive(Clone, Copy, Debug)]
pub enum MpuVariant { Mpu6500, Mpu6886, Mpu9250 }
impl MpuVariant {
    fn id(self) -> u8 { match self { Self::Mpu6500 => 0x70, Self::Mpu6886 => 0x19, Self::Mpu9250 => 0x71 } }
}

pub struct Mpu6500 {
    regs: [u8; 128], ptr: u8, first: bool, variant: MpuVariant,
    motion: Arc<ImuMotion>, clock_hz: u64,
    bypass: Arc<std::sync::atomic::AtomicBool>,
}
impl Mpu6500 {
    pub fn new(variant: MpuVariant, motion: Arc<ImuMotion>, clock_hz: u64) -> Self {
        Self::with_bypass(variant, motion, clock_hz, Arc::default())
    }
    pub fn with_bypass(variant: MpuVariant, motion: Arc<ImuMotion>, clock_hz: u64, bypass: Arc<std::sync::atomic::AtomicBool>) -> Self {
        let mut d = Self { regs: [0; 128], ptr: 0, first: true, variant, motion, clock_hz: clock_hz.max(1), bypass };
        d.reset();
        d
    }
    fn reset(&mut self) {
        self.regs = [0; 128];
        self.bypass.store(false, Ordering::Relaxed);
        self.regs[0x75] = self.variant.id();
        // DEVICE_RESET self-clears; §3 reset value of PWR_MGMT_1.
        self.regs[0x6b] = match self.variant { MpuVariant::Mpu6886 => 0x41, _ => 0x01 };
        if matches!(self.variant, MpuVariant::Mpu6886) { self.regs[0x1a] = 0x80; }
    }
    fn latch(&mut self) {
        if self.regs[0x6b] & 0x40 != 0 { return; }
        let (a, g) = if self.motion.mode.load(Ordering::Relaxed) == 0 {
            ([0.0, 0.0, 1.0], [0.0; 3])
        } else {
            motion_script_screen(self.motion.cycle.load(Ordering::Relaxed) as f64 / self.clock_hz as f64)
        };
        let al = 16384.0 / f64::from(1u32 << ((self.regs[0x1c] >> 3) & 3));
        let gl = [131.0, 65.5, 32.8, 16.4][usize::from((self.regs[0x1b] >> 3) & 3)];
        let sat = |v: f64| v.round().clamp(-32768.0, 32767.0) as i16;
        for i in 0..3 {
            self.regs[0x3b + i * 2..0x3d + i * 2].copy_from_slice(&sat(a[i] * al).to_be_bytes());
            self.regs[0x43 + i * 2..0x45 + i * 2].copy_from_slice(&sat(g[i] * gl).to_be_bytes());
        }
        // 25 C: MPU-6500/9250 333.87 LSB/C at 21 C; MPU-6886 326.8 at 25 C.
        let temp: i16 = match self.variant { MpuVariant::Mpu6886 => 0, _ => 1335 };
        if self.regs[0x6b] & 0x08 == 0 { self.regs[0x41..0x43].copy_from_slice(&temp.to_be_bytes()); }
        self.regs[0x3a] |= 1;
    }
}
impl I2cDevice for Mpu6500 {
    fn start(&mut self, read: bool) -> bool {
        if read { self.latch(); } else { self.first = true; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b & 0x7f; self.first = false; return true; }
        let r = self.ptr;
        match r {
            0x6b if b & 0x80 != 0 => self.reset(),
            // RM-MPU-9250A-00 rev 1.4 §4.19: bypass requires the auxiliary master disabled.
            0x37 | 0x6a => { self.regs[usize::from(r)] = b; self.bypass.store(self.regs[0x37] & 2 != 0 && self.regs[0x6a] & 0x20 == 0, Ordering::Relaxed); }
            0x3a..=0x60 | 0x72..=0x73 | 0x75 => {},
            _ => self.regs[usize::from(r)] = b,
        }
        self.ptr = r.wrapping_add(1) & 0x7f;
        true
    }
    fn read(&mut self) -> u8 {
        let r = self.ptr;
        let v = self.regs[usize::from(r)];
        if r == 0x3a || self.regs[0x37] & 0x10 != 0 { self.regs[0x3a] = 0; }
        self.ptr = r.wrapping_add(1) & 0x7f;
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Mpu6500, r: u8, b: u8) { d.start(false); d.write(r); d.write(b); }
    fn rd(d: &mut Mpu6500, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); (0..n).map(|_| d.read()).collect() }
    fn dev(v: MpuVariant) -> Mpu6500 { Mpu6500::new(v, Arc::default(), 1_000_000) }
    #[test]
    fn mpu6500_ids_reset_sleep_and_read_only() {
        for (v, id, pwr, config) in [(MpuVariant::Mpu6500, 0x70, 0x01, 0), (MpuVariant::Mpu6886, 0x19, 0x41, 0x80), (MpuVariant::Mpu9250, 0x71, 0x01, 0)] {
            let mut d = dev(v);
            assert_eq!(rd(&mut d, 0x1a, 1), [config]);
            assert_eq!(rd(&mut d, 0x75, 1), [id]);
            assert_eq!(rd(&mut d, 0x6b, 1), [pwr]);
            wr(&mut d, 0x75, 0xff); wr(&mut d, 0x1c, 0x18);
            wr(&mut d, 0x6b, 0x80);
            assert_eq!(rd(&mut d, 0x75, 1), [id]);
            assert_eq!(rd(&mut d, 0x1c, 1), [0]);
            assert_eq!(rd(&mut d, 0x6b, 1), [pwr]);
        }
    }
    #[test]
    fn mpu6500_arduino_burst_ranges_and_sleep() {
        let mut d = dev(MpuVariant::Mpu6886);
        assert_eq!(rd(&mut d, 0x3b, 14), [0; 14], "the MPU-6886 starts asleep");
        let mut d = dev(MpuVariant::Mpu6500);
        assert_eq!(i16::from_be_bytes(rd(&mut d, 0x3f, 2).try_into().unwrap()), 16384, "the MPU-6500 starts awake");
        wr(&mut d, 0x6b, 0); // CLKSEL 0, as in MPU6050-style Arduino drivers
        for (fs, expected) in [(0, 16384), (1, 8192), (2, 4096), (3, 2048)] {
            wr(&mut d, 0x1c, fs << 3);
            let b = rd(&mut d, 0x3b, 14);
            assert_eq!(i16::from_be_bytes([b[4], b[5]]), expected);
            assert_eq!(i16::from_be_bytes([b[6], b[7]]), 1335);
            assert_eq!(&b[8..14], &[0; 6]);
        }
        wr(&mut d, 0x6b, 0x40);
        wr(&mut d, 0x1c, 0);
        let b = rd(&mut d, 0x3b, 14);
        assert_eq!(i16::from_be_bytes([b[4], b[5]]), 2048, "sleep holds last sample");
    }
    #[test]
    fn mpu6500_interrupts_read_only_temperature_and_gyro() {
        let m = Arc::new(ImuMotion::default());
        m.mode.store(1, Ordering::Relaxed); m.cycle.store(10_057_000, Ordering::Relaxed);
        let mut d = Mpu6500::new(MpuVariant::Mpu6500, m, 1_000_000);
        for r in [0x3a, 0x49, 0x60, 0x72, 0x73, 0x75] {
            let before = d.regs[r]; wr(&mut d, r as u8, 0xff); assert_eq!(d.regs[r], before);
        }
        d.start(true); assert_eq!(d.regs[0x3a] & 1, 1);
        d.ptr = 0x3b; d.read(); assert_eq!(d.regs[0x3a] & 1, 1);
        d.ptr = 0x3a; assert_eq!(d.read() & 1, 1); assert_eq!(d.regs[0x3a] & 1, 0);
        wr(&mut d, 0x37, 0x10); d.start(true); d.ptr = 0x3b; d.read(); assert_eq!(d.regs[0x3a] & 1, 0);
        wr(&mut d, 0x6b, 0x08); d.regs[0x41..0x43].copy_from_slice(&123i16.to_be_bytes());
        assert_eq!(rd(&mut d, 0x41, 2), 123i16.to_be_bytes());
        let (_, gyro) = motion_script_screen(10.057);
        for (fs, scale) in [(0, 131.0), (1, 65.5), (2, 32.8), (3, 16.4)] {
            wr(&mut d, 0x1b, fs << 3);
            let bytes = rd(&mut d, 0x43, 6);
            for i in 0..3 {
                assert_eq!(i16::from_be_bytes([bytes[i * 2], bytes[i * 2 + 1]]), (gyro[i] * scale).round().clamp(-32768.0, 32767.0) as i16);
            }
        }
        let mut d = dev(MpuVariant::Mpu6886); wr(&mut d, 0x6b, 1);
        assert_eq!(rd(&mut d, 0x41, 2), [0, 0]);
    }
    #[test]
    fn mpu6500_motion_gyro_scaling_and_clamping() {
        let m = Arc::new(ImuMotion::default());
        m.mode.store(1, Ordering::Relaxed); m.cycle.store(10_057_000, Ordering::Relaxed);
        let mut d = Mpu6500::new(MpuVariant::Mpu6500, m, 1_000_000);
        wr(&mut d, 0x6b, 0);
        let b = rd(&mut d, 0x3b, 14);
        let g = i16::from_be_bytes([b[12], b[13]]);
        wr(&mut d, 0x1b, 0x18);
        let c = rd(&mut d, 0x3b, 14);
        let g2 = i16::from_be_bytes([c[12], c[13]]);
        assert!((f64::from(g) / 131.0 - f64::from(g2) / 16.4).abs() < 0.1);
        for reg in 0..=255 { wr(&mut d, reg, 255); let _ = rd(&mut d, reg, 2); }
    }
}
