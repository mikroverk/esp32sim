//! Bosch BMA400 12-bit I2C accelerometer (0x14/0x15), driven by the board's motion script.
// BST-BMA400-DS000-14 rev 2.3: Register map p. 48; STATUS, ACC_CONFIG0/1 and
// TEMP_DATA register tables; Data Ready Interrupt p. 26, Latched mode p. 35,
// Interrupt behavior during power mode switching p. 36, Power Modes p. 17;
// EVENT.por_detected (set by power-up or soft reset, cleared on read) p. 56.
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use esp_periph::i2c::I2cDevice;
use super::imu_motion::{motion_script_screen, ImuMotion};

pub struct Bma400 {
    regs: [u8; 256], ptr: u8, first: bool, motion: Arc<ImuMotion>, hz: u64, next: Option<u64>, int_until: Option<u64>,
}
impl Bma400 {
    pub fn new(motion: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 256], ptr: 0, first: true, motion, hz: hz.max(1), next: None, int_until: None };
        d.reset(); d
    }
    fn now(&self) -> u64 { self.motion.cycle.load(Relaxed) }
    fn reset(&mut self) {
        self.regs = [0; 256]; self.regs[0] = 0x90; self.regs[1] = 0x88;
        self.regs[3] = 0x10; self.regs[0x0d] = 1; self.regs[0x1a] = 0x49; self.regs[0x58] = 0x06; self.next = None; self.int_until = None;
    }
    fn mode(&self) -> u8 { match self.regs[0x19] & 3 { 1 => 1, 2 => 2, _ => 0 } }
    fn period(&self) -> u64 {
        let twice_hz = if self.mode() == 1 { 50 } else { 25u64 << ((self.regs[0x1a] & 15).clamp(5, 11) - 5) };
        ((u128::from(self.hz) * 2).div_ceil(u128::from(twice_hz))).clamp(1, u128::from(u64::MAX)) as u64
    }
    fn schedule(&mut self) { if self.mode() != 2 { self.regs[0x0e] = 0; } self.next = (self.mode() != 0).then(|| self.now().saturating_add(self.period())); }
    fn sync(&mut self) {
        let now = self.now();
        let ticks = ((u128::from(now) * 3200 / u128::from(self.hz)) & 0xff_ffff) as u32;
        self.regs[0x0a..0x0d].copy_from_slice(&ticks.to_le_bytes()[..3]);
        if self.int_until.is_some_and(|end| now >= end) { self.regs[0x0e] &= !0x80; self.int_until = None; }
        let Some(next) = self.next else { return };
        if now < next { return; }
        let seconds = now as f64 / self.hz as f64;
        let accel = if self.motion.mode.load(Relaxed) != 0 { motion_script_screen(seconds).0 } else { [0.0, 0.0, 1.0] };
        let scale = f64::from(1024u32 >> (self.regs[0x1a] >> 6));
        for (axis, a) in accel.iter().enumerate() {
            let raw = ((*a * scale).round().clamp(-2048.0, 2047.0) as i16 as u16) & 0x0fff;
            self.regs[4 + 2 * axis] = raw as u8; self.regs[5 + 2 * axis] = (raw >> 8) as u8;
        }
        self.regs[0x11] = 4; // 25 C, 0.5 C/LSB around 23 C.
        self.regs[3] |= 0x80;
        let period = self.period();
        if self.regs[0x1f] & 0x80 != 0 {
            let sample = next + ((now - next) / period) * period;
            let pulse = (u128::from(self.hz).div_ceil(1600)).max(1) as u64;
            if self.regs[0x20] & 0x80 != 0 { self.regs[0x0e] |= 0x80; self.int_until = None; }
            else if now - sample < pulse { self.regs[0x0e] |= 0x80; self.int_until = Some(sample.saturating_add(pulse)); }
            else { self.regs[0x0e] &= !0x80; self.int_until = None; }
        }
        self.next = Some(next.saturating_add(((now - next) / period).saturating_add(1).saturating_mul(period)));
    }
    fn store(&mut self, b: u8) {
        self.sync();
        match self.ptr {
            0x7e if b == 0xb6 => self.reset(),
            0x19 => { self.regs[0x19] = if b & 3 == 3 { b & !3 } else { b }; self.regs[3] = (self.regs[3] & !6) | (self.mode() << 1); self.schedule(); }
            0x1a => { self.regs[0x1a] = b; self.schedule(); }
            0x1b | 0x1f..=0x2d | 0x2f..=0x58 | 0x7c..=0x7d => self.regs[self.ptr as usize] = b,
            _ => {}
        }
        self.ptr = self.ptr.wrapping_add(1);
    }
}
impl I2cDevice for Bma400 {
    fn start(&mut self, read: bool) -> bool { if read { self.sync(); } else { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool { if self.first { self.ptr = b; self.first = false; } else { self.store(b); } true }
    fn read(&mut self) -> u8 {
        let r = self.ptr; let value = self.regs[r as usize];
        if (4..=9).contains(&r) { self.regs[3] &= !0x80; }
        if r == 0x0d { self.regs[0x0d] = 0; }
        if r == 0x0e { self.regs[0x0e] = 0; self.int_until = None; }
        self.ptr = self.ptr.wrapping_add(1); value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rd(d: &mut Bma400, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }
    fn wr(d: &mut Bma400, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); d.stop(); }
    #[test]
    fn bma400_id_reset_and_sparkfun_sequence() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Bma400::new(clock.clone(), 1_000_000);
        assert_eq!(rd(&mut d, 0x0d, 1), [1]); assert_eq!(rd(&mut d, 0x0d, 1), [0]);
        wr(&mut d, 0x7e, 0xb6); assert_eq!(rd(&mut d, 0x0d, 1), [1]); assert_eq!(rd(&mut d, 0x0d, 1), [0]);
        assert_eq!(rd(&mut d, 0, 2), [0x90, 0x88]); assert_eq!(rd(&mut d, 0x19, 3), [0, 0x49, 0]);
        let config = rd(&mut d, 0x19, 1)[0]; wr(&mut d, 0x19, (config & !3) | 2); clock.cycle.store(5000, Relaxed);
        assert_eq!(rd(&mut d, 3, 1)[0] & 0x86, 0x84);
        assert_eq!(rd(&mut d, 4, 9), [0, 0, 0, 0, 0, 2, 16, 0, 0]);
        assert_eq!(rd(&mut d, 3, 1)[0] & 0x80, 0);
        wr(&mut d, 0x7e, 0xb6); assert_eq!(rd(&mut d, 0x19, 2), [0, 0x49]);
        assert_eq!(rd(&mut d, 4, 6), [0; 6]);
    }
    #[test]
    fn bma400_interrupt_ack_and_pulse() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Bma400::new(clock.clone(), 1_000_000);
        wr(&mut d, 0x19, 2); clock.cycle.store(5000, Relaxed); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
        wr(&mut d, 0x1f, 0x80); clock.cycle.store(10_000, Relaxed);
        assert_eq!(rd(&mut d, 4, 1), [0]); assert_eq!(rd(&mut d, 0x0e, 1), [0x80]); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
        clock.cycle.store(15_625, Relaxed); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
        clock.cycle.store(20_000, Relaxed); rd(&mut d, 4, 1); assert_eq!(d.regs[0x0e], 0x80);
        clock.cycle.store(20_700, Relaxed); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
        wr(&mut d, 0x20, 0x80); clock.cycle.store(25_900, Relaxed);
        assert_eq!(rd(&mut d, 0x0e, 1), [0x80]); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
        clock.cycle.store(30_000, Relaxed); d.sync(); wr(&mut d, 0x19, 0); assert_eq!(rd(&mut d, 0x0e, 1), [0]);
    }
    #[test]
    fn bma400_readonly_sleep_motion_and_saturation() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Bma400::new(clock.clone(), 1_000_000);
        wr(&mut d, 0x19, 3); assert_eq!(rd(&mut d, 0x19, 1)[0] & 3, 0);
        wr(&mut d, 0x1a, 9); wr(&mut d, 0x19, 2); clock.cycle.store(5000, Relaxed);
        assert_eq!(rd(&mut d, 0x11, 1), [4]); let rest = rd(&mut d, 4, 6);
        wr(&mut d, 4, 0xff); assert_eq!(rd(&mut d, 4, 6), rest);
        wr(&mut d, 0x19, 0); clock.cycle.store(1_000_000, Relaxed); assert_eq!(rd(&mut d, 3, 1)[0] & 0x80, 0);
        clock.mode.store(1, Relaxed); wr(&mut d, 0x19, 2); clock.cycle.store(10_315_000, Relaxed);
        let sample = rd(&mut d, 4, 6); assert_ne!(sample, rest);
        for msb in [sample[1], sample[3], sample[5]] { assert_eq!(msb & 0xf0, 0); }
        assert!(sample.as_chunks::<2>().0.iter().any(|p| u16::from_le_bytes(*p) == 0x800 || u16::from_le_bytes(*p) == 0x7ff));
    }
    #[test]
    fn bma400_ranges_modes_clamping_and_time() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Bma400::new(clock.clone(), 1_000_000);
        wr(&mut d, 0x19, 1); assert_eq!(d.period(), 40_000); wr(&mut d, 0x19, 3); assert_eq!(d.mode(), 0);
        wr(&mut d, 0x19, 2);
        for range in 0..4 { wr(&mut d, 0x1a, (range << 6) | 9); clock.cycle.fetch_add(5000, Relaxed); let z = rd(&mut d, 8, 2); assert_eq!(u16::from_le_bytes([z[0], z[1]]), 1024 >> range); }
        wr(&mut d, 0x1a, 0xff); assert_eq!(d.period(), 1250);
        clock.cycle.store(u64::MAX, Relaxed); assert_eq!(rd(&mut d, 0x0a, 3).len(), 3);
        wr(&mut d, 0xff, 255); assert_eq!(rd(&mut d, 0xff, 2), [0, 0x90]);
    }
}
