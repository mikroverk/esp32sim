//! Panasonic AMG8833 Grid-EYE thermal array, reference specification 4 February 2016, sections 4-10 and 4-11.
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

pub struct Amg8833 {
    regs: [u8; 256], ptr: u8, first: bool, clock: Arc<ImuMotion>, hz: u64, next: Option<u64>,
    thermistor: f64, object: f64, previous: Option<i16>, unlock: u8,
}
impl Amg8833 {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 256], ptr: 0, first: true, clock, hz: hz.max(1), next: None, thermistor: 25.0, object: 25.0, previous: None, unlock: 0 };
        d.schedule(); d
    }
    fn now(&self) -> u64 { self.clock.cycle.load(Relaxed) }
    fn period(&self) -> u64 {
        let seconds = match self.regs[0] { 0x20 => 60, 0x21 => 10, _ if self.regs[2] & 1 != 0 => 1, _ => 0 };
        if seconds == 0 { self.hz.div_ceil(10).max(1) } else { self.hz.saturating_mul(seconds) }
    }
    fn schedule(&mut self) { self.next = (self.regs[0] != 0x10).then(|| self.now().saturating_add(self.period())); }
    /// A uniform scene and the die thermistor, both in degrees C.
    pub fn set_temperatures(&mut self, thermistor: f64, object: f64) {
        if !thermistor.is_finite() || !object.is_finite() { return; }
        self.sync(); self.thermistor = thermistor.clamp(-20.0, 80.0); self.object = object.clamp(0.0, 80.0);
    }
    fn threshold(&self, reg: usize) -> i16 {
        let raw = u16::from_le_bytes([self.regs[reg], self.regs[reg + 1] & 15]); ((raw << 4) as i16) >> 4
    }
    fn frame(&mut self) {
        let raw_pixel = (self.object / 0.25).round() as i16;
        let old = self.previous.replace(raw_pixel);
        let pixel = if self.regs[7] & 0x20 != 0 { old.map_or(raw_pixel, |v| ((i32::from(v) + i32::from(raw_pixel)) / 2) as i16) } else { raw_pixel };
        let bytes = ((pixel as u16) & 0xfff).to_le_bytes();
        for p in self.regs[0x80..].as_chunks_mut::<2>().0 { *p = bytes; }
        let t = (self.thermistor / 0.0625).round() as i16;
        let raw = t.unsigned_abs().min(0x7ff) | if t < 0 { 0x800 } else { 0 };
        self.regs[0x0e..0x10].copy_from_slice(&raw.to_le_bytes());
        // Grid-EYE reference specification 2016, §4-11: INTEN controls the pin, not the table.
        let value = if self.regs[3] & 2 != 0 { pixel } else { pixel - old.unwrap_or(pixel) };
        let active = value > self.threshold(8) || value < self.threshold(10);
        self.regs[0x10..0x18].fill(if active { 0xff } else { 0 });
        if active { self.regs[4] |= 2; }
    }
    fn sync(&mut self) {
        let Some(next) = self.next else { return }; let now = self.now(); if now < next { return; }
        self.frame();
        let p = self.period().max(1); let count = ((now - next) / p).saturating_add(1);
        // Two frames suffice for a two-sample average with a constant scene.
        for _ in 1..count.min(2) { self.frame(); }
        self.next = Some(next.saturating_add(count.saturating_mul(p)));
    }
    fn write_register(&mut self, r: u8, v: u8) {
        if self.regs[0] == 0x10 && (r, v) != (0, 0) { return; }
        match r {
            0 if matches!(v, 0 | 0x10 | 0x20 | 0x21) => { self.regs[0] = v; self.schedule(); }
            1 if v == 0x30 || v == 0x3f => { self.regs[4] = 0; self.regs[0x10..0x18].fill(0); if v == 0x3f { self.previous = None; self.schedule(); } }
            2 => { self.regs[2] = v & 1; self.schedule(); }
            3 => self.regs[3] = v & 3,
            5 => { self.regs[4] &= !(v & 0x06); if v & 2 != 0 { self.regs[0x10..0x18].fill(0); } }
            7 if self.unlock == 3 => self.regs[7] = v & 0x20,
            0x1f => self.unlock = match (self.unlock, v) { (0, 0x50) => 1, (1, 0x45) => 2, (2, 0x57) => 3, _ => 0 },
            8..=13 => self.regs[r as usize] = if r & 1 == 0 { v } else { v & 15 },
            _ => (),
        }
    }
}
impl I2cDevice for Amg8833 {
    // 2016 reference spec §4-11: reads in sleep are invalid; NACK is a conservative model, not a documented bus response.
    fn start(&mut self, read: bool) -> bool { self.sync(); if !read { self.first = true; } !read || self.regs[0] != 0x10 }
    fn write(&mut self, b: u8) -> bool {
        self.sync(); if self.first { self.ptr = b; self.first = false; } else { self.write_register(self.ptr, b); self.ptr = self.ptr.wrapping_add(1); } true
    }
    fn read(&mut self) -> u8 { let b = self.regs[self.ptr as usize]; self.ptr = self.ptr.wrapping_add(1); b }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Amg8833, r: u8, v: u8) { assert!(d.start(false)); assert!(d.write(r)); assert!(d.write(v)); }
    fn read(d: &mut Amg8833, r: u8, n: usize) -> Vec<u8> { assert!(d.start(false)); assert!(d.write(r)); assert!(d.start(true)); (0..n).map(|_| d.read()).collect() }
    #[test]
    fn adafruit_frame_and_thermistor() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Amg8833::new(clock.clone(), 1_000_000);
        write(&mut d, 0, 0); write(&mut d, 1, 0x3f); write(&mut d, 3, 0); write(&mut d, 2, 0);
        d.set_temperatures(-0.25, 36.5); clock.cycle.store(100_000, Relaxed);
        assert_eq!(read(&mut d, 0x0e, 2), [4, 8]); assert!(read(&mut d, 0x80, 128).as_chunks::<2>().0.iter().all(|p| *p == [0x92, 0]));
        d.set_temperatures(0.0, 0.0); write(&mut d, 0x1f, 0x50); write(&mut d, 0x1f, 0x45); write(&mut d, 0x1f, 0x57); write(&mut d, 7, 0x20); write(&mut d, 0x1f, 0); clock.cycle.store(200_000, Relaxed);
        assert_eq!(read(&mut d, 0x80, 2), [0x49, 0]);
    }
    #[test]
    fn review_standby_and_sleep_writes() {
        for (mode, delay) in [(0x21, 10_000_000), (0x20, 60_000_000)] {
            let clock = Arc::new(ImuMotion::default()); let mut d = Amg8833::new(clock.clone(), 1_000_000);
            write(&mut d, 0, mode); d.set_temperatures(25.0, 30.0);
            clock.cycle.store(delay - 1, Relaxed); assert_eq!(read(&mut d, 0x80, 2), [0, 0]);
            clock.cycle.store(delay, Relaxed); assert_eq!(read(&mut d, 0x80, 2), [120, 0]);
            write(&mut d, 0, 0x10); write(&mut d, 2, 1); write(&mut d, 0, 0); assert_eq!(read(&mut d, 2, 1), [0]);
        }
    }
    #[test]
    fn review_interrupt_modes_thresholds_and_clear() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Amg8833::new(clock.clone(), 1_000_000);
        write(&mut d, 8, 4); write(&mut d, 3, 1); d.set_temperatures(25.0, 25.0);
        clock.cycle.store(100_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [0]);
        d.set_temperatures(25.0, 27.0); clock.cycle.store(200_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [2]);
        write(&mut d, 5, 2); assert_eq!(read(&mut d, 4, 1), [0]); assert_eq!(read(&mut d, 0x10, 8), [0; 8]);
        clock.cycle.store(300_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [0]);
        write(&mut d, 3, 2); write(&mut d, 8, 0xff); write(&mut d, 9, 7); write(&mut d, 10, 4);
        d.set_temperatures(25.0, 0.0); clock.cycle.store(400_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [2]);
        write(&mut d, 5, 2); write(&mut d, 10, 0); write(&mut d, 8, 0xfc); write(&mut d, 9, 0x0f);
        clock.cycle.store(500_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [2]); assert_eq!(read(&mut d, 0x10, 8), [0xff; 8]);
    }
    #[test]
    fn alarm_sleep_and_frame_rate() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Amg8833::new(clock.clone(), 1_000_000);
        d.set_temperatures(25.0, 30.0); write(&mut d, 8, 100); write(&mut d, 3, 3);
        clock.cycle.store(100_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [2]); assert_eq!(read(&mut d, 0x10, 8), [0xff; 8]);
        write(&mut d, 1, 0x30); assert_eq!(read(&mut d, 4, 1), [0]);
        write(&mut d, 0, 0x10); assert!(!d.start(true)); write(&mut d, 0, 0); write(&mut d, 2, 1);
        d.set_temperatures(25.0, 40.0); clock.cycle.store(1_099_999, Relaxed); assert_eq!(read(&mut d, 0x80, 2), [120, 0]);
        clock.cycle.store(1_100_000, Relaxed); assert_eq!(read(&mut d, 0x80, 2), [160, 0]);
    }
}
