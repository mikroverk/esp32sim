//! NXP PCF8523 RTC, datasheet Rev. 7 §§8.1–8.7, 8.10 and 8.11.
use std::sync::{Arc, atomic::Ordering::Relaxed};
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

pub const PCF8523_ADDRESS: u8 = 0x68;
const EPOCH: u64 = 946_684_800;
const SPAN: u64 = 3_155_760_000; // 2000 through 2099
fn bcd(n: u32) -> u8 { ((n / 10) * 16 + n % 10) as u8 }
fn decimal(v: u8) -> Option<u32> {
    let (a, b) = (v >> 4, v & 15);
    (a < 10 && b < 10).then_some(u32::from(a) * 10 + u32::from(b))
}
fn days_in(y: u32, m: u32) -> u32 {
    [31, if y.is_multiple_of(4) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m as usize - 1]
}
fn date(seconds: u64) -> [u8; 7] {
    let mut days = (seconds - EPOCH) / 86400;
    let mut y = 2000;
    while days >= if y % 4 == 0 { 366 } else { 365 } { days -= if y % 4 == 0 { 366 } else { 365 }; y += 1; }
    let mut m = 1;
    while days >= u64::from(days_in(y, m)) { days -= u64::from(days_in(y, m)); m += 1; }
    [bcd((seconds % 60) as u32), bcd((seconds / 60 % 60) as u32), bcd((seconds / 3600 % 24) as u32),
     bcd(days as u32 + 1), ((seconds / 86400 + 4) % 7) as u8, bcd(m), bcd(y - 2000)]
}
fn epoch(r: &[u8; 7], mode12: bool) -> Option<u64> {
    let sec = decimal(r[0] & 0x7f)?; let min = decimal(r[1] & 0x7f)?;
    let hour = if mode12 { let h = decimal(r[2] & 0x1f)?; if !(1..=12).contains(&h) { return None; } h % 12 + if r[2] & 0x20 != 0 { 12 } else { 0 } } else { decimal(r[2] & 0x3f)? };
    let day = decimal(r[3] & 0x3f)?; let month = decimal(r[5] & 0x1f)?; let year = 2000 + decimal(r[6])?;
    if sec > 59 || min > 59 || hour > 23 || !(1..=12).contains(&month) || day == 0 || day > days_in(year, month) { return None; }
    let mut days = 0u64;
    for y in 2000..year { days += if y % 4 == 0 { 366 } else { 365 }; }
    for m in 1..month { days += u64::from(days_in(year, m)); }
    Some(EPOCH + (days + u64::from(day - 1)) * 86400 + u64::from(hour * 3600 + min * 60 + sec))
}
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
        self.epoch = seconds; self.anchor = self.now(); self.weekday = date(seconds)[4]; self.regs[3] &= 0x7f; self.sync(); true
    }
    fn sync(&mut self) {
        let current = self.current(); let d = date(current); let h = (current / 3600 % 24) as u32;
        let hour = if self.regs[0] & 8 != 0 { (if h >= 12 { 0x20 } else { 0 }) | bcd(if h.is_multiple_of(12) { 12 } else { h % 12 }) } else { d[2] };
        let os = self.regs[3] & 0x80; let weekday = self.weekday_now();
        self.regs[3..10].copy_from_slice(&[d[0] | os, d[1], hour, d[3], weekday, d[5], d[6]]);
    }
    fn commit(&mut self) {
        if let Some(p) = self.pending.take() {
            if let Some(seconds) = epoch(&p, self.regs[0] & 8 != 0) {
                self.epoch = seconds; self.weekday = p[4] % 7; self.anchor = self.now(); self.regs[3] = p[0] & 0x80; self.sync();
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
    fn pcf8523_pointer_and_invalid_date() {
        let c = Arc::new(ImuMotion::default()); let mut d = Pcf8523::new(c, 1);
        write(&mut d, 3, &[0,0,0,0x31,0,2,0x24]); assert_eq!(read(&mut d, 3, 1), [0x80]);
        write(&mut d, 0, &[8]); write(&mut d, 19, &[0x42]); assert_eq!(read(&mut d, 19, 2), [0x42, 8]);
    }
}
