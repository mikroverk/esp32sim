//! An ams TCS34725 RGBC colour sensor on I2C (0x29), from datasheet DS000390 v1-04 (§3 state
//! machine and interrupts, §4 register set).
//!
//! Every transaction starts with a command byte (CMD bit 7 set). TYPE 00 addresses one register
//! repeatedly, TYPE 01 auto-increments, and special function 00110 (0xE6) clears the RGBC
//! interrupt; other special functions are reserved and NACKed. ID reads 0x44 (0x4D is the
//! TCS34727).
//!
//! The host gives clear, red, green and blue counts for one 2.4 ms cycle at 1x gain
//! (`set_rgbc`). An RGBC cycle completes when the guest enables PON+AEN, and again on every
//! later ATIME/gain write and host value while enabled. Each cycle scales the counts by
//! integration cycles (256 - ATIME) and gain (1, 4, 16, 60x), saturates at 1024 counts per
//! cycle and 16 bits (§4.2), sets AVALID, and steps the interrupt persistence filter (§4.6)
//! against AILT/AIHT. Without a wall clock, "cycles" for PERS are these conversions, not
//! 2.4 ms periods; WTIME/WLONG read back but add no delay.
//!
//! Adafruit_TCS34725 1.4.4 reads each 16-bit channel with a TYPE 00 command and two data bytes
//! (`Adafruit_TCS34725.cpp`, `read16`), and gets both bytes on silicon, so data registers
//! (0x14-0x1B) advance on reads even in TYPE 00.
use esp_periph::i2c::I2cDevice;

use super::Measured;

/// The TCS34725's fixed address (the TCS34727 uses the same).
pub const TCS34725_ADDRESS: u8 = 0x29;

/// Register file, host input and the command-protocol state of one TCS34725.
pub struct Tcs34725 {
    regs: [u8; 32],
    input: [u16; 4],
    outside: u8,
    ptr: u8,
    first: bool,
    increment: bool,
    read_increment: bool,
    /// RGBC cycles completed, and the integration cycles × gain the last one used.
    conversions: u64,
    scale: u32,
}

impl Default for Tcs34725 { fn default() -> Self { Self::new() } }
impl Tcs34725 {
    pub fn new() -> Self {
        let mut regs = [0; 32];
        regs[1] = 0xff;
        regs[3] = 0xff;
        regs[0x12] = 0x44; // 0x4d identifies TCS34727, not TCS34725 (§4.12).
        Self { regs, input: [100, 30, 40, 20], outside: 0, ptr: 0, first: true, increment: false, read_increment: false, conversions: 0, scale: 1 }
    }

    /// Clear, red, green and blue counts at 1x and 2.4 ms; applied on the next conversion.
    pub fn set_rgbc(&mut self, clear: u16, red: u16, green: u16, blue: u16) {
        self.input = [clear, red, green, blue];
        if self.regs[0] & 3 == 3 { self.convert(); }
    }
    pub fn rgbc(&self) -> [u16; 4] { self.input }

    fn convert(&mut self) {
        // ATIME gives 256-ATIME integration cycles, each 1024 counts, limited to 16 bits (§4.2).
        let steps = 256u32 - u32::from(self.regs[1]);
        let gain = [1u32, 4, 16, 60][usize::from(self.regs[15] & 3)];
        let ceiling = (steps * 1024).min(65535);
        self.conversions += 1;
        self.scale = steps * gain;
        for (i, &v) in self.input.iter().enumerate() {
            let raw = (u32::from(v) * steps * gain).min(ceiling) as u16;
            self.regs[0x14 + 2 * i..0x16 + 2 * i].copy_from_slice(&raw.to_le_bytes());
        }
        self.regs[0x13] |= 1; // AVALID, §4.13.
        // DS000390 v1-04, Interrupts and persistence register (§§3, 4): compare clear
        // against the low threshold first; an inverted range ignores the high threshold.
        let clear = u16::from_le_bytes([self.regs[0x14], self.regs[0x15]]);
        let low = u16::from_le_bytes([self.regs[4], self.regs[5]]);
        let high = u16::from_le_bytes([self.regs[6], self.regs[7]]);
        let persistence = [0, 1, 2, 3, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60][usize::from(self.regs[12])];
        if clear < low || (low <= high && clear > high) {
            self.outside = self.outside.saturating_add(1);
        } else {
            self.outside = 0;
        }
        // PERS 0 interrupts on every cycle (outside >= 0). AIEN gates the physical pin, not AINT;
        // the board does not wire that pin.
        if self.outside >= persistence { self.regs[0x13] |= 0x10; }
    }
}

/// Channels 0 to 3 are clear, red, green and blue in the units `set_rgbc` takes (counts at 1x
/// and 2.4 ms): the data registers of the last RGBC cycle divided by its integration cycles and
/// gain, so a saturated channel reads low, as it does for a driver.
impl Measured for Tcs34725 {
    fn conversions(&self) -> u64 { self.conversions }

    fn measured(&self, channel: usize) -> Option<f64> {
        if self.conversions == 0 || channel > 3 { return None; }
        let at = 0x14 + 2 * channel;
        let raw = u16::from_le_bytes([self.regs[at], self.regs[at + 1]]);
        Some(f64::from(raw) / f64::from(self.scale))
    }
}

impl I2cDevice for Tcs34725 {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first {
            self.first = false;
            if b & 0x80 == 0 { return false; }
            match b & 0x60 {
                0 | 0x20 => {
                    self.ptr = b & 31;
                    self.increment = b & 0x20 != 0;
                    // Adafruit_TCS34725 1.4.4 Adafruit_TCS34725.cpp read16 sends TYPE 00
                    // yet reads both bytes; silicon increments data reads despite §3.1's wording.
                    self.read_increment = self.increment || (0x14..=0x1b).contains(&self.ptr);
                }
                // Special function 00110 clears the RGBC interrupt; the others are reserved (§4.1).
                0x60 if b == 0xe6 => self.regs[0x13] &= !0x10,
                _ => return false,
            }
            return true;
        }
        match self.ptr {
            0 => {
                self.regs[0] = b & 0x1b;
                // Disabling ends the RGBC sequence: the next enable starts a new integration and a
                // new persistence count (inferred; §3 describes the state machine, not the counter).
                if b & 3 == 3 { self.convert(); } else { self.regs[0x13] &= !1; self.outside = 0; }
            }
            1 => { self.regs[1] = b; if self.regs[0] & 3 == 3 { self.convert(); } }
            3..=7 => self.regs[self.ptr as usize] = b,
            12 => self.regs[12] = b & 15,
            13 => self.regs[13] = b & 2,
            15 => { self.regs[15] = b & 3; if self.regs[0] & 3 == 3 { self.convert(); } }
            _ => (),
        }
        if self.increment { self.ptr = (self.ptr + 1) & 31; }
        true
    }
    fn read(&mut self) -> u8 {
        let value = self.regs[self.ptr as usize];
        if self.read_increment { self.ptr = (self.ptr + 1) & 31; }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Tcs34725, bytes: &[u8]) { assert!(d.start(false)); for &b in bytes { assert!(d.write(b)); } }
    fn read(d: &mut Tcs34725, cmd: u8, n: usize) -> Vec<u8> {
        write(d, &[cmd]); assert!(d.start(true)); (0..n).map(|_| d.read()).collect()
    }
    #[test]
    fn adafruit_sequence_and_data_read16() {
        let mut d = Tcs34725::new();
        assert_eq!(read(&mut d, 0x92, 2), [0x44, 0x44]);
        write(&mut d, &[0x81, 0xff]); write(&mut d, &[0x8f, 0]);
        write(&mut d, &[0x80, 1]); assert_eq!(read(&mut d, 0x93, 1), [0]);
        write(&mut d, &[0x80, 3]); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        assert_eq!(read(&mut d, 0x94, 8), [100, 0, 30, 0, 40, 0, 20, 0]);
        assert_eq!(read(&mut d, 0xb4, 8), [100, 0, 30, 0, 40, 0, 20, 0]);
        write(&mut d, &[0x80, 0]); assert_eq!(read(&mut d, 0x93, 1), [0x10]);
    }
    // Linux v6.12 drivers/iio/light/tcs3472.c probe, read_raw and IRQ sequences:
    // SMBus byte-data commands, auto-increment word-data, and special-function clear.
    #[test]
    fn linux_probe_word_data_and_interrupt() {
        let mut d = Tcs34725::new();
        assert_eq!(read(&mut d, 0x92, 1), [0x44]);
        assert_eq!(read(&mut d, 0x8f, 1), [0]);
        assert_eq!(read(&mut d, 0x81, 1), [0xff]);
        assert_eq!(read(&mut d, 0xa4, 2), [0, 0]);
        assert_eq!(read(&mut d, 0xa6, 2), [0, 0]);
        write(&mut d, &[0x8c, 1]);
        write(&mut d, &[0x80, 3]);
        assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        assert_eq!(u16::from_le_bytes(read(&mut d, 0xb4, 2).try_into().unwrap()), 100);
        write(&mut d, &[0xe6]);
        assert_eq!(read(&mut d, 0x93, 1), [1]);
    }

    #[test]
    fn thresholds_persistence_latch_and_clear() {
        let mut d = Tcs34725::new();
        // Thresholds 0x012c..=0x0190; PERS=2. AIEN off must not mask STATUS.
        write(&mut d, &[0xa4, 0x2c, 0x01, 0x90, 0x01]);
        assert_eq!(read(&mut d, 0xa4, 4), [0x2c, 1, 0x90, 1]);
        write(&mut d, &[0x8c, 0xf2]); assert_eq!(read(&mut d, 0x8c, 1), [2]);
        d.set_rgbc(299, 0, 0, 0); write(&mut d, &[0x80, 3]);
        assert_eq!(read(&mut d, 0x93, 1), [1]);
        d.set_rgbc(300, 0, 0, 0); // equality is in range and resets the count
        d.set_rgbc(401, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [1]);
        d.set_rgbc(401, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        d.set_rgbc(400, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        write(&mut d, &[0xe6]); assert_eq!(read(&mut d, 0x93, 1), [1]);
        d.set_rgbc(299, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [1]);
        d.set_rgbc(299, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
    }

    #[test]
    fn inverted_threshold_ignores_high_and_all_persistence_values() {
        let mut d = Tcs34725::new();
        write(&mut d, &[0xa4, 100, 0, 50, 0]);
        write(&mut d, &[0x8c, 1]); d.set_rgbc(200, 0, 0, 0);
        write(&mut d, &[0x80, 3]); assert_eq!(read(&mut d, 0x93, 1), [1]);
        for (pers, count) in [(0, 1), (1, 1), (2, 2), (3, 3), (4, 5), (5, 10), (6, 15), (7, 20), (8, 25), (9, 30), (10, 35), (11, 40), (12, 45), (13, 50), (14, 55), (15, 60)] {
            write(&mut d, &[0x80, 0]); write(&mut d, &[0xe6]); write(&mut d, &[0x8c, pers]);
            d.set_rgbc(10, 0, 0, 0); write(&mut d, &[0x80, 3]);
            for _ in 1..count { assert_eq!(read(&mut d, 0x93, 1), [1]); d.set_rgbc(10, 0, 0, 0); }
            assert_eq!(read(&mut d, 0x93, 1), [0x11], "pers {pers}");
        }
    }

    #[test]
    fn power_gating_pointer_modes_and_register_masks() {
        let mut d = Tcs34725::new();
        write(&mut d, &[0x8c, 1]);
        for enable in [0, 1, 2] {
            write(&mut d, &[0x80, enable]); d.set_rgbc(8, 7, 6, 5);
            assert_eq!(read(&mut d, 0x93, 1), [0]);
            assert_eq!(read(&mut d, 0xb4, 8), [0; 8]);
        }
        write(&mut d, &[0x80, 3]); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        write(&mut d, &[0xe6]); write(&mut d, &[0x80, 1]); assert_eq!(read(&mut d, 0x93, 1), [0]);
        // Repeated-byte writes target one register, auto-increment writes distinct registers.
        write(&mut d, &[0x84, 1, 2]); assert_eq!(read(&mut d, 0xa4, 2), [2, 0]);
        write(&mut d, &[0xa4, 3, 4]); assert_eq!(read(&mut d, 0xa4, 2), [3, 4]);
        assert_eq!(read(&mut d, 0x84, 3), [3, 3, 3]);
        write(&mut d, &[0x83, 0x65]); assert_eq!(read(&mut d, 0x83, 1), [0x65]);
        write(&mut d, &[0x8d, 0xff]); assert_eq!(read(&mut d, 0x8d, 1), [2]);
        write(&mut d, &[0x8f, 0xff]); assert_eq!(read(&mut d, 0x8f, 1), [3]);
        write(&mut d, &[0x80, 0xff]); assert_eq!(read(&mut d, 0x80, 1), [0x1b]);
        for reg in [0x12, 0x13, 0x14, 0x1b] {
            let before = read(&mut d, 0x80 | reg, 1);
            write(&mut d, &[0x80 | reg, 0]);
            assert_eq!(read(&mut d, 0x80 | reg, 1), before, "register {reg:x}");
        }
        d.start(false); assert!(!d.write(0x20));
        d.start(false); assert!(!d.write(0xc0));
    }

    #[test]
    fn gain_time_saturation_and_read_only() {
        let mut d = Tcs34725::new(); d.set_rgbc(2, 1, 0, 65535);
        assert_eq!(d.rgbc(), [2, 1, 0, 65535]);
        for (gain, result) in [(0, 2), (1, 8), (2, 32), (3, 120)] {
            write(&mut d, &[0x8f, gain]); write(&mut d, &[0x80, 3]);
            assert_eq!(read(&mut d, 0x94, 2), [result, 0]);
        }
        write(&mut d, &[0x81, 246]); write(&mut d, &[0x80, 3]);
        assert_eq!(read(&mut d, 0x94, 2), 1200u16.to_le_bytes());
        assert_eq!(read(&mut d, 0x9a, 2), 10240u16.to_le_bytes());
        write(&mut d, &[0x92, 0]); assert_eq!(read(&mut d, 0x92, 1), [0x44]);
    }

    #[test]
    fn high_threshold_is_exclusive_and_reserved_functions_are_refused() {
        let mut d = Tcs34725::new();
        write(&mut d, &[0xa4, 0, 0, 0x90, 0x01]); // 0..=400
        write(&mut d, &[0x8c, 1]); d.set_rgbc(400, 0, 0, 0); write(&mut d, &[0x80, 3]);
        assert_eq!(read(&mut d, 0x93, 1), [1], "clear == AIHT is inside the range");
        d.set_rgbc(401, 0, 0, 0); assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        d.start(false); assert!(!d.write(0xe0), "special function 00000 is reserved");
        assert_eq!(read(&mut d, 0x93, 1), [0x11]);
        // PERS 0: every RGBC cycle interrupts, in range or not (§4.6).
        write(&mut d, &[0xe6]); write(&mut d, &[0x8c, 0]); d.set_rgbc(200, 0, 0, 0);
        assert_eq!(read(&mut d, 0x93, 1), [0x11]);
    }

    #[test]
    fn settings_written_while_enabled_apply_to_the_next_read() {
        let mut d = Tcs34725::new(); d.set_rgbc(100, 0, 0, 0);
        write(&mut d, &[0x80, 3]);
        write(&mut d, &[0x81, 0xf6]); // 10 cycles, Adafruit's setIntegrationTime
        assert_eq!(read(&mut d, 0x94, 2), 1000u16.to_le_bytes());
        write(&mut d, &[0x8f, 1]); // 4x, Adafruit's setGain
        assert_eq!(read(&mut d, 0x94, 2), 4000u16.to_le_bytes());
        // ATIME 0: 256 cycles could reach 262144 counts, but the register is 16 bits (§4.2).
        write(&mut d, &[0x81, 0]);
        assert_eq!(read(&mut d, 0x94, 2), [0xff, 0xff]);
    }

    #[test]
    fn auto_increment_wraps_after_the_last_register() {
        let mut d = Tcs34725::new();
        write(&mut d, &[0x80, 3]);
        assert_eq!(read(&mut d, 0xbf, 2), [0, 3], "0x1F, then 0x00 (ENABLE)");
    }

    #[test]
    fn measured_is_the_last_cycle_in_set_rgbc_units() {
        let mut d = Tcs34725::new();
        assert_eq!((d.conversions(), d.measured(0)), (0, None));
        write(&mut d, &[0x81, 0xf6]); // 10 integration cycles
        write(&mut d, &[0x8f, 0x01]); // 4x
        write(&mut d, &[0x80, 0x03]); // PON + AEN
        assert_eq!(d.conversions(), 1);
        assert_eq!((0..4).map(|c| d.measured(c)).collect::<Vec<_>>(), [Some(100.0), Some(30.0), Some(40.0), Some(20.0)]);
        assert_eq!(d.measured(4), None);
        // 60000 × 40 saturates at 10 × 1024 counts: the driver sees 256.
        d.set_rgbc(60000, 30, 40, 20);
        assert_eq!(d.conversions(), 2);
        assert_eq!(d.measured(0), Some(256.0));
        // Disabled, a new value is staged but not measured.
        write(&mut d, &[0x80, 0x01]);
        d.set_rgbc(1, 2, 3, 4);
        assert_eq!((d.conversions(), d.measured(1)), (2, Some(30.0)));
    }
}
