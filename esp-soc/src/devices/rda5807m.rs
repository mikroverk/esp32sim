//! RDA5807M FM tuner, datasheet rev 1.1 §§2.4–2.5, 6; indexed 0x11 follows PU2CLR RDA5807 1.1.9.
use esp_periph::i2c::I2cDevice;

pub const RDA5807M_ADDRESS: u8 = 0x10;
const END: usize = 0x3b;
const STC: u16 = 0x4000;
const SF: u16 = 0x2000;

/// Frequencies in kHz and RSSI (0..127). No audio or RDS decoding is simulated.
pub struct Rda5807m {
    regs: [u16; END], stations: Vec<(u32, u8)>, ptr: usize,
    indexed: bool, selecting: bool, high: Option<u8>, low: bool,
}
impl Default for Rda5807m { fn default() -> Self { Self::new() } }
impl Rda5807m {
    pub fn new() -> Self {
        let mut d = Self { regs: [0; END], stations: vec![(88_000, 60), (94_700, 60), (101_100, 60)],
            ptr: 0, indexed: false, selecting: false, high: None, low: false };
        d.reset(); d
    }
    /// Replace the simulated stations; frequencies are in kHz, RSSI is clamped to 127.
    pub fn set_stations(&mut self, stations: &[(u32, u8)]) {
        self.stations = stations.iter().map(|&(f, r)| (f, r.min(127))).collect();
        self.status();
    }
    fn reset(&mut self) {
        self.regs = [0; END];
        for (r, v) in [(0, 0x5804), (4, 0x0200), (5, 0x880f), (7, 0x4202),
                       (10, 0x0400), (12, 0x5803), (13, 0x5804), (14, 0x5808), (15, 0x5804)] { self.regs[r] = v; }
    }
    fn band(&self) -> (u32, u32, u16) {
        let (lo, hi) = match (self.regs[3] >> 2) & 3 {
            0 => (87_000, 108_000), 1 => (76_000, 91_000), 2 => (76_000, 108_000),
            _ if self.regs[7] & 0x200 != 0 => (65_000, 76_000), _ => (50_000, 76_000),
        };
        let step = [100, 200, 50, 25][usize::from(self.regs[3] & 3)];
        (lo, step, ((hi - lo) / step).min(0x3ff) as u16)
    }
    fn signal(&self, channel: u16) -> Option<u8> {
        let (lo, step, _) = self.band();
        let freq = lo + step * u32::from(channel);
        self.stations.iter().filter(|&&(f, _)| f == freq).map(|&(_, r)| r).max()
    }
    fn status(&mut self) {
        let enabled = self.regs[2] & 1 != 0;
        let signal = if enabled { self.signal(self.regs[10] & 0x3ff) } else { None };
        self.regs[10] = (self.regs[10] & !0x400) | if signal.is_some() && self.regs[2] & 0x2000 == 0 { 0x400 } else { 0 };
        self.regs[11] = if enabled { u16::from(signal.unwrap_or(10)) << 9 | if signal.is_some() { 0x100 } else { 0 } | 0x80 } else { 0 };
    }
    // This model completes operations immediately rather than simulating RF settling time.
    fn store(&mut self, reg: usize, value: u16) {
        if reg < 2 || (10..=15).contains(&reg) { return; }
        let old = self.regs[reg];
        if reg == 2 && value & 2 != 0 && old & 2 == 0 { self.reset(); }
        self.regs[reg] = value;
        if reg == 3 && value & 0x10 != 0 && old & 0x10 == 0 && self.regs[2] & 1 != 0 {
            self.regs[10] = (self.regs[10] & !(0x3ff | SF)) | STC | (value >> 6);
            self.regs[3] &= !0x10;
        }
        if reg == 2 && value & 0x100 != 0 && old & 0x100 == 0 && value & 1 != 0 {
            let last = self.band().2;
            let start = (self.regs[10] & 0x3ff).min(last);
            let up = value & 0x200 != 0;
            let wrap = value & 0x80 == 0;
            let count = u32::from(last) + 1;
            let mut found = None;
            let mut end = start;
            for n in 1..=count {
                let raw = if up { i32::from(start) + n as i32 } else { i32::from(start) - n as i32 };
                if !wrap && !(0..=i32::from(last)).contains(&raw) { break; }
                end = raw.rem_euclid(count as i32) as u16;
                if self.signal(end).is_some() { found = Some(end); break; }
            }
            let channel = found.unwrap_or(if wrap { start } else { end });
            self.regs[10] = (self.regs[10] & !(0x3ff | SF)) | STC | channel | if found.is_none() { SF } else { 0 };
            self.regs[3] = (self.regs[3] & 0x3f) | channel << 6;
            self.regs[2] &= !0x100;
        }
        self.status();
    }
}
impl I2cDevice for Rda5807m {
    fn start_address(&mut self, _: u8, address: u8, read: bool) -> bool {
        if address != 0x10 && address != 0x11 { return false; }
        self.indexed = address == 0x11;
        self.start(read)
    }
    fn start(&mut self, read: bool) -> bool {
        self.high = None; self.low = false;
        self.selecting = self.indexed && !read;
        if !self.indexed { self.ptr = if read { 10 } else { 2 }; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.selecting { self.ptr = usize::from(b) % END; self.selecting = false; return true; }
        if let Some(high) = self.high.take() {
            self.store(self.ptr, u16::from_be_bytes([high, b])); self.ptr = (self.ptr + 1) % END;
        } else { self.high = Some(b); }
        true
    }
    fn read(&mut self) -> u8 {
        let bytes = self.regs[self.ptr].to_be_bytes();
        let b = bytes[usize::from(self.low)];
        if self.low { self.ptr = (self.ptr + 1) % END; }
        self.low = !self.low; b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Rda5807m, reg: u8, value: u16) {
        assert!(d.start_address(0x10, 0x11, false)); assert!(d.write(reg));
        for b in value.to_be_bytes() { assert!(d.write(b)); }
    }
    fn read(d: &mut Rda5807m, reg: u8) -> u16 {
        assert!(d.start_address(0x10, 0x11, false)); assert!(d.write(reg));
        assert!(d.start_address(0x10, 0x11, true)); u16::from_be_bytes([d.read(), d.read()])
    }
    #[test]
    fn rda5807m_registers_and_modes() {
        let mut d = Rda5807m::new();
        assert!(!d.start_address(0x10, 0x12, false));
        assert_eq!(read(&mut d, 0), 0x5804); assert_eq!(read(&mut d, 5), 0x880f);
        write(&mut d, 0, 0); assert_eq!(read(&mut d, 0), 0x5804);
        assert!(d.start_address(0x10, 0x10, false));
        for b in [0xc0, 1, 0x02, 0x90] { assert!(d.write(b)); }
        assert!(d.start_address(0x10, 0x10, true));
        assert_eq!([d.read(), d.read()], [0x44, 10]);
        assert_eq!(read(&mut d, 11), 60 << 9 | 0x180);
        write(&mut d, 3, 77 << 6 | 0x10);
        assert_eq!(read(&mut d, 11), 60 << 9 | 0x180);
        write(&mut d, 2, 0x2003); assert_eq!(read(&mut d, 5), 0x880f);
        assert_eq!(read(&mut d, 10) & 0x400, 0);
    }
    #[test]
    fn rda5807m_seek_wrap_and_failure() {
        let mut d = Rda5807m::new(); write(&mut d, 2, 1);
        write(&mut d, 3, 141 << 6 | 0x10);
        write(&mut d, 2, 0x301); assert_eq!(read(&mut d, 10) & 0x3ff, 10);
        write(&mut d, 2, 0x181); assert_eq!(read(&mut d, 10) & (STC | SF), STC | SF);
        d.set_stations(&[(87_500, 33)]); write(&mut d, 2, 0x101);
        assert_eq!(read(&mut d, 10) & 0x3ff, 5);
        assert_eq!(read(&mut d, 11) >> 9, 33);
    }
    #[test]
    fn rda5807m_reset_read_only_and_wrap() {
        let mut d = Rda5807m::new();
        for (reg, expected) in [(4, 0x0200), (7, 0x4202), (10, 0x0400), (12, 0x5803)] {
            assert_eq!(read(&mut d, reg), expected);
        }
        for reg in 10..=15 { let before = read(&mut d, reg); write(&mut d, reg, !before); assert_eq!(read(&mut d, reg), before); }
        write(&mut d, 5, 0x1234); write(&mut d, 2, 2); assert_eq!(read(&mut d, 5), 0x880f);
        assert!(d.start_address(0, 0x11, false)); assert!(d.write(0x3a));
        assert!(d.start_address(0, 0x11, true));
        assert_eq!([d.read(), d.read(), d.read(), d.read()], [0, 0, 0x58, 0x04]);
    }
    #[test]
    fn rda5807m_tune_seek_and_signal() {
        let mut d = Rda5807m::new();
        write(&mut d, 3, 10 << 6 | 0x10); assert_eq!(read(&mut d, 10) & 0x3ff, 0);
        write(&mut d, 3, 0); write(&mut d, 2, 1); write(&mut d, 3, 10 << 6 | 0x10);
        assert_eq!(read(&mut d, 3) & 0x10, 0); assert_eq!(read(&mut d, 10) & 0x3ff, 10);
        write(&mut d, 3, 77 << 6 | 0x10); assert_eq!(read(&mut d, 10) & 0x3ff, 77);
        write(&mut d, 2, 0x301); assert_eq!(read(&mut d, 10) & 0x3ff, 141);
        assert_eq!(read(&mut d, 3) >> 6, 141);
        d.set_stations(&[(101_100, 255)]); assert_eq!(read(&mut d, 11) >> 9, 127);
        write(&mut d, 3, 40 << 6 | 0x10); assert_eq!(read(&mut d, 11), 10 << 9 | 0x80);
        write(&mut d, 2, 0); assert_eq!(read(&mut d, 11), 0);
    }
    #[test]
    fn rda5807m_bands_spacing_and_seek_limit() {
        let mut d = Rda5807m::new();
        write(&mut d, 3, 1 << 2); assert_eq!(d.band(), (76_000, 100, 150));
        write(&mut d, 3, 3 << 2); assert_eq!(d.band(), (65_000, 100, 110));
        write(&mut d, 7, 0); assert_eq!(d.band(), (50_000, 100, 260));
        write(&mut d, 3, 2); assert_eq!(d.band().1, 50);
        write(&mut d, 3, 3); assert_eq!(d.band().1, 25);
        write(&mut d, 2, 1); write(&mut d, 3, 1004 << 6 | 0x10 | 2 << 2 | 3);
        d.set_stations(&[]); write(&mut d, 2, 0x381);
        assert_eq!(read(&mut d, 10) & 0x3ff, 1023); assert_eq!(read(&mut d, 3) >> 6, 1023);
        assert_eq!(read(&mut d, 10) & (STC | SF), STC | SF);
    }
    #[test]
    fn rda5807m_wrap_partial_and_invalid_pointer() {
        let mut d = Rda5807m::new();
        assert!(d.start_address(0, 0x11, false)); assert!(d.write(0xff));
        for _ in 0..300 { d.read(); }
        assert!(d.start_address(0, 0x10, false)); assert!(d.write(0xff));
        assert!(d.start_address(0, 0x10, false)); assert!(d.write(0)); assert!(d.write(1));
        assert_eq!(read(&mut d, 2), 1);
    }
}
