/// A DCS display controller (ST77xx and ILI panels) driven over 4-wire SPI with a D/C line: the
/// MIPI DCS commands that place pixels are interpreted (column/page window, RAMWR, MADCTL,
/// COLMOD, inversion, on/off, sleep, software reset, and on the ST7789 RAMCTRL's byte order); the
/// panel-specific porch, gamma and voltage commands are accepted and ignored. The RAM is the controller's, not the glass's — a
/// module's visible window is the board's business.
pub struct DcsPanel {
    pub cols: usize, pub rows: usize,
    /// row-major, `row * cols + col`, RGB565 as the firmware sent it
    pub gram: Vec<u16>,
    pub madctl: u8, pub colmod: u8, pub inverted: bool, pub sleeping: bool, pub on: bool,
    /// RAMCTRL (B0h) second parameter bit 3, ST7789 only: 16-bit pixels arrive low byte first.
    /// Firmware sets it to write a little-endian frame buffer straight out (LVGL without
    /// `LV_COLOR_16_SWAP`); Waveshare's driver for the 1.47" module does (`0xB0: 0x00, 0xE8`).
    pub little_endian: bool,
    ramctrl: bool,
    /// GC9A01 only: B6h's second parameter, bit 5 (SS). At its power-on 0 the round modules show the columns the other way
    /// round. Drivers either set it and leave MADCTL's MX clear (TFT_eSPI) or leave it and set MX (esp_lcd_gc9a01, Adafruit).
    sources: Option<bool>,
    /// Three bytes per pixel. ILI9486 and ILI9488 SPI always, including after an unsupported 0x55 COLMOD;
    /// an 8080 bus while COLMOD's DBI[2:0] is 110.
    spi_rgb666: bool,
    /// On an 8-bit 8080 bus: COLMOD picks two (DBI 101) or three (DBI 110) bytes per pixel
    /// (ILI9341_DS_V1.11 §7.6.3; ILI9488_IDT_V100_20121128 §4.7.3.1, §4.7.3.2).
    parallel: bool,
    pixel_green: Option<u8>,
    /// the D/C line: low = command, high = parameter or pixel data. Idles low, as the GPIO does.
    pub dc: bool,
    cmd: u8, args: [u8; 4], argn: u8,
    x0: u16, x1: u16, y0: u16, y1: u16, xc: u16, yc: u16,
    pixel_hi: Option<u8>,
    read_phase: u8,
    /// RAMWR commands seen
    pub frames: u64,
    pub pixels_written: u64,
    pub resets: u64,
    /// Commands that changed what a board draws from this RAM without writing a pixel: sleep,
    /// display on/off, inversion, MADCTL, and resets that changed them. Kept across resets. A board
    /// adds it to the change counter the page reads, so the page gets the new picture without
    /// waiting for the next drawing.
    pub state_changes: u64,
}

impl DcsPanel {
    /// A controller with `cols` × `rows` of RAM, in its power-on state (asleep, display off,
    /// 18-bit colour, the window the whole RAM).
    pub fn new(cols: usize, rows: usize) -> Self {
        DcsPanel { cols, rows, gram: vec![0; cols * rows], madctl: 0, colmod: 0x66, inverted: false, sleeping: true, on: false, dc: false,
                   little_endian: false, ramctrl: false, sources: None, spi_rgb666: false, parallel: false, pixel_green: None, cmd: 0, args: [0; 4], argn: 0, x0: 0, x1: cols as u16 - 1, y0: 0, y1: rows as u16 - 1, xc: 0, yc: 0,
                   pixel_hi: None, read_phase: 0, frames: 0, pixels_written: 0, resets: 0, state_changes: 0 }
    }
    /// ST7735: 132 × 162 of RAM behind the 0.96" and 1.8" modules.
    pub fn st7735() -> Self { Self::new(132, 162) }
    /// ST7789: 240 × 320 of RAM behind the 1.47", 1.69" and 2.0" modules.
    pub fn st7789() -> Self { let mut p = Self::new(240, 320); p.ramctrl = true; p }
    /// GC9A01: 240 × 240 of RAM, the columns under B6h.
    pub fn gc9a01() -> Self { let mut p = Self::new(240, 240); p.sources = Some(false); p }
    /// ILI9486_SPEC_V001 §7.7.2: SPI RGB666, one component per byte.
    pub fn ili9486() -> Self { let mut p = Self::new(320, 480); p.spi_rgb666 = true; p }
    /// ILI9488_IDT_V100_20121128 §4.7.2.2: SPI RGB666, one component per byte.
    pub fn ili9488() -> Self { let mut p = Self::new(320, 480); p.spi_rgb666 = true; p }
    /// A controller on an 8-bit 8080 bus, in its power-on COLMOD 66h (ILI9341_DS_V1.11 §8.2.33): 18-bit, three bytes.
    pub fn parallel(cols: usize, rows: usize) -> Self { let mut p = Self::new(cols, rows); p.parallel = true; p.spi_rgb666 = true; p }

    /// A hardware or software reset: every register back to power-on, the RAM kept (as on silicon).
    pub fn reset(&mut self) {
        let (gram, resets, dc, ramctrl, parallel) = (std::mem::take(&mut self.gram), self.resets + 1, self.dc, self.ramctrl, self.parallel);
        // a parallel bus is back at COLMOD 66h
        let spi_rgb666 = self.spi_rgb666 || parallel;
        let (shown, state_changes, sources) = (self.shown(), self.state_changes, self.sources.map(|_| false));
        *self = Self::new(self.cols, self.rows);
        self.sources = sources;
        self.gram = gram; self.resets = resets; self.dc = dc; self.ramctrl = ramctrl; self.spi_rgb666 = spi_rgb666; self.parallel = parallel;
        self.state_changes = state_changes + u64::from(self.shown() != shown);
    }

    /// The registers the boards draw from besides the RAM: blank (off or asleep), inversion, MADCTL.
    fn shown(&self) -> (bool, bool, u8) { (!self.on || self.sleeping, self.inverted, self.madctl) }

    /// One byte from the SPI master, a command or data depending on `dc`.
    pub fn byte(&mut self, b: u8) {
        if !self.dc {
            self.cmd = b; self.argn = 0; self.pixel_hi = None; self.pixel_green = None;
            let shown = self.shown();
            match b {
                0x01 => self.reset(),
                0x11 => self.sleeping = false, 0x10 => self.sleeping = true,
                0x20 => self.inverted = false, 0x21 => self.inverted = true,
                0x28 => self.on = false, 0x29 => self.on = true,
                0x2e => { self.xc = self.x0; self.yc = self.y0; self.read_phase = 0; }
                0x2c => { self.xc = self.x0; self.yc = self.y0; self.frames += 1; }
                _ => {}
            }
            // reset() counts its own change
            if b != 0x01 && self.shown() != shown { self.state_changes += 1; }
            return;
        }
        match self.cmd {
            0x2a | 0x2b => {
                if (self.argn as usize) < 4 { self.args[self.argn as usize] = b; self.argn += 1; }
                if self.argn == 4 {
                    let s = u16::from_be_bytes([self.args[0], self.args[1]]);
                    let e = u16::from_be_bytes([self.args[2], self.args[3]]);
                    if self.cmd == 0x2a { self.x0 = s; self.x1 = e; self.xc = s; } else { self.y0 = s; self.y1 = e; self.yc = s; }
                }
            }
            0x36 => { if self.madctl != b { self.madctl = b; self.state_changes += 1; } }
            0x3a => { self.colmod = b; if self.parallel { self.spi_rgb666 = b & 7 == 6; } }
            0xb0 if self.ramctrl => { if self.argn == 1 { self.little_endian = b & 0x08 != 0; } self.argn = self.argn.saturating_add(1); }
            0xb6 if self.sources.is_some() => { if self.argn == 1 { self.sources = Some(b & 0x20 != 0); } self.argn = self.argn.saturating_add(1); }
            // V100 §4.7.2 lists 0x55 but only illustrates RGB666 for SPI; real drivers also
            // use RGB666. Keep 0x55 visible, but do not pretend two-byte SPI pixels work.
            0x2c if self.spi_rgb666 => {
                if self.pixel_hi.is_none() { self.pixel_hi = Some(b); }
                else if self.pixel_green.is_none() { self.pixel_green = Some(b); }
                else if let (Some(r), Some(g)) = (self.pixel_hi.take(), self.pixel_green.take()) {
                    self.write_pixel(((r as u16 & 0xf8) << 8) | ((g as u16 & 0xfc) << 3) | (b as u16 >> 3));
                }
            }
            0x2c => match self.pixel_hi.take() {
                None => self.pixel_hi = Some(b),
                Some(first) => self.write_pixel(if self.little_endian { u16::from_le_bytes([first, b]) } else { u16::from_be_bytes([first, b]) }),
            },
            _ => {}
        }
    }

    fn pixel_index(&self) -> Option<usize> {
        // address counters in the controller's frame; MADCTL MV swaps which counter is "column",
        // MX / MY mirror
        let (mut col, mut row) = (self.xc as usize, self.yc as usize);
        if self.madctl & 0x20 != 0 { std::mem::swap(&mut col, &mut row); }
        if (self.madctl & 0x40 != 0) != (self.sources == Some(false)) { col = self.cols - 1 - col.min(self.cols - 1); }
        if self.madctl & 0x80 != 0 { row = self.rows - 1 - row.min(self.rows - 1); }
        (col < self.cols && row < self.rows).then_some(row * self.cols + col)
    }

    fn write_pixel(&mut self, px: u16) {
        if let Some(i) = self.pixel_index() { self.gram[i] = px; self.pixels_written += 1; }
        self.advance_pixel();
    }

    /// Cardputer ST7789 RAMRD returns two dummy bytes followed by RGB666, matching
    /// `dummy_read_pixel = 16` in [M5GFX 0.3.1's `Panel_ST7789.hpp`](https://github.com/m5stack/M5GFX/blob/0.3.1/src/lgfx/v1/panel/Panel_ST7789.hpp#L30-L35).
    pub fn read_gram_byte(&mut self) -> u8 {
        if self.read_phase < 2 { self.read_phase += 1; return 0; }
        let pixel = self.pixel_index().map_or(0, |i| self.gram[i]);
        let value = match self.read_phase {
            2 => ((pixel >> 11) << 3) as u8,
            3 => (((pixel >> 5) & 63) << 2) as u8,
            _ => ((pixel & 31) << 3) as u8,
        };
        if self.read_phase == 4 { self.advance_pixel(); self.read_phase = 2; }
        else { self.read_phase += 1; }
        value
    }

    fn advance_pixel(&mut self) {
        // advance within the window, x fastest, wrapping to the window's origin
        if self.xc >= self.x1 { self.xc = self.x0; if self.yc >= self.y1 { self.yc = self.y0; } else { self.yc += 1; } } else { self.xc += 1; }
    }

    /// Bounding box of non-zero RAM, `(col0, row0, col1, row1)` — for locating a module's visible window.
    pub fn bbox(&self) -> Option<(usize, usize, usize, usize)> {
        let (mut c0, mut c1, mut r0, mut r1) = (usize::MAX, 0, usize::MAX, 0);
        for r in 0..self.rows { for c in 0..self.cols { if self.gram[r * self.cols + c] != 0 { c0 = c0.min(c); c1 = c1.max(c); r0 = r0.min(r); r1 = r1.max(r); } } }
        if c0 == usize::MAX { None } else { Some((c0, r0, c1, r1)) }
    }

    /// Most common non-zero pixel values (for checking colour decoding).
    pub fn histogram(&self, top: usize) -> Vec<(u16, usize)> {
        let mut m: std::collections::HashMap<u16, usize> = Default::default();
        for &p in &self.gram { if p != 0 { *m.entry(p).or_insert(0) += 1; } }
        let mut v: Vec<(u16, usize)> = m.into_iter().collect(); v.sort_by_key(|a| std::cmp::Reverse(a.1)); v.truncate(top); v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cmd(p: &mut DcsPanel, c: u8, params: &[u8]) { p.dc = false; p.byte(c); p.dc = true; for &b in params { p.byte(b); } }

    #[test]
    fn a_window_fills_x_fastest_and_wraps() {
        let mut p = DcsPanel::new(4, 3);
        cmd(&mut p, 0x2a, &[0, 1, 0, 2]); cmd(&mut p, 0x2b, &[0, 1, 0, 2]);
        cmd(&mut p, 0x2c, &[0, 1, 0, 2, 0, 3, 0, 4, 0, 5]);
        assert_eq!(p.gram, [0, 0, 0, 0, 0, 5, 2, 0, 0, 3, 4, 0]);
        assert_eq!((p.frames, p.pixels_written, p.bbox()), (1, 5, Some((1, 1, 2, 2))));
    }

    #[test]
    fn ramrd_keeps_the_window_and_byte_phase_across_reads() {
        let mut p = DcsPanel::st7789();
        cmd(&mut p, 0x36, &[0x20]);
        cmd(&mut p, 0x2a, &[0, 20, 0, 21]);
        cmd(&mut p, 0x2b, &[0, 8, 0, 8]);
        cmd(&mut p, 0x2c, &[0xf8, 0x01, 0x07, 0xe3]);
        cmd(&mut p, 0x2e, &[]);
        let bytes: Vec<_> = (0..11).map(|_| p.read_gram_byte()).collect();
        assert_eq!(bytes, [0, 0, 248, 0, 8, 0, 252, 24, 248, 0, 8]);
    }

    #[test]
    fn madctl_mirrors_and_swaps_axes() {
        let mut p = DcsPanel::new(3, 2);
        cmd(&mut p, 0x36, &[0xc0]);                       // MX | MY
        cmd(&mut p, 0x2a, &[0, 0, 0, 0]); cmd(&mut p, 0x2b, &[0, 0, 0, 0]); cmd(&mut p, 0x2c, &[0, 7]);
        assert_eq!(p.gram[3 + 2], 7, "row 1, col 2");
        cmd(&mut p, 0x36, &[0x20]);                       // MV: the column counter walks rows
        cmd(&mut p, 0x2a, &[0, 1, 0, 1]); cmd(&mut p, 0x2b, &[0, 2, 0, 2]); cmd(&mut p, 0x2c, &[0, 9]);
        assert_eq!(p.gram[3 + 2], 9, "row 1, col 2");
    }

    /// The same first pixel upright by both ways the drivers have, and mirrored by neither or both.
    #[test]
    fn gc9a01_columns_follow_b6h_and_mx() {
        for (ss, madctl, col) in [(0x20, 0x08, 0), (0x00, 0x48, 0), (0x00, 0x08, 239), (0x20, 0x48, 239)] {
            let mut p = DcsPanel::gc9a01();
            cmd(&mut p, 0xb6, &[0x00, ss]); cmd(&mut p, 0x36, &[madctl]); cmd(&mut p, 0x2c, &[0, 7]);
            assert_eq!(p.gram.iter().position(|&px| px == 7), Some(col), "B6h {ss:#x}, MADCTL {madctl:#x}");
            cmd(&mut p, 0x01, &[]); cmd(&mut p, 0x2c, &[0, 9]);
            assert_eq!(p.gram[239], 9, "a reset puts B6h back");
        }
    }

    #[test]
    fn reset_keeps_the_ram_and_the_dc_line() {
        let mut p = DcsPanel::st7735();
        cmd(&mut p, 0x11, &[]); cmd(&mut p, 0x36, &[0x08]); cmd(&mut p, 0x3a, &[0x05]); cmd(&mut p, 0x2c, &[0xab, 0xcd]);
        assert!(!p.sleeping && p.madctl == 0x08 && p.colmod == 0x05);
        cmd(&mut p, 0x01, &[]);
        assert!(p.sleeping && p.madctl == 0 && p.colmod == 0x66 && p.dc && p.resets == 1);
        assert_eq!((p.gram[0], p.cols, p.rows), (0xabcd, 132, 162));
    }

    #[test]
    fn state_changes_count_what_the_boards_draw_from_besides_the_ram() {
        let mut p = DcsPanel::st7789();
        let mut seen = Vec::new();
        for (c, params) in [(0x29, &[][..]), (0x11, &[]), (0x11, &[]), (0x21, &[]), (0x21, &[]), (0x36, &[0x08]), (0x36, &[0x08]),
                            (0x3a, &[0x55]), (0x2c, &[0x12, 0x34]), (0x28, &[]), (0x10, &[]), (0x20, &[])] {
            cmd(&mut p, c, params);
            seen.push(p.state_changes);
        }
        // on while asleep, repeats, COLMOD and pixels move nothing
        assert_eq!(seen, [0, 1, 1, 2, 2, 3, 3, 3, 3, 4, 4, 5]);
        cmd(&mut p, 0x36, &[0x60]);
        cmd(&mut p, 0x01, &[]);
        assert_eq!(p.state_changes, 7, "a reset back to MADCTL 0 counts once, and the count is kept");
        p.reset();
        assert_eq!(p.state_changes, 7, "a reset that changes none of them counts nothing");
    }

    #[test]
    fn ili9486_spi_rgb666_clips_window() {
        let mut p = DcsPanel::ili9486();
        assert_eq!((p.cols, p.rows), (320, 480));
        cmd(&mut p, 0x3a, &[0x55]); cmd(&mut p, 0x11, &[]); cmd(&mut p, 0x29, &[]);
        cmd(&mut p, 0x2a, &[1, 0x3f, 1, 0x40]); cmd(&mut p, 0x2b, &[1, 0xdf, 1, 0xdf]);
        cmd(&mut p, 0x2c, &[0xf8, 0, 0, 0, 0xfc, 0]);
        assert_eq!(p.gram[320 * 480 - 1], 0xf800);
        assert_eq!(p.pixels_written, 1);
    }

    #[test]
    fn command_discards_partial_rgb666_pixel() {
        for mut p in [DcsPanel::ili9486(), DcsPanel::ili9488()] {
            cmd(&mut p, 0x2c, &[0xf8, 0xfc]);
            cmd(&mut p, 0x36, &[0]);
            cmd(&mut p, 0x2c, &[0, 0, 0xf8]);
            assert_eq!(p.pixels_written, 1);
            assert_eq!(p.gram[0], 0x001f);
        }
    }

    #[test]
    fn ili9488_spi_rgb666_and_reset() {
        let mut p = DcsPanel::ili9488();
        assert_eq!((p.cols, p.rows), (320, 480));
        cmd(&mut p, 0x3a, &[0x66]); cmd(&mut p, 0x2c, &[0xfc, 0x80]);
        assert_eq!(p.pixels_written, 0);
        p.byte(0x04); p.byte(0); p.byte(0xfc); p.byte(0);
        assert_eq!(&p.gram[..2], &[0xfc00, 0x07e0]);
        cmd(&mut p, 0x3a, &[0x55]); cmd(&mut p, 0x2c, &[0, 0, 0xfc]);
        assert_eq!((p.colmod, p.gram[0]), (0x55, 0x001f));
        cmd(&mut p, 0x2c, &[0xff]); cmd(&mut p, 0x01, &[]);
        cmd(&mut p, 0x2c, &[0xfc, 0, 0]);
        assert_eq!((p.colmod, p.gram[0], p.resets), (0x66, 0xf800, 1));
    }

    /// On an 8-bit 8080 bus COLMOD picks the pixel width, where SPI ILI9486/ILI9488 stay at three bytes.
    #[test]
    fn a_parallel_bus_takes_colmods_pixel_width() {
        let mut p = DcsPanel::parallel(320, 480);
        cmd(&mut p, 0x2c, &[0xfc, 0, 0]);
        assert_eq!(p.gram[0], 0xf800, "power-on COLMOD 66h: three bytes");
        cmd(&mut p, 0x3a, &[0x55]); cmd(&mut p, 0x2c, &[0x07, 0xe0, 0x00, 0x1f]);
        assert_eq!(&p.gram[..2], &[0x07e0, 0x001f], "COLMOD 55h: two bytes");
        cmd(&mut p, 0x01, &[]); cmd(&mut p, 0x2c, &[0, 0xfc, 0]);
        assert_eq!((p.colmod, p.gram[0]), (0x66, 0x07e0), "a reset is back at 66h");
        cmd(&mut p, 0x3a, &[0x66]); cmd(&mut p, 0x2c, &[0, 0, 0xf8]);
        assert_eq!((p.gram[0], p.pixels_written), (0x001f, 2), "the count restarts at the reset");
    }

    /// RAMCTRL's endian bit, as Waveshare's ST7789 driver sets it (`0xB0: 0x00, 0xE8`): pixels
    /// then arrive low byte first. Only the ST7789 has the command, and a reset clears it.
    #[test]
    fn st7789_ramctrl_selects_the_pixel_byte_order() {
        let mut p = DcsPanel::st7789();
        cmd(&mut p, 0x2a, &[0, 0, 0, 1]); cmd(&mut p, 0x2b, &[0, 0, 0, 0]);
        cmd(&mut p, 0x2c, &[0x07, 0xe0]);
        assert_eq!(p.gram[0], 0x07e0, "power-on: high byte first");
        cmd(&mut p, 0xb0, &[0x00, 0xe8]);
        cmd(&mut p, 0x2a, &[0, 0, 0, 1]); cmd(&mut p, 0x2c, &[0xe0, 0x07, 0x07, 0xe0]);
        assert_eq!((p.gram[0], p.gram[1]), (0x07e0, 0xe007), "low byte first: the same green, and what high-byte-first data turns into");
        cmd(&mut p, 0xb0, &[0x00, 0xe0]);
        cmd(&mut p, 0x2a, &[0, 0, 0, 1]); cmd(&mut p, 0x2c, &[0x07, 0xe0]);
        assert_eq!(p.gram[0], 0x07e0, "the bit cleared again");
        cmd(&mut p, 0xb0, &[0x00, 0xe8]); cmd(&mut p, 0x01, &[]);
        assert!(!p.little_endian, "software reset: back to power-on");

        let mut other = DcsPanel::st7735();
        cmd(&mut other, 0xb0, &[0x00, 0xe8]);
        assert!(!other.little_endian, "0xB0 is not RAMCTRL on the ST7735");
    }
}
