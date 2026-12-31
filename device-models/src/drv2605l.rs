//! TI DRV2605L haptic driver, SLOS854D §§8.5–8.6.
use esp_periph::i2c::I2cDevice;
use std::sync::{Arc, atomic::Ordering};
use super::imu_motion::ImuMotion;

pub const DRV2605L_ADDRESS: u8 = 0x5a;
const DEFAULTS: [u8; 35] = [
    0xe0, 0x40, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0x19, 0xff, 0x19, 0xff,
    0x3e, 0x8c, 0x0c, 0x6c, 0x36, 0x93, 0xf5, 0xa0, 0x20, 0x80, 0x33, 0, 0,
];

pub struct Drv2605l {
    regs: [u8; 35], ptr: u8, selecting: bool,
    clock: Arc<ImuMotion>, hz: u64, deadline: Option<u64>, calibrating: bool,
}
impl Drv2605l {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        Self { regs: DEFAULTS, ptr: 0, selecting: true, clock, hz, deadline: None, calibrating: false }
    }
    fn now(&self) -> u64 { self.clock.cycle.load(Ordering::Relaxed) }
    fn sync(&mut self) {
        if self.deadline.is_some_and(|end| self.now() >= end) {
            self.deadline = None; self.regs[0x0c] = 0;
            if self.calibrating {
                let (comp, bemf) = if self.regs[0x1a] & 0x80 != 0 { (9, 0x76) } else { (0x0d, 0x8e) };
                self.regs[0x18] = comp; self.regs[0x19] = bemf;
                self.regs[0x1a] = (self.regs[0x1a] & !3) | 2;
                self.calibrating = false;
            }
        }
    }
    fn cancel(&mut self) { self.deadline = None; self.calibrating = false; self.regs[0x0c] = 0; }
    fn go(&mut self) {
        if self.regs[1] & 0x40 != 0 || self.deadline.is_some() { return; }
        let mode = self.regs[1] & 7;
        let ms: u64 = match mode {
            0..=2 => {
                let mut duration = 0u64;
                for &slot in &self.regs[4..12] {
                    if slot & 0x80 != 0 { duration += u64::from(slot & 0x7f) * 10; }
                    else if slot == 0 { break; }
                    else if self.regs[3] & 7 != 0 { duration += 60; }
                }
                duration
            }
            6 => 50,
            7 => [250, 350, 600, 1100][usize::from((self.regs[0x1e] >> 4) & 3)],
            _ => return,
        };
        if ms == 0 { return; }
        self.calibrating = mode == 7; self.regs[0x0c] = 1;
        let ticks = (u128::from(self.hz) * u128::from(ms)).div_ceil(1000).min(u128::from(u64::MAX)) as u64;
        self.deadline = Some(self.now().saturating_add(ticks.max(1)));
    }
    fn write_register(&mut self, value: u8) {
        self.sync();
        match self.ptr {
            0x01 if value & 0x80 != 0 => { self.regs = DEFAULTS; self.cancel(); }
            0x01 => { self.regs[1] = value & 0x47; if value & 0x40 != 0 { self.cancel(); } }
            0x03 => self.regs[3] = value & 0x17,
            0x0c if value & 1 == 0 => self.cancel(),
            0x0c => self.go(),
            0x1e => self.regs[0x1e] = value & 0xf1 | self.regs[0x1e] & 4,
            r @ (0x02..=0x1d | 0x1f..=0x20) => self.regs[usize::from(r)] = value,
            _ => (),
        }
    }
}
impl I2cDevice for Drv2605l {
    fn start(&mut self, read: bool) -> bool { if !read { self.selecting = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.selecting { self.ptr = b; self.selecting = false; }
        else { self.write_register(b); self.ptr = self.ptr.wrapping_add(1); }
        true
    }
    fn read(&mut self) -> u8 {
        self.sync(); let v = self.regs.get(usize::from(self.ptr)).copied().unwrap_or(0);
        self.ptr = self.ptr.wrapping_add(1); v
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Drv2605l, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); }
    fn read(d: &mut Drv2605l, r: u8) -> u8 { d.start(false); d.write(r); d.start(true); d.read() }
    #[test]
    fn drv2605l_registers_and_reset() {
        let mut d = Drv2605l::new(Arc::new(ImuMotion::default()), 1000);
        assert_eq!(d.address(0x5b), 0x5b); assert_eq!(read(&mut d, 0), 0xe0); assert_eq!(read(&mut d, 1), 0x40);
        write(&mut d, 0, 0); assert_eq!(read(&mut d, 0), 0xe0);
        write(&mut d, 3, 0xff); assert_eq!(read(&mut d, 3), 0x17);
        write(&mut d, 2, 0x88); assert_eq!(read(&mut d, 2), 0x88);
        write(&mut d, 0x1e, 0xff); assert_eq!(read(&mut d, 0x1e), 0xf1);
        write(&mut d, 1, 0x80); assert_eq!(read(&mut d, 2), 0); assert_eq!(read(&mut d, 1), 0x40);
        assert_eq!(read(&mut d, 0xff), 0);
    }
    #[test]
    fn drv2605l_playback_and_cancel() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Drv2605l::new(clock.clone(), 1000);
        write(&mut d, 0x0c, 1); assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 1, 0); write(&mut d, 4, 1); write(&mut d, 5, 0x85); write(&mut d, 6, 2);
        write(&mut d, 0x0c, 1); clock.cycle.store(169, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 1);
        clock.cycle.store(170, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 0x0c, 1); write(&mut d, 0x0c, 0); assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 0x0c, 1); write(&mut d, 1, 0x40); assert_eq!(read(&mut d, 0x0c), 0);
    }
    #[test]
    fn drv2605l_edge_cases_and_burst() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Drv2605l::new(clock.clone(), 1000);
        write(&mut d, 1, 0x3f); assert_eq!(read(&mut d, 1), 7);
        for r in [0x21, 0x22] { write(&mut d, r, 0xff); assert_eq!(read(&mut d, r), 0); }
        d.start(false); for b in [4, 1, 0x82, 2] { d.write(b); }
        d.start(false); d.write(4); d.start(true);
        assert_eq!([d.read(), d.read(), d.read()], [1, 0x82, 2]);
        write(&mut d, 1, 0); write(&mut d, 3, 0); write(&mut d, 5, 0); write(&mut d, 0x0c, 1);
        assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 3, 1); write(&mut d, 0x0c, 1);
        clock.cycle.store(30, Ordering::Relaxed); write(&mut d, 0x0c, 1);
        clock.cycle.store(59, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 1);
        clock.cycle.store(60, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 1, 6); write(&mut d, 0x0c, 1);
        clock.cycle.store(109, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 1);
        clock.cycle.store(110, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 0);
        write(&mut d, 1, 7); write(&mut d, 0x1a, 0x34); write(&mut d, 0x1e, 0); write(&mut d, 0x0c, 1);
        clock.cycle.store(360, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 0);
        assert_eq!(read(&mut d, 0x18), 0x0d); assert_eq!(read(&mut d, 0x19), 0x8e);
    }
    #[test]
    fn drv2605l_calibration_ranges() {
        for (setting, ms) in [(0, 250), (1, 350), (2, 600), (3, 1100)] {
            let clock = Arc::new(ImuMotion::default()); let mut d = Drv2605l::new(clock.clone(), 1000);
            write(&mut d, 1, 7); write(&mut d, 0x1a, 0xb4); write(&mut d, 0x1e, setting << 4); write(&mut d, 0x0c, 1);
            clock.cycle.store(ms - 1, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 1); assert_eq!(read(&mut d, 0x18), 0x0c);
            clock.cycle.store(ms, Ordering::Relaxed); assert_eq!(read(&mut d, 0x0c), 0);
            assert_eq!(read(&mut d, 0x18), 9); assert_eq!(read(&mut d, 0x19), 0x76); assert_eq!(read(&mut d, 0x1a), 0xb6);
        }
    }
}
