//! MAX30102 optical sensor on I2C, Maxim 19-7740 Rev 1 (10/18), register map pp. 11–21.
//! FIFO timing is guest-clock based; optical coupling is an ideal linear approximation.
//! Averaging across changing inputs is not modelled. The die temperature always reads 25 °C
//! (TINT 25, TFRAC 0), 29 ms after TEMP_EN.
use std::sync::{Arc, atomic::Ordering::Relaxed};
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

const RATES: [u64; 8] = [50, 100, 200, 400, 800, 1000, 1600, 3200];

/// MAX30102 with a guest-time FIFO and host-supplied red/IR photodiode current in nA.
pub struct Max30102 {
    regs: [u8; 256], fifo: [[u8; 12]; 32], lens: [usize; 32], latch: [u8; 12], latch_len: usize, full: bool, pos: usize,
    ptr: u8, address_next: bool, clock: Arc<ImuMotion>, hz: u64, next: Option<u64>, temp_next: Option<u64>,
    red: f64, ir: f64,
}
impl Max30102 {
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut d = Self { regs: [0; 256], fifo: [[0; 12]; 32], lens: [0; 32], latch: [0; 12], latch_len: 0, full: false, pos: 0, ptr: 0, address_next: true, clock, hz: hz.max(1), next: None, temp_next: None, red: 1000.0, ir: 2000.0 };
        d.reset(); d.regs[0] = 1; d
    }
    fn reset(&mut self) {
        self.regs = [0; 256]; self.regs[0xfe] = 1; self.regs[0xff] = 0x15;
        self.fifo = [[0; 12]; 32]; self.lens = [0; 32]; self.latch_len = 0; self.full = false; self.pos = 0; self.next = None; self.temp_next = None;
    }
    fn active(&self) -> bool { self.regs[9] & 0x80 == 0 && matches!(self.regs[9] & 7, 2 | 3 | 7) && (self.regs[9] & 7 != 7 || self.regs[0x11] & 3 != 0) }
    fn period(&self) -> u64 {
        let rate = RATES[((self.regs[0x0a] >> 2) & 7) as usize];
        let avg = 1u64 << ((self.regs[8] >> 5).min(5));
        (self.hz.saturating_mul(avg) / rate).max(1)
    }
    fn schedule(&mut self) {
        // Rev 1 tables 11–12: unsupported pulse-width/rate combinations fall back.
        let pw = (self.regs[10] & 3) as usize;
        let max_rate = match self.regs[9] & 7 { 2 => [7, 6, 6, 5][pw], 3 => [6, 5, 4, 3][pw], _ => 7 };
        let requested = (self.regs[10] >> 2) & 7;
        self.regs[10] = (self.regs[10] & !0x1c) | (requested.min(max_rate) << 2);
        self.next = self.active().then(|| self.clock.cycle.load(Relaxed).saturating_add(self.period()));
    }
    /// Set ideal reflected current at full LED current; finite values are clamped to 0..16384 nA.
    pub fn set_input(&mut self, red_na: f64, ir_na: f64) {
        if !red_na.is_finite() || !ir_na.is_finite() { return; }
        self.sync(); self.red = red_na.clamp(0.0, 16384.0); self.ir = ir_na.clamp(0.0, 16384.0);
    }
    fn raw(&self, input: f64, led: u8) -> u32 {
        let range = (2048u32 << ((self.regs[0x0a] >> 5) & 3)) as f64;
        let shift = 3 - (self.regs[0x0a] & 3);
        let levels = 1u32 << (18 - shift);
        ((input * f64::from(led) / 255.0 / range * f64::from(levels)).floor().clamp(0.0, f64::from(levels - 1)) as u32) << shift
    }
    fn sample(&mut self) {
        if self.full && self.regs[8] & 0x10 == 0 {
            self.regs[5] = self.regs[5].saturating_add(1).min(31); return;
        }
        let red = self.raw(self.red, self.regs[0x0c]).to_be_bytes();
        let ir = self.raw(self.ir, self.regs[0x0d]).to_be_bytes();
        let wr = self.regs[4] as usize;
        let slots = match self.regs[9] & 7 {
            2 => [1, 0, 0, 0], 3 => [1, 2, 0, 0],
            _ => [self.regs[0x11] & 7, (self.regs[0x11] >> 4) & 7, self.regs[0x12] & 7, (self.regs[0x12] >> 4) & 7],
        };
        let mut len = 0;
        for slot in slots {
            let bytes = match slot { 1 => &red, 2 => &ir, _ => break };
            self.fifo[wr][len..len + 3].copy_from_slice(&bytes[1..]); len += 3;
        }
        if len == 0 { return; }
        self.lens[wr] = len;
        if self.full { self.regs[6] = (self.regs[6] + 1) & 31; self.regs[5] = self.regs[5].saturating_add(1).min(31); }
        self.regs[4] = (self.regs[4] + 1) & 31; self.full = self.regs[4] == self.regs[6];
        let count = if self.full { 32 } else { self.regs[4].wrapping_sub(self.regs[6]) & 31 };
        self.regs[0] |= 0x40; if count >= 32 - (self.regs[8] & 15) { self.regs[0] |= 0x80; }
    }
    fn sync(&mut self) {
        let now = self.clock.cycle.load(Relaxed);
        // 19-7740 Rev 1, Electrical Characteristics: 29 ms temperature acquisition.
        if self.temp_next.is_some_and(|t| now >= t) { self.temp_next = None; self.regs[0x21] = 0; self.regs[0x1f] = 25; self.regs[0x20] = 0; self.regs[1] |= 2; }
        let Some(next) = self.next else { return };
        if now < next { return; }
        let period = self.period(); let count = (now - next) / period + 1;
        // Bounded work even when the guest clock jumps by hours.
        for _ in 0..count.min(64) { self.sample(); }
        if count > 64 { self.regs[5] = 31; }
        self.next = Some(next.saturating_add(count.saturating_mul(period)));
    }
}
impl I2cDevice for Max30102 {
    fn start(&mut self, read: bool) -> bool {
        self.sync(); if read { self.pos = 0; } else { self.address_next = true; } true
    }
    fn write(&mut self, value: u8) -> bool {
        if self.address_next { self.ptr = value; self.address_next = false; return true; }
        self.sync();
        match self.ptr {
            0x02 => self.regs[2] = value & 0xf0,
            0x03 => self.regs[3] = value & 2,
            0x04 | 0x06 => { self.regs[self.ptr as usize] = value & 31; self.full = false; self.pos = 0; }
            0x05 => self.regs[5] = value & 31,
            0x08 => { self.regs[8] = value; self.schedule(); }
            0x09 if value & 0x40 != 0 => self.reset(),
            // Shutdown drops a pending die-temperature conversion and clears TEMP_EN, and TEMP_EN is
            // ignored while shut down (below). The datasheet says only that registers keep their values
            // in power-save mode, not what a conversion does there: this is a modelling choice.
            0x09 => { self.regs[9] = value & 0x87; if value & 0x80 != 0 { self.regs[0] = 0; self.regs[1] = 0; self.temp_next = None; self.regs[0x21] = 0; } self.schedule(); }
            0x0a => { self.regs[10] = value & 0x7f; self.schedule(); }
            0x0c | 0x0d => self.regs[self.ptr as usize] = value,
            0x11 | 0x12 => { self.regs[self.ptr as usize] = value & 0x77; self.schedule(); }
            0x21 if value & 1 != 0 && self.regs[9] & 0x80 == 0 => {
                self.regs[0x21] = 1;
                let cycles = (u128::from(self.hz) * 29).div_ceil(1000).min(u128::from(u64::MAX)) as u64;
                self.temp_next = Some(self.clock.cycle.load(Relaxed).saturating_add(cycles));
            }
            _ => (),
        }
        self.ptr = self.ptr.wrapping_add(1); true
    }
    fn read(&mut self) -> u8 {
        self.sync();
        if self.ptr == 7 {
            self.regs[0] = 0;
            if self.pos == 0 {
                if !self.full && self.regs[4] == self.regs[6] { return 0; }
                let rd = self.regs[6] as usize;
                self.latch = self.fifo[rd]; self.latch_len = self.lens[rd];
                if self.latch_len == 0 { return 0; }
                // Rev 1 p. 15: the read pointer advances on the first byte.
                self.regs[6] = (self.regs[6] + 1) & 31; self.full = false; self.regs[5] = 0;
            }
            let v = self.latch[self.pos]; self.pos += 1;
            if self.pos >= self.latch_len { self.pos = 0; }
            v
        } else {
            let reg = self.ptr; let value = self.regs[reg as usize];
            if reg == 0 || reg == 1 { self.regs[reg as usize] = 0; }
            if reg == 0x20 { self.regs[1] &= !2; }
            if reg != 0xff { self.ptr += 1; } value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Max30102, r: u8, v: u8) { d.start(false); d.write(r); d.write(v); }
    fn read(d: &mut Max30102, r: u8, n: usize) -> Vec<u8> { d.start(false); d.write(r); d.start(true); (0..n).map(|_| d.read()).collect() }
    #[test]
    fn max30102_temperature_shutdown_and_address_end() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock.clone(), 1_000_000);
        write(&mut d, 0x21, 1); clock.cycle.store(28_999, Relaxed); assert_eq!(read(&mut d, 1, 1), [0]);
        clock.cycle.store(29_000, Relaxed); assert_eq!(read(&mut d, 1, 1), [2]); assert_eq!(read(&mut d, 1, 1), [0]);
        assert_eq!(read(&mut d, 0x1f, 3), [25, 0, 0]);
        write(&mut d, 0x21, 1); clock.cycle.store(58_000, Relaxed); assert_eq!(read(&mut d, 0x20, 1), [0]); assert_eq!(read(&mut d, 1, 1), [0]);
        write(&mut d, 9, 3); clock.cycle.store(78_000, Relaxed); write(&mut d, 9, 0x83);
        assert_eq!(read(&mut d, 9, 1), [0x83]); assert_eq!(read(&mut d, 0, 2), [0, 0]);
        let count = read(&mut d, 4, 1); clock.cycle.store(200_000, Relaxed); assert_eq!(read(&mut d, 4, 1), count);
        assert_eq!(read(&mut d, 0xfe, 3), [1, 0x15, 0x15]);
    }
    #[test]
    fn max30102_threshold_average_status_and_long_jump() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0, 1), [1]);
        write(&mut d, 8, 0x2f); write(&mut d, 9, 2);
        clock.cycle.store(40_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [1]); assert_eq!(read(&mut d, 0, 1), [0x40]); assert_eq!(read(&mut d, 0, 1), [0]);
        clock.cycle.store(640_000, Relaxed); assert_eq!(read(&mut d, 4, 1), [16]); assert_eq!(read(&mut d, 0, 1), [0x40]);
        clock.cycle.store(680_000, Relaxed); assert_eq!(read(&mut d, 0, 1), [0xc0]);
        clock.cycle.store(5_000_000, Relaxed); assert_eq!(read(&mut d, 5, 1), [31]);
    }
    #[test]
    fn max30102_adc_ranges_resolution_and_hr_rate() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock, 1_000_000);
        d.set_input(1000.0, 2000.0); write(&mut d, 12, 255);
        for range in 0..4 {
            write(&mut d, 10, (range << 5) | 3);
            assert_eq!(d.raw(1000.0, 255), 128_000 >> range);
        }
        write(&mut d, 10, 0x60); let value = d.raw(1000.1, 255); assert_eq!(value, 16_000); assert_eq!(value & 7, 0);
        write(&mut d, 9, 2); write(&mut d, 10, 0x1f); assert_eq!(read(&mut d, 10, 1), [0x17]);
    }
    #[test]
    fn max30102_sparkfun_fifo_and_reset() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock.clone(), 1_000_000);
        assert_eq!(read(&mut d, 0xff, 1), [0x15]);
        for (r, v) in [(8, 0), (10, 0x27), (12, 255), (13, 255), (9, 3)] { write(&mut d, r, v); }
        clock.cycle.store(10_000, Relaxed); assert_eq!(read(&mut d, 4, 3), [1, 0, 0]);
        assert_eq!(read(&mut d, 7, 6), [0, 250, 0, 1, 244, 0]);
        assert_eq!(read(&mut d, 6, 1), [1]); write(&mut d, 9, 0x40);
        assert_eq!(read(&mut d, 4, 1), [0]); assert_eq!(read(&mut d, 0xff, 1), [0x15]);
    }
    #[test]
    fn max30102_multi_led_and_rate_limit() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock.clone(), 1_000_000);
        for (r, v) in [(12, 255), (13, 255), (10, 0x27), (0x11, 0x21), (9, 7)] { write(&mut d, r, v); }
        clock.cycle.store(10_000, Relaxed);
        d.start(false); d.write(7); d.start(true);
        assert_eq!(d.read(), 0); assert_eq!(d.regs[6], 1);
        assert_eq!((0..5).map(|_| d.read()).collect::<Vec<_>>(), [250, 0, 1, 244, 0]);
        write(&mut d, 9, 3); write(&mut d, 10, 0x3f);
        assert_eq!(read(&mut d, 10, 1), [0x2f]);
    }
    #[test]
    fn max30102_overflow_and_clamp() {
        let clock = Arc::new(ImuMotion::default()); let mut d = Max30102::new(clock.clone(), 1_000_000);
        d.set_input(999999.0, -1.0); assert_eq!((d.red, d.ir), (16384.0, 0.0));
        d.set_input(f64::NAN, 1.0); assert_eq!(d.red, 16384.0);
        write(&mut d, 4, 255); assert_eq!(read(&mut d, 4, 1), [31]); write(&mut d, 4, 0);
        write(&mut d, 9, 3); clock.cycle.store(1_000_000, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0]); assert_eq!(read(&mut d, 5, 1), [18]);
        read(&mut d, 7, 6); assert_eq!(read(&mut d, 5, 1), [0]);
    }
}
