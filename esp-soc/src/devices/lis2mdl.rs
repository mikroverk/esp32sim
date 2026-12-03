//! ST LIS2MDL magnetometer, I2C address 0x1e. DS12144 Rev 6, sections 5 and 6:
//! DS12144 Rev 6 §6.1.1 uses seven address bits; drivers also rely on increment without the MSB.
//! Conversions are sampled on reads rather than scheduled at the selected ODR.
use super::imu_motion::{rotate_screen, ImuMotion};
use esp_periph::i2c::I2cDevice;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

pub struct Lis2mdl {
    regs: [u8; 256],
    ptr: u8,
    first: bool,
    /// Magnetic field in µT in the sensor's axes at rest.
    pub field: [f64; 3],
    motion: Option<(Arc<ImuMotion>, u64)>,
}

impl Default for Lis2mdl { fn default() -> Self { Self::new() } }
impl Lis2mdl {
    pub fn new() -> Self {
        let mut d = Self { regs: [0; 256], ptr: 0, first: true, field: [20.0, 0.0, -40.0], motion: None };
        d.reset();
        d
    }
    pub fn with_motion(motion: Arc<ImuMotion>, clock_hz: u64) -> Self {
        Self { motion: Some((motion, clock_hz)), ..Self::new() }
    }
    fn reset(&mut self) {
        self.regs = [0; 256];
        self.regs[0x4f] = 0x40;
        self.regs[0x60] = 0x03;
        self.regs[0x63] = 0xe0;
    }
    fn latch(&mut self) {
        let mode = self.regs[0x60] & 3;
        if mode > 1 { return; }
        let field = match &self.motion {
            Some((m, hz)) if m.mode.load(Relaxed) != 0 && *hz != 0 => rotate_screen(self.field, m.cycle.load(Relaxed) as f64 / *hz as f64),
            _ => self.field,
        };
        for (axis, value) in field.into_iter().enumerate() {
            let offset = i16::from_le_bytes([self.regs[0x45 + axis * 2], self.regs[0x46 + axis * 2]]);
            let raw = (value / 0.15 - f64::from(offset)).round().clamp(-32768.0, 32767.0) as i16;
            let bytes = if self.regs[0x62] & 8 != 0 { raw.to_be_bytes() } else { raw.to_le_bytes() };
            self.regs[0x68 + axis * 2..0x6a + axis * 2].copy_from_slice(&bytes);
        }
        self.regs[0x67] |= 0x0f;
        if mode == 1 { self.regs[0x60] |= 3; }
    }
}

impl I2cDevice for Lis2mdl {
    fn start(&mut self, read: bool) -> bool {
        if self.regs[0x62] & 0x20 != 0 { return false; }
        if read { self.latch(); } else { self.first = true; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b & 0x7f; self.first = false; return true; }
        match self.ptr {
            0x60 if b & 0x20 != 0 => self.reset(),
            // DS12144 Rev 6 table 23: REBOOT refreshes trims, not user registers.
            0x60 => self.regs[0x60] = b & !0x40,
            0x45..=0x4a | 0x61..=0x63 | 0x65..=0x66 => self.regs[usize::from(self.ptr)] = b,
            _ => {}
        }
        self.ptr = self.ptr.wrapping_add(1);
        true
    }
    fn read(&mut self) -> u8 {
        let r = self.ptr;
        self.ptr = self.ptr.wrapping_add(1);
        let value = self.regs[usize::from(r)];
        if r == 0x6d { self.regs[0x67] &= !0x0f; }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut Lis2mdl, reg: u8, data: &[u8]) { assert!(d.start(false)); d.write(reg); for &b in data { d.write(b); } d.stop(); }
    fn rd(d: &mut Lis2mdl, reg: u8, n: usize) -> Vec<u8> { assert!(d.start(false)); d.write(reg); assert!(d.start(true)); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }

    #[test]
    fn id_reset_and_register_pointer() {
        let mut d = Lis2mdl::new();
        assert_eq!(rd(&mut d, 0x4f, 1), [0x40]);
        assert_eq!(rd(&mut d, 0xcf, 1), [0x40]); // MSB is masked
        assert_eq!(rd(&mut d, 0x60, 4), [3, 0, 0, 0xe0]);
        wr(&mut d, 0x60, &[0x0c, 0x12, 0x10]);
        assert_eq!(rd(&mut d, 0x60, 3), [0x0c, 0x12, 0x10]);
        wr(&mut d, 0x60, &[0x20]);
        assert_eq!(rd(&mut d, 0x60, 3), [3, 0, 0]);
        wr(&mut d, 0x60, &[0x40]);
        assert_eq!(rd(&mut d, 0x4f, 1), [0x40]);
    }
    #[test]
    fn arduino_burst_and_conversion() {
        let mut d = Lis2mdl::new();
        d.field = [30.0, -45.0, 0.15];
        wr(&mut d, 0x60, &[0]);
        assert_eq!(rd(&mut d, 0x67, 1)[0] & 8, 8);
        let v = rd(&mut d, 0x68, 6);
        assert_eq!(v, [200, 0, 0xd4, 0xfe, 1, 0]);
        wr(&mut d, 0x45, &[50, 0]);
        wr(&mut d, 0x62, &[8]);
        assert_eq!(&rd(&mut d, 0x68, 2), &[0, 150]);
        wr(&mut d, 0x60, &[1]);
        let _ = rd(&mut d, 0x68, 6);
        assert_eq!(rd(&mut d, 0x60, 1)[0] & 3, 3);
    }
    #[test]
    fn clamps_and_motion() {
        let motion = Arc::new(ImuMotion::default());
        let mut d = Lis2mdl::with_motion(motion.clone(), 1_000_000_000);
        d.field = [1e30, -1e30, 0.0];
        wr(&mut d, 0x60, &[0]);
        assert_eq!(rd(&mut d, 0x68, 4), [0xff, 0x7f, 0, 0x80]);
        d.field = [20.0, 0.0, -40.0];
        let rest = rd(&mut d, 0x68, 6);
        motion.mode.store(1, Relaxed);
        motion.cycle.store(6_500_000_000, Relaxed);
        assert_ne!(rd(&mut d, 0x68, 6), rest);
    }
    #[test]
    fn register_msb_and_reboot_preserve_configuration() {
        let mut d = Lis2mdl::new();
        wr(&mut d, 0x45, &[0x42]); wr(&mut d, 0x62, &[0x10]);
        wr(&mut d, 0x60, &[0x48]);
        assert_eq!(rd(&mut d, 0x45, 1), [0x42]);
        assert_eq!(rd(&mut d, 0x62, 1), [0x10]);
        assert_eq!(rd(&mut d, 0x60, 1), [0x08]);
        assert_eq!(rd(&mut d, 0xcf, 1), [0x40]);
        assert_eq!(rd(&mut d, 0xe8, 6), rd(&mut d, 0x68, 6));
    }
    #[test]
    fn idle_status_and_interrupt_registers() {
        let mut d = Lis2mdl::new();
        wr(&mut d, 0x63, &[0xa5]); wr(&mut d, 0x65, &[0x34, 0x12]);
        assert_eq!(rd(&mut d, 0x63, 1), [0xa5]); assert_eq!(rd(&mut d, 0x65, 2), [0x34, 0x12]);
        wr(&mut d, 0x60, &[0]); let original = rd(&mut d, 0x68, 5);
        assert_eq!(rd(&mut d, 0x67, 1), [0x0f]);
        wr(&mut d, 0x60, &[3]); d.field = [0.0; 3];
        assert_eq!(rd(&mut d, 0x68, 5), original); assert_eq!(rd(&mut d, 0x67, 1), [0x0f]);
        rd(&mut d, 0x6d, 1); assert_eq!(rd(&mut d, 0x67, 1), [0]);
    }
    #[test]
    fn i2c_disable() {
        let mut d = Lis2mdl::new();
        wr(&mut d, 0x62, &[0x20]);
        assert!(!d.start(false));
    }
}
