//! NXP PCF8523 RTC, datasheet Rev. 7 §§8.1–8.7, 8.10 and 8.11.
use std::sync::{Arc, atomic::Ordering::Relaxed};
use esp_periph::i2c::I2cDevice;
use super::{bcd_calendar::{self as calendar, EPOCH, SPAN}, imu_motion::ImuMotion};

pub const PCF8523_ADDRESS: u8 = 0x68;
/// Uses the board's emulated cycle counter, not wall time. `set_epoch` seeds Unix seconds.
pub struct Pcf8523 {
    regs: [u8; 20], ptr: u8, first: bool, clock: Arc<ImuMotion>, hz: u64,
    epoch: u64, anchor: u64, weekday: u8, pending: Option<[u8; 7]>,
}
impl Pcf8523 {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 20], ptr: 0, first: true, clock, hz: hz.max(1), epoch: EPOCH, anchor: 0, weekday: 6, pending: None };
        d.reset(); d.sync(); d
    }
    fn now(&self) -> u64 { self.clock.cycle.load(Relaxed) }
    fn elapsed(&self) -> u64 { if self.regs[0] & 0x20 != 0 { 0 } else { self.now().saturating_sub(self.anchor) / self.hz } }
    fn current(&self) -> u64 { EPOCH + (self.epoch - EPOCH + self.elapsed() % SPAN) % SPAN }
    fn weekday_now(&self) -> u8 { ((u64::from(self.weekday) + (self.epoch % 86400 + self.elapsed() % 604800) / 86400) % 7) as u8 }
    fn reset(&mut self) {
        self.regs[..3].copy_from_slice(&[0, 0, 0xe0]); self.regs[3] |= 0x80;
        for a in &mut self.regs[10..14] { *a |= 0x80; }
        self.regs[14..17].copy_from_slice(&[0, 0, 7]); self.regs[18] = 7;
    }
    /// Set a UTC Unix timestamp in 2000–2099; returns false outside that range.
    pub fn set_epoch(&mut self, seconds: u64) -> bool {
        if !(EPOCH..EPOCH + SPAN).contains(&seconds) { return false; }
        self.epoch = seconds; self.anchor = self.now(); self.weekday = calendar::weekday(seconds - EPOCH); self.regs[3] &= 0x7f; self.sync(); true
    }
    fn sync(&mut self) {
        let mut time = calendar::registers(self.current() - EPOCH, self.weekday_now(), self.regs[0] & 8 != 0);
        time[0] |= self.regs[3] & 0x80; self.regs[3..10].copy_from_slice(&time);
    }
    fn commit(&mut self) {
        if let Some(p) = self.pending.take() {
            if let Some((seconds, weekday)) = calendar::time_of(&p, self.regs[0] & 8 != 0) {
                self.epoch = EPOCH + seconds; self.weekday = weekday; self.anchor = self.now(); self.regs[3] = p[0] & 0x80; self.sync();
            }
        }
    }
    fn write_register(&mut self, v: u8) {
        self.sync(); let r = usize::from(self.ptr);
        match self.ptr {
            0 if v == 0x58 => { let weekday = self.weekday_now(); self.epoch = self.current(); self.weekday = weekday; self.anchor = self.now(); self.reset(); }
            0 => {
                if (v ^ self.regs[0]) & 0x20 != 0 {
                    if v & 0x20 != 0 { let weekday = self.weekday_now(); self.epoch = self.current(); self.weekday = weekday; }
                    self.anchor = if v & 0x20 == 0 { self.now().saturating_sub(self.hz / 2) } else { self.now() };
                }
                self.regs[0] = v & 0xaf;
            }
            1 => self.regs[1] = (self.regs[1] & v & 0xf8) | (v & 7),
            2 => self.regs[2] = (v & 0xe3) | (self.regs[2] & v & 8),
            3..=9 => {
                let p = self.pending.get_or_insert_with(|| self.regs[3..10].try_into().expect("fixed slice"));
                p[r - 3] = v & [0xff, 0x7f, 0x3f, 0x3f, 7, 0x1f, 0xff][r - 3];
            }
            10..=19 => self.regs[r] = v & [0xff, 0xbf, 0xbf, 0x87, 0xff, 0xff, 7, 0xff, 0x77, 0xff][r - 10],
            _ => (),
        }
    }
}
impl I2cDevice for Pcf8523 {
    fn start(&mut self, read: bool) -> bool { if read { self.commit(); self.sync(); } else { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = if b <= 19 { b } else { 0 }; self.first = false; }
        else { self.write_register(b); self.ptr = if self.ptr >= 19 { 0 } else { self.ptr + 1 }; }
        true
    }
    fn read(&mut self) -> u8 { let v = self.regs[usize::from(self.ptr)]; self.ptr = if self.ptr >= 19 { 0 } else { self.ptr + 1 }; v }
    fn stop(&mut self) { self.commit(); }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Pcf8523, reg: u8, values: &[u8]) { d.start(false); d.write(reg); for &v in values { d.write(v); } d.stop(); }
    fn read(d: &mut Pcf8523, reg: u8, n: usize) -> Vec<u8> { d.start(false); d.write(reg); d.start(true); (0..n).map(|_| d.read()).collect() }
    #[test]
    fn pcf8523_calendar_and_rtclib() {
        let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0, 3), [0, 0, 0xe0]); assert_eq!(read(&mut d, 3, 1), [0x80]);
        write(&mut d, 3, &[0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24]);
        assert_eq!(read(&mut d, 3, 7), [0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24]);
        c.cycle.store(3_000_000, Relaxed); assert_eq!(read(&mut d, 3, 7), [1, 0, 0, 0x29, 4, 2, 0x24]);
        write(&mut d, 0, &[0x20]); c.cycle.store(13_000_000, Relaxed); assert_eq!(read(&mut d, 3, 1), [1]);
        write(&mut d, 0, &[0]); c.cycle.store(13_499_999, Relaxed); assert_eq!(read(&mut d, 3, 1), [1]);
        c.cycle.store(13_500_000, Relaxed); assert_eq!(read(&mut d, 3, 1), [2]);
        write(&mut d, 0, &[8]); assert_eq!(read(&mut d, 5, 1), [0x12]);
        write(&mut d, 0, &[0x58]); assert_eq!(read(&mut d, 3, 1), [0x82]);
        assert!(!d.set_epoch(0)); assert!(d.set_epoch(1_704_067_200)); assert_eq!(read(&mut d, 3, 7), [0,0,0,1,1,1,0x24]);
    }
    #[test]
    fn pcf8523_weekday_survives_stop_and_reset() {
        for control in [0x20, 0x58] {
            for (hour, elapsed, weekday, day) in [(0x12, 13 * 3600, 4, 0x29), (0, 23 * 3600, 3, 0x28)] {
                let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c.clone(), 1);
                write(&mut d, 3, &[0, 0, hour, 0x28, 3, 2, 0x24]);
                c.cycle.store(elapsed, Relaxed);
                assert_eq!(read(&mut d, 6, 2), [day, weekday]);
                write(&mut d, 0, &[control]);
                assert_eq!(read(&mut d, 6, 2), [day, weekday]);
            }
        }
    }
    #[test]
    fn pcf8523_masks_reset_and_12_hour_pm() {
        let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c, 1);
        assert_eq!(read(&mut d, 10, 4), [0x80; 4]);
        assert_eq!(read(&mut d, 16, 3), [7, 0, 7]);
        write(&mut d, 1, &[0xff, 0xff]); assert_eq!(read(&mut d, 1, 2), [7, 0xe3]);
        write(&mut d, 10, &[0xff; 10]);
        assert_eq!(read(&mut d, 10, 10), [0xff, 0xbf, 0xbf, 0x87, 0xff, 0xff, 7, 0xff, 0x77, 0xff]);
        write(&mut d, 0, &[0x50]); assert_eq!(read(&mut d, 0, 1), [0]);
        write(&mut d, 0, &[8]); write(&mut d, 3, &[0, 0, 0x21, 1, 6, 1, 0]);
        assert_eq!(read(&mut d, 5, 1), [0x21]);
        write(&mut d, 0, &[0]); assert_eq!(read(&mut d, 5, 1), [0x13]);
        write(&mut d, 0, &[0x58]);
        assert_eq!(read(&mut d, 10, 4), [0xff, 0xbf, 0xbf, 0x87]);
        assert_eq!(read(&mut d, 16, 3), [7, 0xff, 7]);
    }
    #[test]
    fn pcf8523_weekday_7_is_0() {
        let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c.clone(), 1);
        write(&mut d, 3, &[0x59, 0x59, 0x23, 0x29, 7, 0x09, 0x24]); assert_eq!(read(&mut d, 3, 7), [0x59, 0x59, 0x23, 0x29, 0, 0x09, 0x24]);
        c.cycle.store(1, Relaxed); assert_eq!(read(&mut d, 3, 7), [0, 0, 0, 0x30, 1, 0x09, 0x24]);
    }
    #[test]
    fn pcf8523_pointer_and_invalid_date() {
        let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c, 1);
        write(&mut d, 3, &[0,0,0,0x31,0,2,0x24]); assert_eq!(read(&mut d, 3, 1), [0x80]);
        write(&mut d, 0, &[8]); write(&mut d, 19, &[0x42]); assert_eq!(read(&mut d, 19, 2), [0x42, 8]);
    }
}
