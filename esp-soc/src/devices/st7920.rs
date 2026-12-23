//! Sitronix ST7920 graphic LCD controller in serial mode (PSB low), on a 128×64 module: the
//! serial frame, the basic and extended instruction sets and the GDRAM, read from Sitronix
//! "ST7920 Chinese Fonts built in LCD controller/driver" V4.0 (2008/08/18).
//!
//! * Serial interface (p. 26): bits are taken on SCLK rising edges while CS is high, and CS low
//!   resets the bit counter. A transfer opens with five 1s (the sync character), then RW, RS and a
//!   0; every byte after it comes as two: D7..D4 then four 0s, D3..D0 then four 0s. There is no
//!   D/C line, and no read in serial mode. Valid nibble pairs never hold five 1s in a row, so five
//!   1s always resynchronise, as the datasheet's "serial transfer counter will be reset".
//! * Function Set (p. 21) and Extended Function Set (p. 24): RE picks the instruction set. In the
//!   basic set DB1 is "X", so G (graphic display on) is taken only while RE is already 1; "in same
//!   instruction cannot alter DL, RE and G at once". That is why U8g2 sends 0x3E twice.
//! * Set Graphic RAM Address (p. 24, extended set): two instructions, vertical (AC5..AC0) then
//!   horizontal (AC3..AC0). Write RAM (p. 22) takes two bytes, D15..D8 then D7..D0, per 16-bit
//!   word and then steps the horizontal address by Entry Mode's I/D (p. 19), wrapping 0Fh to 00h
//!   without touching the vertical address (Graphic RAM, p. 12).
//! * GDRAM is 64 rows of 16 words (Table 7, p. 15), bit 15 leftmost. A 128×64 module drives 32
//!   commons and 256 segments, so its glass shows rows 0..31 twice over: words 0..7 are the upper
//!   half and words 8..15 the lower half (U8g2 `u8x8_d_st7920.c` adds 8 to X for rows 32..63).
//!
//! Text mode is not modelled: DDRAM, CGRAM, CGROM and HCGROM writes are taken and dropped, so the
//! glass shows only GDRAM, and only while Display Control D and G are both 1 and the controller is
//! out of standby. Vertical scroll and line reverse are accepted and ignored.

/// The 128×64 glass.
pub const ST7920_WIDTH: usize = 128;
pub const ST7920_HEIGHT: usize = 64;
/// GDRAM rows and 16-bit words per row (Table 7).
const GDRAM_ROWS: usize = 64;
const GDRAM_WORDS: usize = 16;

/// Where the serial decoder is in a transfer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Serial {
    /// No sync character since CS went low, or a read was asked for: bits are dropped.
    Idle,
    /// Taking RW, RS and the trailing 0 after the sync character (`n` of 3 so far).
    Flags { n: u8, rw: bool, rs: bool },
    /// Taking 8-bit halves; `high` holds D7..D4 once the first half arrived.
    Bytes { high: Option<u8> },
}

pub struct St7920 {
    sclk_pin: u8, sid_pin: u8, cs_pin: u8,
    sclk: bool, sid: bool, cs: bool,
    serial: Serial,
    /// Register select of the current transfer: 0 instruction, 1 data.
    rs: bool,
    /// Consecutive 1 bits, for the sync character.
    ones: u8,
    shift: u8, nbits: u8,
    /// Extended instruction set (RE), graphic display on (G), Display Control D, standby.
    re: bool, graphic: bool, display_on: bool, standby: bool,
    /// Entry Mode I/D: the address counter steps up after a RAM write.
    increment: bool,
    /// Data writes go to GDRAM: the last address set was Set Graphic RAM Address.
    to_gdram: bool,
    /// The next extended 0x80..0xFF instruction is the horizontal half of the GDRAM address.
    horizontal_next: bool,
    gy: usize, gx: usize,
    /// D15..D8 of the word being written.
    data_high: Option<u8>,
    gdram: Box<[u16; GDRAM_ROWS * GDRAM_WORDS]>,
    pub instructions: u64,
    /// GDRAM words written; a full frame is 512.
    pub words_written: u64,
    /// Instructions that changed what the glass shows without a RAM write (display on/off,
    /// graphic on/off, standby), so the page picks the new picture up.
    pub state_changes: u64,
}

impl St7920 {
    /// Chip select idles low (deselected); the controller powers up in the basic set with the
    /// display and graphics off (Initial Setting, p. 18).
    pub fn new(sclk_pin: u8, sid_pin: u8, cs_pin: u8) -> Self {
        St7920 {
            sclk_pin, sid_pin, cs_pin, sclk: false, sid: false, cs: false, serial: Serial::Idle, rs: false, ones: 0, shift: 0, nbits: 0,
            re: false, graphic: false, display_on: false, standby: false, increment: true, to_gdram: false, horizontal_next: false,
            gy: 0, gx: 0, data_high: None, gdram: Box::new([0; GDRAM_ROWS * GDRAM_WORDS]), instructions: 0, words_written: 0, state_changes: 0,
        }
    }

    /// One GPIO output change. SID and SCLK are sampled on SCLK rising edges while CS is high.
    #[inline]
    pub fn pin(&mut self, pin: u8, level: bool) {
        if pin == self.sid_pin { self.sid = level; }
        else if pin == self.cs_pin {
            // CS low resets the serial counter; a new CS-high period starts from a sync character.
            if level != self.cs { self.serial = Serial::Idle; self.ones = 0; self.nbits = 0; self.shift = 0; }
            self.cs = level;
        }
        else if pin == self.sclk_pin {
            let rising = level && !self.sclk;
            self.sclk = level;
            if rising && self.cs { self.bit(self.sid); }
        }
    }

    /// Whether a GP-SPI transaction on `pins` reaches this controller: the host's clock and data
    /// routed to SCLK and SID while the sketch holds CS high. CS is active high, so a host's own
    /// (active-low) select never selects it; the board tracks the GPIO level itself.
    pub fn wired_to(&self, pins: crate::board::SpiPins) -> bool {
        let on = |mask: u64, pin: u8| 1u64.checked_shl(pin.into()).is_some_and(|bit| mask & bit != 0);
        self.cs && on(pins.sclk, self.sclk_pin) && on(pins.mosi, self.sid_pin)
    }

    /// Bytes a GP-SPI host shifted out, MSB first, as the same serial bits.
    pub fn spi_bytes(&mut self, tx: &[u8]) {
        for &b in tx { for i in 0..8 { self.bit(b & (0x80 >> i) != 0); } }
    }

    fn bit(&mut self, b: bool) {
        self.ones = if b { self.ones.saturating_add(1) } else { 0 };
        if self.ones == 5 { self.serial = Serial::Flags { n: 0, rw: false, rs: false }; return; }
        match self.serial {
            Serial::Idle => {}
            Serial::Flags { n, rw, rs } => {
                self.serial = match n {
                    0 => Serial::Flags { n: 1, rw: b, rs },
                    1 => Serial::Flags { n: 2, rw, rs: b },
                    // RW = 1 asks for a read, which serial mode does not have (p. 26).
                    _ if rw => Serial::Idle,
                    _ => { self.rs = rs; self.nbits = 0; self.shift = 0; Serial::Bytes { high: None } }
                };
            }
            Serial::Bytes { high } => {
                self.shift = self.shift << 1 | u8::from(b);
                self.nbits += 1;
                if self.nbits < 8 { return; }
                let half = self.shift;
                self.nbits = 0; self.shift = 0;
                match high {
                    None => self.serial = Serial::Bytes { high: Some(half & 0xf0) },
                    Some(hi) => {
                        self.serial = Serial::Bytes { high: None };
                        let byte = hi | half >> 4;
                        if self.rs { self.data(byte); } else { self.instruction(byte); }
                    }
                }
            }
        }
    }

    /// What the glass state is besides the RAM.
    fn shown(&self) -> (bool, bool, bool) { (self.display_on, self.graphic, self.standby) }

    /// One instruction byte (RS = 0), in the set RE selects (pp. 16-17).
    pub fn instruction(&mut self, c: u8) {
        self.instructions += 1;
        let shown = self.shown();
        let horizontal = std::mem::take(&mut self.horizontal_next);
        // Standby ends with any other instruction (p. 23).
        self.standby = false;
        if self.re {
            match c {
                0x01 => self.standby = true,
                0x20..=0x3f => {
                    // G first, then RE: an instruction that also leaves the extended set keeps G.
                    if c & 0x04 != 0 { self.graphic = c & 0x02 != 0; } else { self.re = false; }
                }
                0x80..=0xff if horizontal => { self.gx = usize::from(c & 0x0f); self.to_gdram = true; self.data_high = None; }
                0x80..=0xff => { self.gy = usize::from(c & 0x3f); self.horizontal_next = true; }
                // Scroll/RAM select, reverse, scroll address: text and scroll only.
                _ => {}
            }
        } else {
            match c {
                // Display Clear fills DDRAM and sets I/D; Return Home points AC at DDRAM.
                0x01 => { self.increment = true; self.to_gdram = false; }
                0x02 | 0x03 => self.to_gdram = false,
                0x04..=0x07 => self.increment = c & 0x02 != 0,
                0x08..=0x0f => self.display_on = c & 0x04 != 0,
                0x20..=0x3f => self.re = c & 0x04 != 0,
                // Set CGRAM / DDRAM address.
                0x40..=0xff => self.to_gdram = false,
                _ => {}
            }
        }
        if self.shown() != shown { self.state_changes += 1; }
    }

    /// One data byte (RS = 1): two make a GDRAM word, D15..D8 first. DDRAM and CGRAM writes are
    /// not modelled.
    pub fn data(&mut self, b: u8) {
        self.horizontal_next = false;
        if !self.to_gdram { return; }
        let Some(high) = self.data_high.take() else { self.data_high = Some(b); return };
        self.gdram[self.gy * GDRAM_WORDS + self.gx] = u16::from(high) << 8 | u16::from(b);
        self.words_written += 1;
        self.gx = if self.increment { (self.gx + 1) % GDRAM_WORDS } else { (self.gx + GDRAM_WORDS - 1) % GDRAM_WORDS };
    }

    pub fn display_on(&self) -> bool { self.display_on }
    pub fn graphic_on(&self) -> bool { self.graphic }
    pub fn standby(&self) -> bool { self.standby }

    /// One GDRAM word, for tests and the report.
    pub fn gdram(&self, y: usize, x: usize) -> u16 { self.gdram[(y % GDRAM_ROWS) * GDRAM_WORDS + x % GDRAM_WORDS] }

    /// The 128×64 glass as RGB565 (lit white, as the other monochrome panels): rows 0..31 from
    /// GDRAM words 0..7, rows 32..63 from words 8..15 of the same GDRAM rows. Blank unless the
    /// display and graphics are on.
    pub fn visible(&self) -> Vec<u16> {
        let mut px = vec![0u16; ST7920_WIDTH * ST7920_HEIGHT];
        if !self.display_on || !self.graphic || self.standby { return px; }
        for (y, row) in px.as_chunks_mut::<ST7920_WIDTH>().0.iter_mut().enumerate() {
            let (gy, base) = if y < 32 { (y, 0) } else { (y - 32, 8) };
            for (x, p) in row.iter_mut().enumerate() {
                let word = self.gdram[gy * GDRAM_WORDS + base + x / 16];
                if word & (0x8000 >> (x % 16)) != 0 { *p = 0xffff; }
            }
        }
        px
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// U8g2 2.36.18 `u8x8_cad_st7920_spi`: sync 0xF8 for an instruction, 0xFA for data, then each
    /// byte as `b & 0xF0`, `b << 4`.
    fn cmd(lcd: &mut St7920, c: u8) { lcd.spi_bytes(&[0xf8, c & 0xf0, c << 4]); }
    fn data(lcd: &mut St7920, bytes: &[u8]) {
        lcd.spi_bytes(&[0xfa]);
        for &b in bytes { lcd.spi_bytes(&[b & 0xf0, b << 4]); }
    }
    fn lit(lcd: &St7920) -> Vec<(usize, usize)> {
        lcd.visible().iter().enumerate().filter(|p| *p.1 != 0).map(|(i, _)| (i % 128, i / 128)).collect()
    }
    fn graphics_on(lcd: &mut St7920) { for c in [0x0c, 0x3e, 0x3e] { cmd(lcd, c); } }

    #[test]
    fn g_is_taken_only_once_re_is_set() {
        let mut lcd = St7920::new(0, 1, 2);
        cmd(&mut lcd, 0x0c);
        cmd(&mut lcd, 0x3e);
        assert!(lcd.re && !lcd.graphic, "DB1 is X in the basic Function Set");
        cmd(&mut lcd, 0x3e);
        assert!(lcd.graphic);
        cmd(&mut lcd, 0x30);
        assert!(!lcd.re && lcd.graphic, "leaving the extended set keeps G");
        cmd(&mut lcd, 0x34); cmd(&mut lcd, 0x34);
        assert!(lcd.re && !lcd.graphic, "0x34 in the extended set turns graphics off");
    }

    #[test]
    fn gdram_address_is_vertical_then_horizontal_and_wraps_within_the_row() {
        let mut lcd = St7920::new(0, 1, 2);
        graphics_on(&mut lcd);
        for c in [0x80 | 5, 0x80 | 15] { cmd(&mut lcd, c); }
        data(&mut lcd, &[0x80, 0x01, 0xc0, 0x00]);
        assert_eq!((lcd.gdram(5, 15), lcd.gdram(5, 0), lcd.gdram(6, 0)), (0x8001, 0xc000, 0), "X 0Fh wraps to 00h, Y stays");
        assert_eq!(lcd.words_written, 2);
        // Upper half: row 5, words 15 and 0. Word 15 is the lower half's row 37, right edge.
        assert_eq!(lit(&lcd), [(0, 5), (1, 5), (112, 37), (127, 37)]);
        // Entry mode I/D = 0 steps the other way, until Display Clear sets I/D again.
        cmd(&mut lcd, 0x30); cmd(&mut lcd, 0x04); cmd(&mut lcd, 0x34);
        for c in [0x80, 0x80] { cmd(&mut lcd, c); }
        data(&mut lcd, &[0, 1, 0, 2]);
        assert_eq!((lcd.gdram(0, 0), lcd.gdram(0, 15)), (1, 2));
        for c in [0x30, 0x01, 0x34, 0x81, 0x80] { cmd(&mut lcd, c); }
        data(&mut lcd, &[0, 3, 0, 4]);
        assert_eq!((lcd.gdram(1, 0), lcd.gdram(1, 1)), (3, 4));
    }

    #[test]
    fn ddram_writes_and_an_unfinished_address_do_not_reach_gdram() {
        let mut lcd = St7920::new(0, 1, 2);
        graphics_on(&mut lcd);
        // A GDRAM address, then the basic set's Set DDRAM Address, CGRAM Address, Return Home or
        // Display Clear: the data that follows is text, not graphics.
        for basic in [0x80, 0x40, 0x02, 0x01] {
            for c in [0x36, 0x80, 0x80, 0x30, basic] { cmd(&mut lcd, c); }
            data(&mut lcd, b"Hi");
        }
        cmd(&mut lcd, 0x34); cmd(&mut lcd, 0x83);
        data(&mut lcd, &[0xff, 0xff]);
        assert_eq!(lcd.words_written, 0, "text addresses, then only a vertical GDRAM address");
        // Standby (0x01 in the extended set) blanks the glass; any instruction leaves it.
        for c in [0x80, 0x80] { cmd(&mut lcd, c); }
        data(&mut lcd, &[0xff, 0xff]);
        assert_eq!(lit(&lcd).len(), 16);
        cmd(&mut lcd, 0x01);
        assert!(lit(&lcd).is_empty() && lcd.standby());
        cmd(&mut lcd, 0x36);
        assert_eq!(lit(&lcd).len(), 16);
        // Display Control D = 0 blanks it too; in the basic set 0x01 is Display Clear, not standby.
        cmd(&mut lcd, 0x30); cmd(&mut lcd, 0x01); cmd(&mut lcd, 0x08);
        assert!(lit(&lcd).is_empty() && !lcd.standby());
        assert_eq!(lcd.state_changes, 5, "D on, G on, standby in, standby out, D off");
    }

    #[test]
    fn serial_frame_needs_a_sync_and_skips_reads() {
        let mut lcd = St7920::new(0, 1, 2);
        // Nibble pairs without a sync character are dropped.
        lcd.spi_bytes(&[0x00, 0xc0]);
        assert_eq!(lcd.instructions, 0);
        // RW = 1 (0xFC) asks for a read: everything up to the next sync is dropped.
        lcd.spi_bytes(&[0xfc, 0x00, 0xc0]);
        assert_eq!(lcd.instructions, 0);
        // A sync after a partial byte starts over.
        lcd.spi_bytes(&[0xf8, 0x00]);
        cmd(&mut lcd, 0x0c);
        assert_eq!(lcd.instructions, 1);
        assert!(lcd.display_on());
        // One sync carries any number of bytes (U8g2 sends a row of 16 after one 0xFA).
        graphics_on(&mut lcd);
        for c in [0x80, 0x80] { cmd(&mut lcd, c); }
        data(&mut lcd, &[0xaa; 32]);
        assert_eq!(lcd.words_written, 16);
    }

    #[test]
    fn bit_banged_bits_count_only_on_rising_sclk_with_cs_high() {
        // SCLK 0, SID 1, CS 2; U8g2 `u8x8_byte_4wire_sw_spi` at spi_mode 3: data, SCLK low, SCLK high.
        let mut lcd = St7920::new(0, 1, 2);
        let send = |lcd: &mut St7920, bytes: &[u8]| for &b in bytes {
            for i in 0..8 { lcd.pin(1, b & (0x80 >> i) != 0); lcd.pin(0, false); lcd.pin(0, true); }
        };
        send(&mut lcd, &[0xf8, 0x00, 0xc0]);
        assert_eq!(lcd.instructions, 0, "CS low: deselected");
        lcd.pin(2, true);
        send(&mut lcd, &[0xf8, 0x00, 0xc0]);
        assert!(lcd.display_on());
        // A write that leaves SCLK high or low is no edge.
        lcd.spi_bytes(&[0xf8]);
        for _ in 0..4 { lcd.pin(0, true); }
        lcd.pin(0, false); lcd.pin(0, false);
        lcd.spi_bytes(&[0x00, 0x80]);
        assert!(!lcd.display_on(), "0x08 arrived whole");
        // CS low mid-byte resets the counter: the rest of that byte and its pair are lost.
        send(&mut lcd, &[0xf8, 0x00]);
        lcd.pin(2, false); lcd.pin(2, true);
        send(&mut lcd, &[0x80]);
        assert_eq!(lcd.instructions, 2);
        // The GDRAM is indexed by masked addresses only: no guest value reaches past it.
        let mut lcd = St7920::new(0, 1, 2);
        lcd.re = true;
        for c in [0xff, 0xff] { lcd.instruction(c); }
        lcd.data(1); lcd.data(2);
        assert_eq!(lcd.gdram(63, 15), 0x0102);
    }
}
