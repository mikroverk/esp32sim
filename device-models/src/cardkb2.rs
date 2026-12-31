//! M5Stack CardKB2 keyboard in I2C mode.
use std::collections::VecDeque;
use esp_periph::i2c::I2cDevice;

pub const CARDKB2_ADDRESS: u8 = 0x5f;

/// The host supplies already-translated key codes (manual §II).
pub struct CardKb2 {
    keys: VecDeque<u8>,
    register: u8,
    first: bool,
    sent: bool,
}

impl Default for CardKb2 { fn default() -> Self { Self::new() } }
impl CardKb2 {
    pub fn new() -> Self { Self { keys: VecDeque::new(), register: 0, first: false, sent: false } }
    /// Queue a nonzero translated key; false means no key or the FIFO is full.
    pub fn press(&mut self, key: u8) -> bool {
        if key == 0 || self.keys.len() >= 31 { return false; }
        self.keys.push_back(key);
        true
    }
}

// Manual §III and factory firmware bsp_i2c.c: one byte per read request.
// The manual calls 0xf1 an address, but the firmware treats it as a command at 0x5f.
impl I2cDevice for CardKb2 {
    fn start(&mut self, read: bool) -> bool {
        if read { self.sent = false; } else { self.first = true; }
        true
    }
    fn write(&mut self, byte: u8) -> bool {
        if self.first { self.register = byte; self.first = false; }
        true
    }
    fn read(&mut self) -> u8 {
        if self.sent { return 0; }
        self.sent = true;
        if self.register == 0xf1 { self.register = 0; 0x02 } else { self.keys.pop_front().unwrap_or(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(d: &mut CardKb2) -> u8 { assert!(d.start(true)); d.read() }
    #[test]
    fn cardkb2_fifo_and_version() {
        let mut d = CardKb2::new();
        assert_eq!(read(&mut d), 0);
        for k in [b'H', b'i', 0x0a] { assert!(d.press(k)); }
        assert_eq!(read(&mut d), b'H');
        assert!(d.start(false)); assert!(d.write(0xf1));
        assert!(d.start(false)); // address-only probe preserves the command
        assert_eq!(read(&mut d), 2);
        assert_eq!(d.read(), 0);
        assert_eq!(read(&mut d), b'i');
        assert_eq!(read(&mut d), 0x0a);
        assert_eq!(read(&mut d), 0);
    }
    #[test]
    fn cardkb2_overflow_and_first_write() {
        let mut d = CardKb2::new();
        assert!(!d.press(0));
        for k in 1..=31 { assert!(d.press(k)); }
        assert!(!d.press(32));
        assert!(d.start(false)); assert!(d.write(0x10)); assert!(d.write(0xf1));
        for k in 1..=31 { assert_eq!(read(&mut d), k); }
        assert_eq!(read(&mut d), 0);
        assert!(d.press(0xff)); assert_eq!(read(&mut d), 0xff);
    }
}
