//! ILI9225 176×220 controller on 4-wire 8-bit SPI: its 16-bit index/data registers, writing into a `DcsPanel`'s RGB565 GRAM.
//!
//! Register facts are from ILITEK ILI9225B_DS_V05 (the 4-wire 8-bit serial interface with an RS
//! pin, §7.3.3, is the one the 2.2" modules wire; the ILI9225DS V0.22 SPI takes a start byte
//! instead). RS low makes a byte the index (§8.2.1, ID7..0); TFT_22_ILI9225 1.4.5 sends it as
//! 16 bits, 0x00 then the register, so the last index byte counts. RS high bytes pair into 16-bit
//! words, upper byte first (§7.3.3 "Register Write Mode"), for the indexed register; R22h's words
//! are 65k-colour pixels (MDT[1:0] = 00), kept as written. BGR (R03h D12) and SS/GS (R01h) only
//! change how the glass shows the GRAM, so the board shows the GRAM as addressed: AD7..0 across,
//! AD15..8 down, the picture TFT_22_ILI9225 draws at orientation 0. Reads (R66h) are not modelled.
use super::DcsPanel;

/// GRAM of 176 × 220 (§1; AD7..0 up to AFh, AD15..8 up to DBh in §8.2.16).
pub const COLS: usize = 176;
pub const ROWS: usize = 220;

pub struct Ili9225 {
    index: u8,
    hi: Option<u8>,
    /// R03h Entry Mode: I/D1 (D5, vertical), I/D0 (D4, horizontal), AM (D3, vertical first).
    entry: u16,
    /// R36h..R39h window, HEA/HSA across and VEA/VSA down (§8.2.24).
    hea: u8, hsa: u8, vea: u8, vsa: u8,
    /// The address counter: R20h (AD7..0, across) and R21h (AD15..8, down), §8.2.16.
    x: u8, y: u8,
}

impl Default for Ili9225 { fn default() -> Self { Self::new() } }

impl Ili9225 {
    /// Power-on values from the §8.2 register table: R03h 0030h (I/D = 11, AM = 0), the window the
    /// whole GRAM (R36h AFh, R38h DBh), AC 0000h.
    pub fn new() -> Self { Ili9225 { index: 0, hi: None, entry: 0x0030, hea: 0xaf, hsa: 0, vea: 0xdb, vsa: 0, x: 0, y: 0 } }

    /// The GRAM this controller writes, awake (R10h STB = 0 at power-on) with the display off (R07h D[1:0] = 00).
    pub fn gram() -> DcsPanel { let mut p = DcsPanel::new(COLS, ROWS); p.sleeping = false; p }

    /// One byte from the SPI master; `p.dc` is RS.
    pub fn byte(&mut self, p: &mut DcsPanel, b: u8) {
        if !p.dc {
            self.index = b; self.hi = None;
            if b == 0x22 { p.frames += 1; }
            return;
        }
        let Some(hi) = self.hi.take() else { self.hi = Some(b); return };
        let w = u16::from_be_bytes([hi, b]);
        let shown = (p.on, p.sleeping);
        match self.index {
            0x03 => self.entry = w,
            // §8.2.6: the panel shows the GRAM with D[1:0] = 11 and GON = 1.
            0x07 => p.on = w & 0x13 == 0x13,
            // §8.2.11: STB (D0) standby, DSTB (D1) deep standby.
            0x10 => p.sleeping = w & 3 != 0,
            0x20 => self.x = w as u8,
            0x21 => self.y = w as u8,
            0x22 => self.write_pixel(p, w),
            // §8.2.19: 00CEh resets the registers; the GRAM keeps its contents.
            0x28 if w == 0x00ce => { *self = Self::new(); p.on = false; p.sleeping = false; p.resets += 1; }
            0x36 => self.hea = w as u8,
            0x37 => self.hsa = w as u8,
            0x38 => self.vea = w as u8,
            0x39 => self.vsa = w as u8,
            _ => {}
        }
        if (p.on, p.sleeping) != shown { p.state_changes += 1; }
    }

    fn write_pixel(&mut self, p: &mut DcsPanel, w: u16) {
        let (x, y) = (usize::from(self.x), usize::from(self.y));
        if x < p.cols && y < p.rows { p.gram[y * p.cols + x] = w; p.pixels_written += 1; }
        // §8.2.5: AM = 0 moves across first, AM = 1 down first; I/D picks the direction of each.
        // At a window edge the counter starts the next line of the window (§11), and past the
        // last line it returns to the first.
        let (across, down) = (self.entry & 0x10 != 0, self.entry & 0x20 != 0);
        if self.entry & 0x08 == 0 {
            if step(&mut self.x, self.hsa, self.hea, across) { step(&mut self.y, self.vsa, self.vea, down); }
        } else if step(&mut self.y, self.vsa, self.vea, down) { step(&mut self.x, self.hsa, self.hea, across); }
    }
}

/// Move one address within `start..=end`, wrapping to the other end. Returns whether it wrapped.
/// A guest window with `start > end` wraps on every step and cannot overflow.
fn step(a: &mut u8, start: u8, end: u8, inc: bool) -> bool {
    if inc { if *a >= end { *a = start; true } else { *a += 1; false } }
    else if *a <= start { *a = end; true } else { *a -= 1; false }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TFT_22_ILI9225 1.4.5 `_writeRegister`: the index as 16 bits with RS low, then the data with RS high.
    fn reg(c: &mut Ili9225, p: &mut DcsPanel, r: u16, data: &[u16]) {
        p.dc = false; for b in r.to_be_bytes() { c.byte(p, b); }
        p.dc = true; for w in data { for b in w.to_be_bytes() { c.byte(p, b); } }
    }

    #[test]
    fn a_window_fills_in_entry_mode_order() {
        let (mut c, mut p) = (Ili9225::new(), Ili9225::gram());
        // `_setWindow(1, 2, 2, 3)` at orientation 0: R03h 1038h (I/D = 11, AM = 1), window, AC at (x0, y0).
        for (r, v) in [(0x03, 0x1038), (0x36, 2), (0x37, 1), (0x38, 3), (0x39, 2), (0x20, 1), (0x21, 2)] { reg(&mut c, &mut p, r, &[v]); }
        reg(&mut c, &mut p, 0x22, &[1, 2, 3, 4]);
        let at = |p: &DcsPanel, x: usize, y: usize| p.gram[y * COLS + x];
        assert_eq!([at(&p, 1, 2), at(&p, 1, 3), at(&p, 2, 2), at(&p, 2, 3)], [1, 2, 3, 4], "down first, then the next column");
        reg(&mut c, &mut p, 0x22, &[5]);
        assert_eq!((at(&p, 1, 2), p.pixels_written, p.frames), (5, 5, 2), "past the window's last pixel, its first");
        // AM = 0 with both directions decrementing (R2L_BottomUp), in three rows: across first, from the bottom right.
        for (r, v) in [(0x03, 0x1000), (0x38, 4), (0x20, 2), (0x21, 4)] { reg(&mut c, &mut p, r, &[v]); }
        reg(&mut c, &mut p, 0x22, &[6, 7, 8]);
        assert_eq!([at(&p, 2, 4), at(&p, 1, 4), at(&p, 2, 3)], [6, 7, 8]);
    }

    #[test]
    fn rs_low_bytes_select_the_register_and_drop_half_a_word() {
        let (mut c, mut p) = (Ili9225::new(), Ili9225::gram());
        reg(&mut c, &mut p, 0x22, &[]);
        p.dc = true; c.byte(&mut p, 0xf8);
        reg(&mut c, &mut p, 0x22, &[0x07e0]);
        assert_eq!((p.gram[0], p.pixels_written, p.frames), (0x07e0, 1, 2));
        // An 8-bit index (§8.2.1) works the same.
        p.dc = false; c.byte(&mut p, 0x20); p.dc = true; c.byte(&mut p, 0); c.byte(&mut p, 9);
        reg(&mut c, &mut p, 0x22, &[0x001f]);
        assert_eq!(p.gram[9], 0x001f);
    }

    #[test]
    fn display_control_standby_and_software_reset() {
        let (mut c, mut p) = (Ili9225::new(), Ili9225::gram());
        assert!(!p.on && !p.sleeping);
        reg(&mut c, &mut p, 0x07, &[0x0012]);
        assert!(!p.on, "D[1:0] = 10 is still off");
        reg(&mut c, &mut p, 0x07, &[0x0003]);
        assert!(!p.on, "and so is GON = 0");
        reg(&mut c, &mut p, 0x07, &[0x1017]);
        assert_eq!((p.on, p.state_changes), (true, 1));
        reg(&mut c, &mut p, 0x10, &[0x0002]);
        assert_eq!((p.sleeping, p.state_changes), (true, 2), "DSTB: deep standby");
        for (r, v) in [(0x03, 0x1000), (0x36, 5), (0x20, 5)] { reg(&mut c, &mut p, r, &[v]); }
        reg(&mut c, &mut p, 0x22, &[0xabcd]);
        reg(&mut c, &mut p, 0x28, &[0x00cd]);
        assert_eq!(p.resets, 0, "only 00CEh resets");
        reg(&mut c, &mut p, 0x28, &[0x00ce]);
        reg(&mut c, &mut p, 0x22, &[0x1234, 0x5678]);
        assert_eq!((&p.gram[..2], p.gram[5], p.resets, p.on, p.sleeping), (&[0x1234, 0x5678][..], 0xabcd, 1, false, false));
    }

    /// A guest window past the GRAM, or upside down, writes nothing outside the GRAM and never panics.
    #[test]
    fn out_of_range_windows_and_addresses_are_harmless() {
        let (mut c, mut p) = (Ili9225::new(), Ili9225::gram());
        for (r, v) in [(0x36, 0xff), (0x37, 0xf0), (0x38, 0xff), (0x39, 0xf0), (0x20, 0xffff), (0x21, 0xffff)] { reg(&mut c, &mut p, r, &[v]); }
        reg(&mut c, &mut p, 0x22, &[1; 600]);
        assert_eq!(p.pixels_written, 0);
        for (r, v) in [(0x03, 0x0000), (0x36, 1), (0x37, 9), (0x38, 1), (0x39, 9), (0x20, 0), (0x21, 0)] { reg(&mut c, &mut p, r, &[v]); }
        reg(&mut c, &mut p, 0x22, &[2; 40]);
        assert!(p.gram.iter().all(|&px| px == 0 || px == 2) && p.pixels_written == 40);
        // Past the last column or the last row: no pixel.
        for (x, y) in [(176, 0), (200, 5), (0, 220)] {
            for (r, v) in [(0x20, x), (0x21, y), (0x22, 3)] { reg(&mut c, &mut p, r, &[v]); }
        }
        assert_eq!(p.pixels_written, 40);
    }
}
