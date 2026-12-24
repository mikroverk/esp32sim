//! SSD1351 128×128 colour OLED controller on 4-wire SPI: its commands, 18-bit GDDRAM and what the glass shows.
//!
//! Facts are from Solomon Systech SSD1351 Rev 1.5 (Jan 2011). It is not a MIPI DCS panel: a command byte goes
//! out with D/C low and its parameters with D/C high (Table 9-1), so a byte with D/C high always belongs to the
//! last command, and one that command does not take is dropped. CS may rise between them (TFT_eSPI does that).
//!
//! `visible` is the glass with the panel's flex tail at the bottom: SEG0 at the left, COM0 on the bottom line and
//! the highest COM on the top one (ER-OLED015-1C drawing, "Column 1" = SA0, "Row 1" = COM127; a 128×96 glass
//! has COM0..95, the lines Adafruit_SSD1351's start line of 96 shows). SA is red. That is upright at rotation 0 of
//! Adafruit_SSD1351, TFT_eSPI and Arduino_SSD1351, which set A0h to 74h.
//!
//! The re-map bits are "Display RAM to Panel" settings (Table 9-1), so a change turns the stored picture at once.
//! Not modelled: contrast, clocks, pre-charge and the grey scale table (taken, no effect on the frame), the
//! COM split of A0h A[5] (the libraries all set it, as these panels need), horizontal scroll (96h/9Eh/9Fh, which
//! none of those libraries send) and reads, which the serial interface does not have (Table 8-2).

pub const COLS: usize = 128;
pub const ROWS: usize = 128;

pub struct Ssd1351 {
    /// One word per pixel, as the 65k format carries it: colour C in the top 5 bits, B, then A (Table 8-8).
    /// The GDDRAM has 6 bits of each; the lowest one of A and C does not reach an RGB565 frame.
    pub gram: Vec<u16>,
    height: usize,
    /// The D/C line: low = command, high = parameter or pixel data. Idles low, as the GPIO does.
    pub dc: bool,
    command: u8,
    /// Bytes taken with D/C high since the command or, for 5Ch, since the last whole pixel.
    count: usize,
    pixel: [u8; 3],
    /// 15h and 75h: start and end address, and the pointer they reset.
    cols: (u8, u8), rows: (u8, u8), x: u8, y: u8,
    shown: Shown,
    /// FDh: 16h locks every command but FDh 12h; B1h opens A2h, B1h, B3h, BBh, BEh and C1h.
    locked: bool, extended: bool,
    pub pixels_written: u64, pub frames: u64, pub state_changes: u64,
}

/// The registers that decide what the glass shows of the GDDRAM.
#[derive(Clone, Copy, PartialEq)]
struct Shown { on: bool, mode: u8, remap: u8, start: u8, offset: u8, mux: u8 }

impl Ssd1351 {
    /// `height` is the glass: 128 or 96 lines.
    pub fn new(height: usize) -> Self {
        Ssd1351 {
            gram: vec![0; COLS * ROWS], height: height.min(ROWS), dc: false, command: 0, count: 0, pixel: [0; 3],
            cols: (0, 127), rows: (0, 127), x: 0, y: 0,
            // §8.2 and the [reset] values of Table 9-1: display off, and a display offset of 60h.
            shown: Shown { on: false, mode: 0xa6, remap: 0x20, start: 0, offset: 0x60, mux: 127 },
            locked: false, extended: false, pixels_written: 0, frames: 0, state_changes: 0,
        }
    }

    /// RES# low (§8.2). The GDDRAM is not on its list, so it keeps its contents.
    pub fn reset(&mut self) {
        *self = Ssd1351 {
            gram: std::mem::take(&mut self.gram), dc: self.dc, pixels_written: self.pixels_written, frames: self.frames,
            state_changes: self.state_changes + 1, ..Self::new(self.height)
        };
    }

    /// One byte from the SPI master.
    pub fn byte(&mut self, b: u8) {
        if self.dc && self.command == 0x5c { return self.ram_byte(b); }
        let before = self.shown;
        if self.dc { self.parameter(b); } else { self.command(b); }
        if self.shown != before { self.state_changes += 1; }
    }

    fn command(&mut self, b: u8) {
        // §10.1.23: locked, it answers to nothing but FDh. 00h is no command, so its bytes go nowhere.
        self.command = if self.locked && b != 0xfd { 0 } else { b };
        self.count = 0;
        match self.command {
            0x5c => self.frames += 1,
            0xa4..=0xa7 => self.shown.mode = b,
            0xae | 0xaf => self.shown.on = b == 0xaf,
            _ => {}
        }
    }

    fn parameter(&mut self, b: u8) {
        let n = self.count;
        self.count = n.saturating_add(1);
        let low = b & 0x7f;
        match (self.command, n) {
            (0x15, 0) => { self.cols.0 = low; self.x = low; }
            (0x15, 1) => self.cols.1 = low,
            (0x75, 0) => { self.rows.0 = low; self.y = low; }
            (0x75, 1) => self.rows.1 = low,
            (0xa0, 0) => self.shown.remap = b,
            (0xa1, 0) => self.shown.start = low,
            (0xa2, 0) if self.extended => self.shown.offset = low,
            // 16 to 128 lines; a smaller ratio is out of the command's range.
            (0xca, 0) if low >= 15 => self.shown.mux = low,
            (0xfd, 0) => match b {
                0x12 => self.locked = false,
                _ if self.locked => {}
                0x16 => self.locked = true,
                0xb0 | 0xb1 => self.extended = b == 0xb1,
                _ => {}
            },
            _ => {}
        }
    }

    /// Write RAM data (Table 8-8, 8-bit bus): two bytes a pixel in 65k colour, three 6-bit ones in 262k.
    fn ram_byte(&mut self, b: u8) {
        self.pixel[self.count] = b;
        self.count += 1;
        let wide = self.shown.remap & 0x80 != 0;
        if self.count < if wide { 3 } else { 2 } { return; }
        self.count = 0;
        let [p, q, r] = self.pixel.map(u16::from);
        let word = if wide { (p & 0x3e) << 10 | (q & 0x3f) << 5 | (r & 0x3e) >> 1 } else { p << 8 | q };
        self.gram[usize::from(self.y) * COLS + usize::from(self.x)] = word;
        self.pixels_written += 1;
        // §10.1.5 A[0]: along the row or down the column, then on to the next line of the window (Figure 10-1).
        if self.shown.remap & 1 == 0 {
            if step(&mut self.x, self.cols) { step(&mut self.y, self.rows); }
        } else if step(&mut self.y, self.rows) { step(&mut self.x, self.cols); }
    }

    pub fn on(&self) -> bool { self.shown.on }
    pub fn remap(&self) -> u8 { self.shown.remap }
    /// Changes whenever the frame may have.
    pub fn version(&self) -> u64 { self.pixels_written + self.state_changes }
    /// The glass, in pixels.
    pub fn size(&self) -> (usize, usize) { (COLS, self.height) }

    /// What the glass shows, RGB565, top line first.
    pub fn visible(&self) -> Vec<u16> {
        let s = self.shown;
        let mut out = vec![0; COLS * self.height];
        if !s.on { return out; }
        for (y, line) in out.as_chunks_mut::<COLS>().0.iter_mut().enumerate() {
            // A[4] scans COM[N-1] to COM0; offset and MUX ratio then pick the line of the scan that a COM
            // shows, if any (Figures 10-5 and 10-6). Inferred: the order of the two with the scan reversed, which
            // this datasheet does not draw, is the SSD1306's (Rev 1.1, Table 10-2).
            let com = (self.height - 1 - y) as u8;
            let com = if s.remap & 0x10 != 0 { s.mux.wrapping_sub(com) } else { com };
            let scan = com.wrapping_add(s.offset) & 0x7f;
            if scan > s.mux { continue; }
            let row = &self.gram[usize::from((scan + s.start) & 0x7f) * COLS..][..COLS];
            for (x, out) in line.iter_mut().enumerate() {
                let w = row[if s.remap & 2 != 0 { COLS - 1 - x } else { x }];
                // A[2] = 1 swaps the colours to C, B, A, which puts C, the first bits on the wire, on the red SA.
                let w = if s.remap & 4 != 0 { w } else { w << 11 | w & 0x07e0 | w >> 11 };
                *out = match s.mode { 0xa4 => 0, 0xa5 => 0xffff, 0xa7 => !w, _ => w };
            }
        }
        out
    }
}

/// Move an address one up within its window, and from the end back to the start. Returns whether it wrapped.
fn step(a: &mut u8, (start, end): (u8, u8)) -> bool {
    let wrapped = *a == end;
    *a = if wrapped { start } else { (*a + 1) & 0x7f };
    wrapped
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command with D/C low, its parameters or pixels with D/C high.
    fn send(p: &mut Ssd1351, cmd: u8, data: &[u8]) { p.dc = false; p.byte(cmd); p.dc = true; for &b in data { p.byte(b); } }

    /// Adafruit_SSD1351 1.3.4 `initList`, then `setRotation(r)`. TFT_eSPI sends the same values.
    fn adafruit(height: u8, r: u8) -> Ssd1351 {
        let mut p = Ssd1351::new(height.into());
        for (cmd, data) in [(0xfd, &[0x12][..]), (0xfd, &[0xb1]), (0xae, &[]), (0xb3, &[0xf1]), (0xca, &[127]), (0xa2, &[0]), (0xb5, &[0]),
            (0xab, &[1]), (0xb1, &[0x32]), (0xbe, &[5]), (0xa6, &[]), (0xc1, &[0xc8, 0x80, 0xc8]), (0xc7, &[0x0f]), (0xb4, &[0xa0, 0xb5, 0x55]),
            (0xb6, &[1]), (0xaf, &[])] { send(&mut p, cmd, data); }
        rotate(&mut p, height, r);
        p
    }
    fn rotate(p: &mut Ssd1351, height: u8, r: u8) {
        send(p, 0xa0, &[[0x74, 0x77, 0x66, 0x65][usize::from(r)]]);
        send(p, 0xa1, &[if r < 2 { height } else { 0 }]);
    }

    /// `setAddrWindow` (which swaps the axes at odd rotations) and the pixels.
    fn window(p: &mut Ssd1351, r: u8, x: u8, y: u8, w: u8, h: u8, pixels: &[u16]) {
        let (mut a, mut b) = ([x, x + w - 1], [y, y + h - 1]);
        if r & 1 != 0 { std::mem::swap(&mut a, &mut b); }
        send(p, 0x15, &a);
        send(p, 0x75, &b);
        send(p, 0x5c, &pixels.iter().flat_map(|c| c.to_be_bytes()).collect::<Vec<_>>());
    }

    fn lit(p: &Ssd1351) -> Vec<(usize, usize, u16)> {
        p.visible().iter().enumerate().filter(|e| *e.1 != 0).map(|(i, &c)| (i % COLS, i / COLS, c)).collect()
    }

    /// A 3×2 block with six colours at (5, 1), on both glasses at every rotation: turned a quarter clockwise each time.
    #[test]
    fn every_library_rotation_turns_the_picture_clockwise() {
        let c = [0xf800, 0x07e0, 0x001f, 0xffe0, 0x1234, 0xffff];
        for height in [128u8, 96] {
            for r in 0..4 {
                let mut p = adafruit(height, r);
                window(&mut p, r, 5, 1, 3, 2, &c);
                let (w, h) = (127, usize::from(height) - 1);
                let mut want: Vec<_> = (0..6).map(|i| {
                    let (x, y) = (5 + i % 3, 1 + i / 3);
                    let (gx, gy) = [(x, y), (w - y, x), (w - x, h - y), (y, h - x)][usize::from(r)];
                    (gx, gy, c[i])
                }).collect();
                want.sort_by_key(|&(x, y, _)| (y, x));
                assert_eq!(lit(&p), want, "{height} lines, rotation {r}");
                assert_eq!((p.pixels_written, p.frames), (6, 1));
            }
        }
    }

    /// Figure 10-1: the pointer stays in the window, and past the last pixel returns to the first.
    #[test]
    fn the_window_wraps_in_both_increment_modes() {
        for (remap, want) in [(0x74, [[5, 2], [3, 4]]), (0x75, [[5, 3], [2, 4]])] {
            let mut p = adafruit(128, 0);
            send(&mut p, 0xa0, &[remap]);
            window(&mut p, 0, 126, 126, 2, 2, &[1, 2, 3, 4, 5]);
            assert_eq!([[126, 126], [127, 126], [126, 127], [127, 127]].map(|[x, y]| p.gram[y * COLS + x]), [want[0][0], want[0][1], want[1][0], want[1][1]]);
            assert_eq!(p.gram.iter().filter(|&&w| w != 0).count(), 4);
        }
        // 15h and 75h reset only their own pointer, and bit 7 of an address is "don't care".
        let mut p = adafruit(128, 0);
        send(&mut p, 0x15, &[0x80 | 9, 0x80 | 10]);
        send(&mut p, 0x75, &[0x80 | 3, 0x80 | 4]);
        send(&mut p, 0x5c, &[0, 1, 0, 2, 0, 3]);
        send(&mut p, 0x15, &[20, 21]);
        send(&mut p, 0x5c, &[0, 4]);
        assert_eq!([(9, 3), (10, 3), (9, 4), (20, 4)].map(|(x, y)| p.gram[y * COLS + x]), [1, 2, 3, 4]);
    }

    /// Ucglib `ucg_dev_ssd1351_18x128x128_ilsoft` sets A0h to B4h and sends each 6-bit colour in its own byte, red first.
    #[test]
    fn colour_order_and_both_depths() {
        let mut p = adafruit(128, 0);
        send(&mut p, 0xa0, &[0xb4]);
        window(&mut p, 0, 0, 0, 4, 1, &[]);
        send(&mut p, 0x5c, &[63, 0, 0, 0, 63, 0, 0, 0, 63, 0xc0 | 2, 0xc0 | 1, 0xc0 | 2]);
        assert_eq!(p.visible()[..4], [0xf800, 0x07e0, 0x001f, 0x0821], "D7 and D6 are not used");
        send(&mut p, 0xa0, &[0xf4]);
        window(&mut p, 0, 0, 0, 1, 1, &[]);
        send(&mut p, 0x5c, &[0, 63, 0]);
        assert_eq!(p.visible()[0], 0x07e0, "11b on an 8-bit bus is the same format");
        // 00b and 01b are both 65k. A[2] = 0 puts colour A, the last bits on the wire, on the red segment.
        for (remap, red) in [(0x34, 0xf800), (0x74, 0xf800), (0x70, 0x001f)] {
            send(&mut p, 0xa0, &[remap]);
            window(&mut p, 0, 0, 0, 2, 1, &[red, 0x07e0]);
            assert_eq!(p.visible()[..2], [0xf800, 0x07e0], "A0h {remap:02x}");
        }
        // A command drops half a pixel.
        send(&mut p, 0x5c, &[0xff]);
        window(&mut p, 0, 0, 0, 1, 1, &[0x1234]);
        assert_eq!(p.gram[0], 0x1234);
    }

    /// Figures 10-5 and 10-6, read as the RAM row on each COM (COM0 is the bottom line of the glass).
    #[test]
    fn start_line_offset_and_mux_ratio_follow_the_datasheet_figures() {
        let coms = |remap: u8, mux: u8, offset: u8, start: u8| {
            let mut p = adafruit(128, 0);
            for (cmd, v) in [(0xa0, remap), (0xca, mux - 1), (0xa2, offset), (0xa1, start)] { send(&mut p, cmd, &[v]); }
            for row in 0..ROWS { p.gram[row * COLS] = row as u16 + 1; }
            let glass = p.visible();
            move |com: usize| glass[(127 - com) * COLS].checked_sub(1)
        };
        let c = coms(0x64, 128, 0, 28);
        assert_eq!([c(0), c(99), c(100), c(127)], [Some(28), Some(127), Some(0), Some(27)]);
        let c = coms(0x64, 100, 0, 0);
        assert_eq!([c(0), c(99), c(100), c(127)], [Some(0), Some(99), None, None]);
        let c = coms(0x64, 96, 32, 0);
        assert_eq!([c(0), c(63), c(64), c(95), c(96), c(127)], [Some(32), Some(95), None, None, Some(0), Some(31)]);
        // A[4]: COM[N-1] to COM0, N the MUX ratio.
        let c = coms(0x74, 100, 0, 0);
        assert_eq!([c(99), c(0), c(100)], [Some(0), Some(99), None]);
        let c = coms(0x74, 128, 8, 0);
        assert_eq!([c(127), c(8), c(7), c(0)], [Some(8), Some(127), Some(0), Some(7)], "SSD1306 Table 10-2, 64/8/0 remapped");
        // A ratio under 16 is out of range.
        let mut p = adafruit(128, 0);
        send(&mut p, 0xca, &[14]);
        p.gram.fill(1);
        assert!(p.visible().iter().all(|&w| w == 1));
        send(&mut p, 0xca, &[15]);
        assert_eq!(p.visible().iter().filter(|&&w| w == 1).count(), 16 * COLS);
    }

    #[test]
    fn display_modes_and_sleep() {
        let mut p = adafruit(128, 0);
        window(&mut p, 0, 0, 0, 1, 1, &[0xf81e]);
        for (cmd, want) in [(0xa7, (0x07e1, 0xffff)), (0xa5, (0xffff, 0xffff)), (0xa4, (0, 0)), (0xa6, (0xf81e, 0)), (0xae, (0, 0)), (0xaf, (0xf81e, 0))] {
            let version = p.version();
            send(&mut p, cmd, &[]);
            assert_eq!((p.visible()[0], p.visible()[1]), want, "{cmd:02x}");
            assert_eq!(p.version(), version + 1);
            send(&mut p, cmd, &[]);
            assert_eq!(p.version(), version + 1, "the same setting again changes nothing");
        }
        assert!(p.on());
        // The GDDRAM takes writes while the display is off.
        send(&mut p, 0xae, &[]);
        window(&mut p, 0, 1, 0, 1, 1, &[0x07e0]);
        assert!(!p.on() && p.visible().iter().all(|&w| w == 0));
        send(&mut p, 0xaf, &[]);
        assert_eq!(p.visible()[1], 0x07e0);
    }

    #[test]
    fn reset_values_and_the_command_locks() {
        // Table 9-1: off, A2h = 60h, so COM0 shows row 96 and the bottom of the unmapped glass row 0 at COM32.
        let mut p = Ssd1351::new(128);
        assert!(!p.on());
        p.gram[0] = 0x0020;
        send(&mut p, 0xaf, &[]);
        assert_eq!(lit(&p), [(0, 127 - 32, 0x0020)]);
        // A2h stays shut until FDh B1h.
        send(&mut p, 0xa2, &[0]);
        assert_eq!(lit(&p)[0].1, 95);
        send(&mut p, 0xfd, &[0xb1]);
        send(&mut p, 0xa2, &[0]);
        assert_eq!(lit(&p)[0].1, 127);
        send(&mut p, 0xfd, &[0xb0]);
        send(&mut p, 0xa2, &[5]);
        assert_eq!(lit(&p)[0].1, 127);
        // Locked: no command, parameter or pixel gets in, not even FDh B1h, until FDh 12h.
        send(&mut p, 0xfd, &[0x16]);
        for (cmd, data) in [(0xae, &[][..]), (0xa1, &[7]), (0x5c, &[0xff, 0xff]), (0xfd, &[0xb1])] { send(&mut p, cmd, data); }
        assert_eq!((lit(&p), p.pixels_written), (vec![(0, 127, 0x0020)], 0));
        send(&mut p, 0xfd, &[0x12]);
        send(&mut p, 0xa2, &[5]);
        assert_eq!(lit(&p)[0].1, 127, "B1h was not taken while locked");
        send(&mut p, 0xae, &[]);
        assert!(!p.on());
        // RES#: registers back to these values, the GDDRAM kept.
        let mut p = adafruit(96, 0);
        window(&mut p, 0, 0, 0, 1, 1, &[0xf800]);
        send(&mut p, 0x5c, &[0xaa]);
        let version = p.version();
        p.reset();
        assert!(!p.on() && p.version() > version);
        assert_eq!((p.gram[0], p.remap(), p.size()), (0xf800, 0x20, (128, 96)));
        p.byte(0xbb);
        assert_eq!((p.gram[0], p.pixels_written), (0xf800, 1), "5Ch is needed again");
    }

    /// Whatever a command does not take is dropped, the 63 bytes of the grey scale table (B8h) and an unknown command's included.
    #[test]
    fn other_commands_and_extra_bytes_leave_the_picture_alone() {
        let mut p = adafruit(128, 0);
        window(&mut p, 0, 3, 4, 2, 2, &[0xf800, 0x07e0, 0x001f, 0xffff]);
        let (glass, version) = (p.visible(), p.version());
        for cmd in (0..=0xffu8).filter(|c| ![0x5c, 0xa0, 0xa1, 0xa2, 0xa4, 0xa5, 0xa6, 0xa7, 0xae, 0xaf, 0xca, 0xfd].contains(c)) { send(&mut p, cmd, &[0xa5; 80]); }
        send(&mut p, 0xa0, &[0x74, 0, 0]);
        send(&mut p, 0xa1, &[0, 9]);
        send(&mut p, 0xa2, &[0, 9]);
        send(&mut p, 0xca, &[127, 15]);
        send(&mut p, 0xfd, &[0x12, 0x16]);
        assert!(p.visible() == glass && p.version() == version);
        window(&mut p, 0, 0, 0, 1, 1, &[0x1234]);
        assert_eq!(p.visible()[0], 0x1234);
        // With D/C stuck low, a whole init and picture are commands without parameters: nothing is drawn.
        let mut p = Ssd1351::new(128);
        for b in [0xfd, 0x12, 0xfd, 0xb1, 0xa0, 0x74, 0x15, 0, 127, 0x75, 0, 127, 0xaf, 0x5c, 0xf8, 0, 0xf8, 0] { p.byte(b); }
        assert_eq!((p.pixels_written, lit(&p)), (0, vec![]));
    }

    /// Upside-down windows run on past column 127 to 0 and never leave the GDDRAM.
    #[test]
    fn any_window_stays_inside_the_ram() {
        let mut p = adafruit(128, 1);
        send(&mut p, 0x15, &[127, 0]);
        send(&mut p, 0x75, &[126, 1]);
        send(&mut p, 0x5c, &[0xff; 2 * 5000]);
        assert_eq!((p.pixels_written, p.gram.iter().filter(|&&w| w != 0).count()), (5000, 8));
    }
}
