//! ST VL6180X proximity and ambient-light sensor, DocID026171 Rev 7 §§2.10, 4 and 6.
use esp_periph::i2c::I2cDevice;

/// Default seven-bit I2C address.
pub const VL6180X_ADDRESS: u8 = 0x29;
const GAINS: [f64; 8] = [20.0, 10.0, 5.0, 2.5, 1.67, 1.25, 1.0, 40.0];

/// Single-shot conversions complete immediately; host inputs apply to the next shot.
pub struct Vl6180x {
    regs: [u8; 0x2a4], ptr: u16, address_bytes: u8,
    distance: f64, lux: f64,
}
impl Default for Vl6180x { fn default() -> Self { Self::new() } }
impl Vl6180x {
    pub fn new() -> Self {
        let mut d = Self { regs: [0; 0x2a4], ptr: 0, address_bytes: 0, distance: 100.0, lux: 100.0 };
        for (r, v) in [(0x000, 0xb4), (0x001, 1), (0x002, 3), (0x003, 1), (0x004, 2),
            (0x010, 0x60), (0x011, 0x20), (0x016, 1), (0x019, 0xff), (0x01b, 0xff), (0x01c, 0x31),
            (0x021, 0x14), (0x02c, 0xa0), (0x02d, 0x11), (0x03a, 0xff),
            (0x03b, 0xff), (0x03e, 0xff), (0x03f, 6), (0x04d, 1), (0x04e, 1),
            (0x10a, 48), (0x119, 1), (0x120, 1), (0x212, 0x29)] { d.regs[r] = v; }
        d
    }
    /// Seed the configured bus address; guest writes to I2C_SLAVE__DEVICE_ADDRESS (§6.2) may change it.
    pub fn with_address(address: u8) -> Self {
        let mut d = Self::new(); d.regs[0x212] = address & 0x7f; d
    }
    /// Stage distance in mm and illumination in lux. Non-finite values leave both unchanged.
    pub fn set_reading(&mut self, distance: f64, lux: f64) {
        if distance.is_finite() && lux.is_finite() {
            self.distance = distance.clamp(0.0, 1000.0);
            self.lux = lux.clamp(0.0, 100_000.0);
        }
    }
    pub fn reading(&self) -> (f64, f64) { (self.distance, self.lux) }
    fn word(&self, r: usize) -> u16 { u16::from_be_bytes([self.regs[r], self.regs[r + 1]]) }
    fn interrupt(mode: u8, value: u16, low: u16, high: u16) -> u8 {
        if match mode { 1 => value < low, 2 => value > high, 3 => value < low || value > high, 4 => true, _ => false } { mode } else { 0 }
    }
    fn range(&mut self) {
        let v = self.distance.round() as i32 + i32::from(self.regs[0x024] as i8);
        let (value, error) = if self.distance > 255.0 { (255, 6) } else if v < 0 { (0, 14) } else if v > 255 { (255, 15) } else { (v as u8, 0) };
        self.regs[0x062] = value; self.regs[0x064] = value; self.regs[0x04d] = (error << 4) | 1;
        let mode = self.regs[0x014] & 7;
        let flag = Self::interrupt(mode, u16::from(value), u16::from(self.regs[0x01a]), u16::from(self.regs[0x019]));
        if flag != 0 { self.regs[0x04f] = (self.regs[0x04f] & !7) | flag; }
    }
    fn als(&mut self) {
        // §2.10: lux = count * 0.32 / gain * 100 / integration_ms.
        let gain = GAINS[usize::from(self.regs[0x03f] & 7)];
        let ms = f64::from((self.word(0x040) & 0x1ff) + 1);
        let count = self.lux / 0.32 * gain * ms / 100.0;
        let raw = count.round().clamp(0.0, 65535.0) as u16;
        self.regs[0x050..0x052].copy_from_slice(&raw.to_be_bytes());
        self.regs[0x04e] = if count > 65535.0 { 0x11 } else { 1 };
        let flag = Self::interrupt((self.regs[0x014] >> 3) & 7, raw, self.word(0x03c), self.word(0x03a));
        if flag != 0 { self.regs[0x04f] = (self.regs[0x04f] & !0x38) | (flag << 3); }
    }
    fn write_register(&mut self, value: u8) {
        let r = usize::from(self.ptr);
        match self.ptr {
            0x015 => {
                if value & 1 != 0 { self.regs[0x04f] &= !7; }
                if value & 2 != 0 { self.regs[0x04f] &= !0x38; }
                if value & 4 != 0 { self.regs[0x04f] &= !0xc0; }
            }
            0x016 => self.regs[r] = value & 1,
            0x018 if value & 1 != 0 => self.range(),
            0x038 if value & 1 != 0 => self.als(),
            0x000..=0x004 | 0x018 | 0x038 | 0x04d..=0x08f => (),
            _ if r < self.regs.len() => self.regs[r] = value,
            _ => (),
        }
    }
}
impl I2cDevice for Vl6180x {
    fn address(&self, _: u8) -> u8 { self.regs[0x212] & 0x7f }
    fn start(&mut self, read: bool) -> bool { if !read { self.address_bytes = 0; } true }
    fn write(&mut self, b: u8) -> bool {
        match self.address_bytes {
            0 => { self.ptr = u16::from(b) << 8; self.address_bytes = 1; }
            1 => { self.ptr |= u16::from(b); self.address_bytes = 2; }
            _ => { self.write_register(b); self.ptr = self.ptr.wrapping_add(1); }
        }
        true
    }
    fn read(&mut self) -> u8 {
        let v = self.regs.get(usize::from(self.ptr)).copied().unwrap_or(0);
        self.ptr = self.ptr.wrapping_add(1); v
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn select(d: &mut Vl6180x, r: u16) { d.start(false); d.write((r >> 8) as u8); d.write(r as u8); }
    fn write(d: &mut Vl6180x, r: u16, v: u8) { select(d, r); d.write(v); }
    fn read(d: &mut Vl6180x, r: u16, n: usize) -> Vec<u8> { select(d, r); d.start(true); (0..n).map(|_| d.read()).collect() }
    #[test]
    fn vl6180x_reset_and_address() {
        let mut d = Vl6180x::new();
        for (r, v) in [(0x010, 0x60), (0x011, 0x20), (0x01c, 0x31), (0x021, 0x14), (0x02c, 0xa0), (0x02d, 0x11)] {
            assert_eq!(read(&mut d, r, 1), [v]);
        }
        write(&mut d, 0x119, 0); assert_eq!(read(&mut d, 0x119, 1), [0]);
        assert_eq!(d.address(0x29), 0x29); write(&mut d, 0x212, 0xb0); assert_eq!(d.address(0x29), 0x30);
    }
    #[test]
    fn vl6180x_boundaries_offset_and_readonly() {
        let mut d = Vl6180x::new();
        write(&mut d, 0x024, 0xf6); d.set_reading(5.0, 100_000.0); write(&mut d, 0x018, 1);
        assert_eq!(read(&mut d, 0x04d, 1), [0xe1]); assert_eq!(read(&mut d, 0x062, 1), [0]);
        write(&mut d, 0x062, 123); assert_eq!(read(&mut d, 0x062, 1), [0]);
        write(&mut d, 0x03f, 7); write(&mut d, 0x040, 1); write(&mut d, 0x041, 255); write(&mut d, 0x038, 1);
        assert_eq!(read(&mut d, 0x04e, 1), [0x11]); assert_eq!(read(&mut d, 0x050, 2), [255, 255]);
        write(&mut d, 0x024, 0); write(&mut d, 0x01a, 10); write(&mut d, 0x019, 20);
        for (mode, value, expected) in [(1, 10.0, 0), (1, 9.0, 1), (2, 20.0, 0), (2, 21.0, 2),
            (3, 10.0, 0), (3, 20.0, 0), (3, 9.0, 3), (3, 21.0, 3)] {
            write(&mut d, 0x015, 7); write(&mut d, 0x014, mode); d.set_reading(value, 0.0); write(&mut d, 0x018, 1);
            assert_eq!(read(&mut d, 0x04f, 1), [expected], "mode {mode} value {value}");
        }
    }
    #[test]
    fn vl6180x_adafruit_sequence_and_interrupts() {
        let mut d = Vl6180x::new();
        assert_eq!(read(&mut d, 0, 5), [0xb4, 1, 3, 1, 2]);
        assert_eq!(read(&mut d, 0x016, 1), [1]); write(&mut d, 0x016, 0);
        write(&mut d, 0x207, 1); assert_eq!(read(&mut d, 0x207, 1), [1]);
        write(&mut d, 0x014, 0x24); d.set_reading(87.0, 64.0);
        write(&mut d, 0x018, 1); assert_eq!(read(&mut d, 0x062, 1), [87]);
        assert_eq!(read(&mut d, 0x04f, 1), [4]);
        write(&mut d, 0x040, 0); write(&mut d, 0x041, 100); write(&mut d, 0x03f, 0x41);
        write(&mut d, 0x038, 1); assert_eq!(read(&mut d, 0x050, 2), 2020u16.to_be_bytes());
        assert_eq!(read(&mut d, 0x04f, 1), [0x24]); write(&mut d, 0x015, 7);
        assert_eq!(read(&mut d, 0x04f, 1), [0]);
    }
    #[test]
    fn vl6180x_clamp_readonly_wrap_and_conversion() {
        let mut d = Vl6180x::new(); d.set_reading(2000.0, -1.0); assert_eq!(d.reading(), (1000.0, 0.0));
        d.set_reading(f64::NAN, 9.0); assert_eq!(d.reading(), (1000.0, 0.0));
        write(&mut d, 0, 1); assert_eq!(read(&mut d, 0, 1), [0xb4]);
        write(&mut d, 0x018, 1); assert_eq!(read(&mut d, 0x04d, 1), [0x61]);
        d.set_reading(0.0, 100_000.0); write(&mut d, 0x03f, 7); write(&mut d, 0x040, 1); write(&mut d, 0x041, 255);
        write(&mut d, 0x038, 1); assert_eq!(read(&mut d, 0x050, 2), [255, 255]);
        assert_eq!(read(&mut d, 0xffff, 2), [0, 0xb4]);
    }
}
