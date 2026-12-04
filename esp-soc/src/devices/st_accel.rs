//! ST LIS3DH and LIS2DW12 I2C accelerometers (SA0 selects 0x18 or 0x19).
use esp_periph::i2c::I2cDevice;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use super::imu_motion::{motion_script_screen, ImuMotion};

/// The two related, but register-incompatible, accelerometers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StAccelVariant { Lis3dh, Lis2dw12 }

pub struct StAccel {
    variant: StAccelVariant,
    regs: [u8; 128],
    ptr: u8,
    first: bool,
    motion: Arc<ImuMotion>,
    clock_hz: u64,
    next: Option<u64>,
    accel: [f64; 3],
    read_mask: u8,
}

impl StAccel {
    pub fn new(variant: StAccelVariant) -> Self {
        Self::with_motion(variant, Arc::new(ImuMotion::default()), 1_000_000_000)
    }
    pub fn with_motion(variant: StAccelVariant, motion: Arc<ImuMotion>, clock_hz: u64) -> Self {
        let mut d = Self { variant, regs: [0; 128], ptr: 0, first: false, motion, clock_hz: clock_hz.max(1), next: None, accel: [0.0, 0.0, 1.0], read_mask: 0 };
        d.reset();
        d
    }
    fn reset(&mut self) {
        self.regs = [0; 128];
        match self.variant {
            StAccelVariant::Lis3dh => { self.regs[0x0f] = 0x33; self.regs[0x1e] = 0x10; self.regs[0x20] = 0x07; }
            StAccelVariant::Lis2dw12 => { self.regs[0x0f] = 0x44; self.regs[0x21] = 0x04; }
        }
        self.next = None;
        self.read_mask = 0;
    }
    /// Set a static acceleration in g; finite values are saturated on conversion.
    pub fn set_accel(&mut self, accel: [f64; 3]) { self.accel = accel.map(|v| if v.is_finite() { v } else { 0.0 }); }
    fn now(&self) -> u64 { self.motion.cycle.load(Ordering::Relaxed) }
    // LIS3DH DocID17530 Rev 2 tables 4, 10, 31 and 38; LIS2DW12 DS11811 Rev 9 tables 3, 29-31, 40.
    fn resolution(&self) -> (u32, f64) {
        match self.variant {
            StAccelVariant::Lis3dh => {
                let mg = [1.0, 2.0, 4.0, 12.0][((self.regs[0x23] >> 4) & 3) as usize];
                if self.regs[0x20] & 8 != 0 { (8, mg * 16.0) }
                else if self.regs[0x23] & 8 != 0 { (12, mg) } else { (10, mg * 4.0) }
            }
            StAccelVariant::Lis2dw12 => {
                let fs = ((self.regs[0x25] >> 4) & 3) as usize;
                if (self.regs[0x20] >> 2) & 3 != 1 && self.regs[0x20] & 3 == 0 {
                    (12, [0.976, 1.952, 3.904, 7.808][fs])
                } else { (14, [0.244, 0.488, 0.976, 1.952][fs]) }
            }
        }
    }
    fn period(&self) -> Option<u64> {
        let odr = (self.regs[0x20] >> 4) as usize;
        let mhz = match self.variant {
            StAccelVariant::Lis3dh => [0, 1000, 10000, 25000, 50000, 100000, 200000, 400000, 1600000, if self.regs[0x20] & 8 != 0 { 5376000 } else { 1344000 }].get(odr).copied().unwrap_or(0),
            StAccelVariant::Lis2dw12 => {
                let mode = (self.regs[0x20] >> 2) & 3;
                if mode >= 2 { 0 } else if mode == 1 {
                    [0, 12500, 12500, 25000, 50000, 100000, 200000, 400000, 800000, 1600000].get(odr).copied().unwrap_or(0)
                } else { [0, 1600, 12500, 25000, 50000, 100000, 200000, 200000, 200000, 200000].get(odr).copied().unwrap_or(0) }
            }
        };
        if mhz == 0 { None } else { Some(((self.clock_hz as u128 * 1000 / mhz as u128).min(u64::MAX as u128) as u64).max(1)) }
    }
    fn schedule(&mut self) { self.next = self.period().map(|p| self.now().saturating_add(p)); }
    fn sample(&mut self) {
        let accel = if self.motion.mode.load(Ordering::Relaxed) != 0 {
            motion_script_screen(self.now() as f64 / self.clock_hz as f64).0
        } else { self.accel };
        let (bits, mg) = self.resolution();
        let limit = (1i32 << (bits - 1)) as f64;
        let bdu = match self.variant { StAccelVariant::Lis3dh => self.regs[0x23] & 0x80 != 0, StAccelVariant::Lis2dw12 => self.regs[0x21] & 8 != 0 };
        for (axis, value) in accel.iter().enumerate() {
            if self.variant == StAccelVariant::Lis3dh && self.regs[0x20] & (1 << axis) == 0 { continue; }
            if bdu && matches!((self.read_mask >> (axis * 2)) & 3, 1 | 2) { continue; }
            let counts = (value * 1000.0 / mg).round().clamp(-limit, limit - 1.0) as i16;
            let raw = counts << (16 - bits);
            // BLE is available only in high-resolution mode (LIS3DH Rev 2 table 37).
            let bytes = if self.variant == StAccelVariant::Lis3dh && self.regs[0x23] & 0x48 == 0x48 && self.regs[0x20] & 8 == 0 { raw.to_be_bytes() } else { raw.to_le_bytes() };
            self.regs[0x28 + axis * 2..0x2a + axis * 2].copy_from_slice(&bytes);
            self.read_mask &= !(3 << (axis * 2));
            if self.variant == StAccelVariant::Lis3dh { self.regs[0x27] |= 8 | (1 << axis); }
        }
        if self.variant == StAccelVariant::Lis2dw12 { self.regs[0x27] |= 1; }
    }
    fn sync(&mut self) {
        if let (Some(at), Some(period)) = (self.next, self.period()) {
            let now = self.now();
            if now >= at {
                self.sample();
                let count = 1 + (now - at) / period;
                self.next = Some(at.saturating_add(count.saturating_mul(period)));
            }
        }
    }
    fn advance(&mut self) {
        match self.variant {
            StAccelVariant::Lis3dh if self.ptr & 0x80 != 0 => self.ptr = 0x80 | (self.ptr.wrapping_add(1) & 0x7f),
            StAccelVariant::Lis2dw12 if self.regs[0x21] & 4 != 0 => self.ptr = self.ptr.wrapping_add(1),
            _ => {}
        }
    }
}

impl I2cDevice for StAccel {
    fn start(&mut self, read: bool) -> bool { self.sync(); if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b; self.first = false; return true; }
        let r = self.ptr & 0x7f;
        match (self.variant, r) {
            (StAccelVariant::Lis2dw12, 0x21) if b & 0x40 != 0 => self.reset(),
            (StAccelVariant::Lis3dh, 0x20..=0x26) | (StAccelVariant::Lis2dw12, 0x20..=0x25) => {
                self.regs[r as usize] = b;
                if r == 0x20 { self.schedule(); }
            }
            // Configuration is retained without modelling FIFO and interrupt behaviour (register maps:
            // LIS3DH DocID17530 Rev 2 table 21; LIS2DW12 DS11811 Rev 9 table 21).
            (StAccelVariant::Lis3dh, 0x1f | 0x2e | 0x30 | 0x32..=0x34 | 0x36..=0x38 | 0x3a..=0x3f)
            | (StAccelVariant::Lis2dw12, 0x2e | 0x30..=0x36 | 0x3c..=0x3f) => self.regs[r as usize] = b,
            _ => {}
        }
        self.advance();
        true
    }
    fn read(&mut self) -> u8 {
        self.sync();
        let r = self.ptr & 0x7f;
        let result = self.regs[r as usize];
        if (0x28..=0x2d).contains(&r) {
            let byte = r - 0x28;
            self.read_mask |= 1 << byte;
            match self.variant {
                StAccelVariant::Lis3dh => if self.read_mask & (3 << (byte & !1)) == 3 << (byte & !1) {
                    self.regs[0x27] &= !(1 << (byte / 2)); if self.regs[0x27] & 7 == 0 { self.regs[0x27] &= !8; }
                },
                // DRDY is latched until the high byte of any axis (29h, 2Bh, 2Dh) is read
                // (AN5038 Rev 6 section 4.3, p. 14).
                StAccelVariant::Lis2dw12 => if byte & 1 != 0 { self.regs[0x27] &= !1; },
            }
        }
        self.advance();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut StAccel, reg: u8, value: u8) { assert!(d.start(false)); assert!(d.write(reg)); assert!(d.write(value)); }
    fn read(d: &mut StAccel, reg: u8, n: usize) -> Vec<u8> { d.start(false); d.write(reg); d.start(true); (0..n).map(|_| d.read()).collect() }
    fn sensor(v: StAccelVariant) -> (StAccel, Arc<ImuMotion>) { let m = Arc::new(ImuMotion::default()); (StAccel::with_motion(v, m.clone(), 1_000_000), m) }
    #[test]
    fn st_accel_lis3dh_adafruit_sequence_and_modes() {
        let (mut d, m) = sensor(StAccelVariant::Lis3dh);
        assert_eq!(read(&mut d, 0x0f, 1), [0x33]);
        assert_eq!(read(&mut d, 0x20, 1), [7]);
        d.set_accel([0.5, -1.0, 1.0]);
        write(&mut d, 0x20, 0x77); write(&mut d, 0x23, 0x88);
        m.cycle.store(2500, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0xa8, 6), [0x40, 0x1f, 0x80, 0xc1, 0x80, 0x3e]);
        assert_eq!(read(&mut d, 0x28, 3), [0x40; 3]);
        write(&mut d, 0x23, 0x30); write(&mut d, 0x20, 0x7f);
        m.cycle.store(5000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0xa8, 6), [0, 3, 0, 0xfb, 0, 5]);
    }
    #[test]
    fn st_accel_lis2dw12_driver_reset_increment_and_clamp() {
        let (mut d, m) = sensor(StAccelVariant::Lis2dw12);
        assert_eq!(read(&mut d, 0x0f, 1), [0x44]);
        assert_eq!(read(&mut d, 0x21, 1), [4]);
        d.set_accel([1.0, -0.25, 1000.0]);
        write(&mut d, 0x21, 0x0c); write(&mut d, 0x20, 0x54);
        m.cycle.store(10_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x27, 1), [1]);
        assert_eq!(read(&mut d, 0x28, 6), [0x08, 0x40, 0xfc, 0xef, 0xfc, 0x7f]);
        assert_eq!(read(&mut d, 0x27, 1), [0]);
        write(&mut d, 0x21, 0); assert_eq!(read(&mut d, 0x29, 2), [0x40, 0x40]);
        write(&mut d, 0x21, 0x40); assert_eq!(read(&mut d, 0x20, 2), [0, 4]);
        assert_eq!(read(&mut d, 0x0f, 1), [0x44]);
    }
    #[test]
    fn st_accel_lis2dw12_datasheet_conversion_vector() {
        let (mut d, m) = sensor(StAccelVariant::Lis2dw12);
        // AN5038 Rev 6 section 4.5.1: -168, 30 and 4287 counts at 0.244 mg/count.
        d.set_accel([-168.0 * 0.000244, 30.0 * 0.000244, 4287.0 * 0.000244]);
        write(&mut d, 0x20, 0x54); m.cycle.store(10_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x28, 6), [0x60, 0xfd, 0x78, 0, 0xfc, 0x42]);
    }
    #[test]
    fn st_accel_registers_and_rates() {
        let (mut d, _) = sensor(StAccelVariant::Lis3dh);
        assert_eq!(read(&mut d, 0x1e, 1), [0x10]);
        for r in [0x1f, 0x2e, 0x30, 0x32, 0x38, 0x3a] { write(&mut d, r, 0xa5); assert_eq!(read(&mut d, r, 1), [0xa5]); }
        write(&mut d, 0x20, 0x9f); assert_eq!(d.period(), Some(186));
        write(&mut d, 0x20, 0x97); assert_eq!(d.period(), Some(744));
        let (mut d, _) = sensor(StAccelVariant::Lis2dw12);
        for r in [0x2e, 0x34, 0x3f] { write(&mut d, r, 0xa5); assert_eq!(read(&mut d, r, 1), [0xa5]); }
        write(&mut d, 0x25, 0x30); write(&mut d, 0x20, 0x70);
        assert_eq!(d.resolution(), (12, 7.808)); assert_eq!(d.period(), Some(5000));
        d.set_accel([0.7808, 0.0, 0.0]); d.motion.cycle.store(5000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x28, 2), [0x40, 0x06]);
        // High-performance mode at ±16 g: 14 bits at 1.952 mg/digit (DS11811 Rev 9 table 3, p. 6).
        write(&mut d, 0x20, 0x74); assert_eq!(d.resolution(), (14, 1.952)); d.motion.cycle.store(7500, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x28, 2), [0x40, 0x06]);
        write(&mut d, 0x20, 0x78); assert_eq!(d.period(), None);
    }
    #[test]
    fn st_accel_bdu_ble_axes_and_status() {
        let (mut d, m) = sensor(StAccelVariant::Lis3dh);
        d.set_accel([0.5, 0.25, 1.0]); write(&mut d, 0x23, 0xc8); write(&mut d, 0x20, 0x57);
        m.cycle.store(10_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x27, 1), [0x0f]);
        assert_eq!(read(&mut d, 0x28, 1), [0x1f]);
        d.set_accel([1.0, 0.5, 0.25]); m.cycle.store(20_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x29, 1), [0x40]);
        assert_eq!(read(&mut d, 0x27, 1), [0x0e]);
        assert_eq!(read(&mut d, 0xaa, 4), [0x1f, 0x40, 0x0f, 0xa0]);
        assert_eq!(read(&mut d, 0x27, 1), [0]);
        write(&mut d, 0x23, 0x40); write(&mut d, 0x20, 0x56);
        m.cycle.store(30_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0xa8, 2), [0x1f, 0x40]);
        assert_eq!(read(&mut d, 0xaa, 2), [0x40, 0x1f]);
    }
    #[test]
    fn st_accel_dw_drdy_and_grid() {
        let (mut d, m) = sensor(StAccelVariant::Lis2dw12);
        write(&mut d, 0x20, 0x54); m.cycle.store(15_000, Ordering::Relaxed);
        assert_eq!(read(&mut d, 0x27, 1), [1]); assert_eq!(d.next, Some(20_000));
        read(&mut d, 0x28, 1); assert_eq!(read(&mut d, 0x27, 1), [1]);
        read(&mut d, 0x29, 1); assert_eq!(read(&mut d, 0x27, 1), [0]);
        m.cycle.store(20_000, Ordering::Relaxed); assert_eq!(read(&mut d, 0x27, 1), [1]);
        read(&mut d, 0x28, 1); read(&mut d, 0x2c, 1); assert_eq!(read(&mut d, 0x27, 1), [1]);
        read(&mut d, 0x2b, 1); assert_eq!(read(&mut d, 0x27, 1), [0]);
    }
    #[test]
    fn st_accel_reserved_odr_and_pointer_never_panic() {
        for v in [StAccelVariant::Lis3dh, StAccelVariant::Lis2dw12] {
            let (mut d, _) = sensor(v);
            for b in 0..=255 { write(&mut d, 0x20, b); let _ = read(&mut d, b, 256); }
        }
    }
}
