//! MAX30100 pulse oximeter on I2C, Maxim datasheet 19-7065 Rev 0, register map and FIFO.
//! Optical inputs are idealized left-justified ADC counts at 50 mA, not a physiological model.
use std::sync::{Arc, atomic::Ordering::Relaxed};
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

const RATES: [u64; 8] = [50, 100, 167, 200, 400, 600, 800, 1000];
const CURRENT: [f64; 16] = [0., 4.4, 7.6, 11., 14.2, 17.4, 20.8, 24., 27.1, 30.6, 33.8, 37., 40.2, 43.6, 46.8, 50.];

/// MAX30100 register file and 16-sample FIFO, driven by the guest cycle clock.
pub struct Max30100 {
    regs: [u8; 256], fifo: [[u8; 4]; 16], full: bool, pos: usize,
    ptr: u8, address_next: bool, clock: Arc<ImuMotion>, hz: u64, next: Option<u64>,
    temp_at: Option<u64>, reset_at: Option<u64>, ir: f64, red: f64, temperature: f64,
}
impl Max30100 {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 256], fifo: [[0; 4]; 16], full: false, pos: 0,
            ptr: 0, address_next: true, clock, hz: hz.max(1), next: None, temp_at: None,
            reset_at: None, ir: 30000., red: 20000., temperature: 25. };
        d.reset(false); d.regs[0] = 1; d
    }
    fn reset(&mut self, keep_temp: bool) {
        let temp = [self.regs[0x16], self.regs[0x17]];
        self.regs = [0; 256]; self.regs[0xfe] = 1; self.regs[0xff] = 0x11;
        if keep_temp { self.regs[0x16] = temp[0]; self.regs[0x17] = temp[1]; }
        self.fifo = [[0; 4]; 16]; self.full = false; self.pos = 0; self.next = None; self.temp_at = None;
    }
    /// Stage optical counts and die temperature; non-finite inputs leave the corresponding value unchanged.
    pub fn set_reading(&mut self, ir: f64, red: f64, temperature: f64) {
        self.sync();
        if ir.is_finite() { self.ir = ir.clamp(0., 65535.); }
        if red.is_finite() { self.red = red.clamp(0., 65535.); }
        if temperature.is_finite() { self.temperature = temperature.clamp(-40., 85.); }
    }
    fn active(&self) -> bool { self.regs[6] & 0xc0 == 0 && matches!(self.regs[6] & 7, 2 | 3) }
    // Datasheet Tables 8 and 9: illegal pulse width/rate combinations select the highest allowed rate.
    fn configure(&mut self) {
        let pw = (self.regs[7] & 3) as usize;
        let max = if self.regs[6] & 7 == 3 { [7, 4, 3, 1][pw] } else { [7, 7, 3, 1][pw] };
        self.regs[7] = (self.regs[7] & !0x1c) | (((self.regs[7] >> 2) & 7).min(max) << 2);
        self.next = self.active().then(|| self.clock.cycle.load(Relaxed).saturating_add(self.period()));
    }
    fn period(&self) -> u64 { self.hz.div_ceil(RATES[((self.regs[7] >> 2) & 7) as usize]).max(1) }
    fn raw(&self, input: f64, pa: u8) -> u16 {
        let shift = 3 - (self.regs[7] & 3);
        ((input * CURRENT[pa as usize] / 50.).floor().clamp(0., 65535.) as u16) >> shift << shift
    }
    fn sample(&mut self) {
        let spo2 = self.regs[6] & 7 == 3;
        self.regs[0] |= if spo2 { 0x30 } else { 0x20 };
        if self.full { self.regs[3] = self.regs[3].saturating_add(1).min(15); return; }
        let ir = self.raw(self.ir, self.regs[9] & 15).to_be_bytes();
        let red = if spo2 { self.raw(self.red, self.regs[9] >> 4) } else { 0 }.to_be_bytes();
        self.fifo[self.regs[2] as usize] = [ir[0], ir[1], red[0], red[1]];
        self.regs[2] = (self.regs[2] + 1) & 15;
        self.full = self.regs[2] == self.regs[4];
        if self.full || self.regs[2].wrapping_sub(self.regs[4]) & 15 == 15 { self.regs[0] |= 0x80; }
    }
    fn sync(&mut self) {
        let now = self.clock.cycle.load(Relaxed);
        if self.reset_at.is_some_and(|at| now >= at) { self.reset_at = None; self.regs[6] &= !0x40; }
        if self.temp_at.is_some_and(|at| now >= at) {
            let t = (self.temperature * 16.).round() as i16;
            self.regs[0x16] = t.div_euclid(16) as i8 as u8; self.regs[0x17] = t.rem_euclid(16) as u8;
            self.regs[6] &= !8; self.regs[0] |= 0x40; self.temp_at = None;
        }
        if let Some(next) = self.next {
            if now >= next {
                let period = self.period(); let count = (now - next) / period + 1;
                // At most 16 accepted samples and 15 overflow increments can change state.
                for _ in 0..count.min(31) { self.sample(); }
                self.next = Some(next.saturating_add(count.saturating_mul(period)));
            }
        }
    }
    fn ticks(&self, us: u64) -> u64 { self.hz.saturating_mul(us).div_ceil(1_000_000).max(1) }
    fn write_reg(&mut self, reg: u8, value: u8) {
        let now = self.clock.cycle.load(Relaxed);
        match reg {
            0x01 => self.regs[1] = value & 0xf0,
            0x02 | 0x04 => { self.regs[reg as usize] = value & 15; self.full = false; self.pos = 0; }
            0x03 => self.regs[3] = value & 15,
            0x06 if value & 0x40 != 0 => {
                self.reset(value & 8 != 0); self.regs[6] = 0x40;
                // Reset latency is unspecified; use a nominal 1 ms.
                self.reset_at = Some(now.saturating_add(self.ticks(1000)));
            }
            0x06 => {
                let pending = self.regs[6] & 8;
                self.regs[6] = (value & 0x8f) | pending;
                if value & 0x80 != 0 { self.regs[0] = 0; self.regs[6] &= !8; self.temp_at = None; }
                if self.regs[6] & 8 != 0 && self.temp_at.is_none() && self.active() {
                    self.temp_at = Some(now.saturating_add(self.ticks(29_000)));
                }
                self.configure();
            }
            0x07 => { self.regs[7] = value & 0x5f; self.configure(); }
            0x09 => self.regs[9] = value,
            0x16 => self.regs[0x16] = value,
            0x17 => self.regs[0x17] = value & 15,
            _ => {}
        }
    }
}
impl I2cDevice for Max30100 {
    fn start(&mut self, read: bool) -> bool {
        self.sync(); if !read { self.address_next = true; } else { self.pos = 0; } true
    }
    fn write(&mut self, byte: u8) -> bool {
        self.sync();
        if self.address_next { self.ptr = byte; self.address_next = false; }
        else { self.write_reg(self.ptr, byte); self.ptr = self.ptr.wrapping_add(1); }
        true
    }
    fn read(&mut self) -> u8 {
        self.sync(); let reg = self.ptr;
        let value = if reg == 5 {
            let v = self.fifo[self.regs[4] as usize][self.pos]; self.pos += 1;
            if self.pos == 4 { self.pos = 0; if self.full || self.regs[2] != self.regs[4] {
                self.regs[4] = (self.regs[4] + 1) & 15; self.regs[3] = 0; self.full = false;
            }} v
        } else { self.regs[reg as usize] };
        match reg { 0 | 5 => self.regs[0] = 0, 0x16 | 0x17 => self.regs[0] &= !0x40, _ => {} }
        if reg != 5 && reg != 0xff { self.ptr = self.ptr.wrapping_add(1); }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Max30100, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); }
    fn read(d: &mut Max30100, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); (0..n).map(|_| d.read()).collect() }
    fn device() -> (Arc<ImuMotion>, Max30100) { let c = Arc::new(ImuMotion::default()); let d = Max30100::new(c.clone(), 1_000_000); (c, d) }
    // oxullo MAX30100lib 1.2.1 initialization sequence and FIFO read.
    #[test]
    fn max30100_arduino_fifo_and_resolution() {
        let (c, mut d) = device();
        assert_eq!(read(&mut d, 0xff, 1), [0x11]); assert_eq!(read(&mut d, 0, 1), [1]);
        write(&mut d, 6, 3); write(&mut d, 7, 3); write(&mut d, 7, 7); write(&mut d, 9, 0xff); write(&mut d, 7, 0x47);
        c.cycle.store(10_000, Relaxed); assert_eq!(read(&mut d, 0, 1), [0x30]);
        assert_eq!(read(&mut d, 2, 3), [1, 0, 0]); assert_eq!(read(&mut d, 5, 4), [0x75, 0x30, 0x4e, 0x20]);
        write(&mut d, 7, 0x5d); assert_eq!(read(&mut d, 7, 1), [0x51]);
        write(&mut d, 7, 0); d.set_reading(30007., 20000., 25.); c.cycle.store(30_000, Relaxed);
        assert_eq!(read(&mut d, 5, 4), [0x75, 0x30, 0x4e, 0x20]);
    }
    #[test]
    fn max30100_overflow_shutdown_and_clamping() {
        let (c, mut d) = device(); write(&mut d, 6, 2); write(&mut d, 7, 7); write(&mut d, 9, 0xff);
        c.cycle.store(150_000, Relaxed); assert_eq!(read(&mut d, 0, 1), [0xa1]);
        c.cycle.store(1_000_000, Relaxed); assert_eq!(read(&mut d, 2, 3), [0, 15, 0]);
        assert_eq!(read(&mut d, 5, 4), [0x75, 0x30, 0, 0]); assert_eq!(read(&mut d, 3, 1), [0]);
        write(&mut d, 6, 0x82); c.cycle.store(u64::MAX - 100, Relaxed); assert_eq!(read(&mut d, 2, 1), [0]);
        d.set_reading(1e9, -1., 1e9); assert_eq!((d.ir, d.red, d.temperature), (65535., 0., 85.));
        write(&mut d, 2, 255); write(&mut d, 4, 255); assert_eq!(read(&mut d, 2, 3), [15, 0, 15]);
    }
    #[test]
    fn max30100_rate_pointer_shutdown_and_temperature_boundaries() {
        let (c, mut d) = device();
        assert_eq!(read(&mut d, 0xfe, 3), [1, 0x11, 0x11]);
        write(&mut d, 6, 2); write(&mut d, 7, 0x1d);
        assert_eq!(read(&mut d, 7, 1), [0x1d]); // HR: 1000 Hz, 400 us
        write(&mut d, 6, 3); assert_eq!(read(&mut d, 7, 1), [0x11]); // SpO2: 400 Hz
        write(&mut d, 6, 2); let _ = read(&mut d, 0, 1);
        c.cycle.store(3_000, Relaxed); // HR_RDY has arrived
        write(&mut d, 6, 0x82); assert_eq!(read(&mut d, 0, 1), [0]);
        write(&mut d, 6, 0x0a); let _ = read(&mut d, 0, 1);
        c.cycle.store(31_000, Relaxed);
        assert_eq!(read(&mut d, 0, 1)[0] & 0x40, 0);
        c.cycle.store(32_000, Relaxed);
        assert_ne!(read(&mut d, 0, 1)[0] & 0x40, 0);
        write(&mut d, 6, 0x0a);
        c.cycle.store(61_000, Relaxed);
        let _ = read(&mut d, 0x17, 1);
        assert_eq!(read(&mut d, 0, 1)[0] & 0x40, 0);
    }
    #[test]
    fn max30100_temperature_and_reset() {
        let (c, mut d) = device(); d.set_reading(1., 1., -12.3125); write(&mut d, 6, 0x0a);
        c.cycle.store(29_000, Relaxed); assert_eq!(read(&mut d, 0x16, 2), [243, 11]);
        write(&mut d, 6, 0x48); assert_eq!(read(&mut d, 6, 1), [0x40]);
        c.cycle.store(30_000, Relaxed); assert_eq!(read(&mut d, 6, 1), [0]);
        assert_eq!(read(&mut d, 0x16, 2), [243, 11]); assert_eq!(read(&mut d, 0xfe, 2), [1, 0x11]);
        write(&mut d, 0xff, 0); assert_eq!(read(&mut d, 0xff, 1), [0x11]);
    }
}
