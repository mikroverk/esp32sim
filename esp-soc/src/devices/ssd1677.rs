//! Solomon Systech SSD1677 e-paper controller with the 4.26" GDEQ0426T82 glass (800x480, black and
//! white), read from the SSD1677 datasheet Rev 1.0 (Nov 2018) and GoodDisplay's GDEQ0426T82
//! specification.
//!
//! * RAM: two planes of 960x680 bits (section 6.5), black/white (0x24) and red (0x26). In the
//!   black/white plane 1 is white. On this glass the red plane holds the previous picture, for the
//!   partial waveform, and never shows.
//! * Addressing (sections 8.2 to 8.6): 0x11 picks X/Y up or down and which one steps first; 0x44 and
//!   0x4E take X as 10-bit pixel positions, of which the RAM uses whole bytes; 0x45 and 0x4F take Y.
//!   The counter wraps inside the window.
//! * 0x20 runs the sequence set by 0x22. Only a sequence with the DISPLAY bit (0x04) changes the
//!   glass: the picture is taken from RAM when it starts and shows when BUSY falls. 0x08 picks
//!   display mode 2 (partial). 0x21 can show the black/white plane inverted or as 0.
//! * BUSY is high while a sequence or SWRESET (0x12) runs, and in deep sleep (0x10), which only a
//!   low pulse on RES# ends. Rev 1.0 specifies 0x00 normal and 0x03 deep sleep and says RAM cannot
//!   be retained in deep sleep. This model keeps RAM and also accepts GxEPD2's 0x01 as sleep.
//! * The glass has its gates bottom up: its top line is gate 479. TB = 1 in 0x01 is reserved, so
//!   drivers (GxEPD2 `GxEPD2_426_GDEQ0426T82`, Waveshare `epd4in26`) write Y downwards instead.
//!
//! Not modelled: 4 grey levels and any other loaded waveform (0x32), the red pigment of three-colour
//! glass, dithering (0x25, 0x4D), pattern fill (0x46, 0x47), reads, the temperature sensor, and the
//! flashing during a refresh. 0x01 (MUX, gate order) has no effect.

/// The GDEQ0426T82 glass.
pub const SSD1677_WIDTH: usize = 800;
pub const SSD1677_HEIGHT: usize = 480;
/// RAM bytes per gate line, and gate lines (section 6.5).
const STRIDE: usize = 960 / 8;
const GATES: usize = 680;

/// BUSY times in microseconds. Power on/off, partial and fast full are GxEPD2 1.6.9's measurements;
/// a full refresh that senses the temperature is the panel specification's (section 7.1, 23 C).
const POWER_ON_US: u64 = 84_000;
const POWER_OFF_US: u64 = 139_000;
const FAST_FULL_US: u64 = 1_567_000;
const SENSED_FULL_US: u64 = 4_000_000;
const PARTIAL_US: u64 = 500_000;
/// SWRESET and sequences that only load the temperature or the waveform.
const SHORT_US: u64 = 1_000;

pub struct Ssd1677 {
    /// D/C#: low for a command byte.
    pub dc: bool,
    clock_hz: u64,
    now: u64,
    reset_low: bool,
    sleeping: bool,
    busy_until: Option<u64>,
    /// The picture a running refresh will show.
    pending: Option<Vec<u16>>,
    glass: Vec<u16>,
    /// 0x24 black/white, 0x26 red.
    ram: [Vec<u8>; 2],
    command: u8,
    args: [u8; 4],
    nargs: usize,
    /// Registers: data entry mode, X (bytes) and Y windows and counters, 0x22 and 0x21.
    entry: u8,
    xwin: (usize, usize), ywin: (usize, usize),
    x: usize, y: usize,
    sequence: u8,
    ram_option: u8,
    /// Finished refreshes, and RAM bytes written.
    pub refreshes: u64,
    pub bytes_written: u64,
}

impl Ssd1677 {
    pub fn new(clock_hz: u64) -> Self {
        let mut chip = Ssd1677 {
            dc: false, clock_hz, now: 0, reset_low: false, sleeping: false, busy_until: None, pending: None,
            glass: vec![0xffff; SSD1677_WIDTH * SSD1677_HEIGHT], ram: [vec![0xff; STRIDE * GATES], vec![0; STRIDE * GATES]],
            command: 0, args: [0; 4], nargs: 0, entry: 0, xwin: (0, 0), ywin: (0, 0), x: 0, y: 0, sequence: 0, ram_option: 0,
            refreshes: 0, bytes_written: 0,
        };
        chip.reset_registers();
        chip
    }

    fn reset_registers(&mut self) {
        self.command = 0;
        self.entry = 3;
        self.xwin = (0, STRIDE - 1);
        self.ywin = (0, GATES - 1);
        (self.x, self.y) = (0, 0);
        self.sequence = 0xff;
        self.ram_option = 0;
    }

    /// The BUSY output.
    pub fn busy(&self) -> bool { self.busy_until.is_some() || self.sleeping }
    pub fn sleeping(&self) -> bool { self.sleeping }
    /// When BUSY falls, while a sequence runs.
    pub fn next_deadline(&self) -> Option<u64> { self.busy_until }

    pub fn advance_to(&mut self, cycle: u64) {
        self.now = self.now.max(cycle);
        if self.busy_until.is_some_and(|at| at <= self.now) {
            self.busy_until = None;
            if let Some(picture) = self.pending.take() { self.glass = picture; self.refreshes += 1; }
        }
    }

    fn start(&mut self, us: u64) { self.busy_until = Some(self.now + (us * self.clock_hz).div_ceil(1_000_000).max(1)); }

    /// RES#: low stops a running sequence, and the rising edge restarts the controller.
    pub fn reset(&mut self, level: bool) {
        if !level { self.busy_until = None; self.pending = None; }
        else if self.reset_low { self.sleeping = false; self.reset_registers(); }
        self.reset_low = !level;
    }

    /// One byte from SPI, a command or data by D/C#.
    pub fn byte(&mut self, b: u8) {
        if self.reset_low || self.sleeping { return; }
        if !self.dc {
            self.command = b;
            self.nargs = 0;
            match b {
                0x12 => { self.pending = None; self.reset_registers(); self.start(SHORT_US); }
                0x20 if self.busy_until.is_none() => self.activate(),
                _ => {}
            }
            return;
        }
        if let 0x24 | 0x26 = self.command { return self.write_ram(usize::from(self.command == 0x26), b); }
        if self.nargs == self.args.len() { return; }
        self.args[self.nargs] = b;
        self.nargs += 1;
        let a = self.args;
        let word = |i: usize| usize::from(u16::from_le_bytes([a[i], a[i + 1]]) & 0x3ff);
        match (self.command, self.nargs) {
            (0x10, 1) => self.sleeping = b & 3 != 0,
            (0x11, 1) => self.entry = b & 7,
            (0x21, 1) => self.ram_option = b & 0x0f,
            (0x22, 1) => self.sequence = b,
            (0x44, 4) => self.xwin = (word(0) / 8, word(2) / 8),
            (0x45, 4) => self.ywin = (word(0), word(2)),
            (0x4e, 2) => self.x = word(0) / 8,
            (0x4f, 2) => self.y = word(0),
            _ => {}
        }
    }

    fn write_ram(&mut self, plane: usize, b: u8) {
        // An address past the RAM is taken but stores nothing.
        if self.x < STRIDE && self.y < GATES { self.ram[plane][self.y * STRIDE + self.x] = b; }
        self.bytes_written += 1;
        let step = |at: usize, (start, end): (usize, usize), up: bool, size: usize| {
            if at == end { (start, true) } else if up { ((at + 1) % size, false) } else { (at.checked_sub(1).unwrap_or(size - 1), false) }
        };
        let (x, x_wrapped) = step(self.x, self.xwin, self.entry & 1 != 0, STRIDE);
        let (y, y_wrapped) = step(self.y, self.ywin, self.entry & 2 != 0, GATES);
        // AM = 0 steps X first, AM = 1 steps Y first.
        let y_first = self.entry & 4 != 0;
        if !y_first || y_wrapped { self.x = x; }
        if y_first || x_wrapped { self.y = y; }
    }

    fn activate(&mut self) {
        let s = self.sequence;
        if s & 0x04 != 0 { self.pending = Some(self.picture()); }
        self.start(match s {
            _ if s & 0x0c == 0x0c => PARTIAL_US,
            // LOAD TEMPERATURE (0x20) uses the sensed temperature; without it a driver has written
            // a high one (0x1A) to get the short waveform.
            _ if s & 0x24 == 0x24 => SENSED_FULL_US,
            _ if s & 0x04 != 0 => FAST_FULL_US,
            _ if s & 0x02 != 0 => POWER_OFF_US,
            _ if s & 0x40 != 0 => POWER_ON_US,
            _ => SHORT_US,
        });
    }

    /// The black/white plane as this glass shows it, RGB565.
    fn picture(&self) -> Vec<u16> {
        (0..SSD1677_HEIGHT * SSD1677_WIDTH).map(|i| {
            let (x, gate) = (i % SSD1677_WIDTH, SSD1677_HEIGHT - 1 - i / SSD1677_WIDTH);
            let bit = self.ram[0][gate * STRIDE + x / 8] & (0x80 >> (x % 8)) != 0;
            let white = match self.ram_option { 0x04 => false, 0x08 => !bit, _ => bit };
            if white { 0xffff } else { 0 }
        }).collect()
    }

    /// The glass: the last finished refresh, with or without power.
    pub fn visible(&self) -> &[u16] { &self.glass }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 MHz: one cycle is a microsecond.
    fn chip() -> Ssd1677 { Ssd1677::new(1_000_000) }
    fn cmd(c: &mut Ssd1677, command: u8, data: &[u8]) {
        c.dc = false; c.byte(command);
        c.dc = true; for &b in data { c.byte(b); }
    }
    /// Runs the sequence and returns how long BUSY stayed high.
    fn update(c: &mut Ssd1677, sequence: u8) -> u64 {
        cmd(c, 0x22, &[sequence]); cmd(c, 0x20, &[]);
        assert!(c.busy());
        let (from, at) = (c.now, c.next_deadline().unwrap());
        c.advance_to(at - 1);
        assert!(c.busy(), "BUSY holds to its deadline");
        c.advance_to(at);
        assert!(!c.busy() && c.next_deadline().is_none());
        at - from
    }
    fn black(c: &Ssd1677) -> Vec<(usize, usize)> {
        c.visible().iter().enumerate().filter(|p| *p.1 == 0).map(|(i, _)| (i % 800, i / 800)).collect()
    }

    #[test]
    fn swreset_during_refresh_discards_pending_picture() {
        let mut c = chip();
        cmd(&mut c, 0x24, &[0x7f]);
        cmd(&mut c, 0x22, &[0xf7]); cmd(&mut c, 0x20, &[]);
        c.advance_to(1_000);
        cmd(&mut c, 0x12, &[]);
        c.advance_to(2_000);
        assert!(!c.busy());
        assert!(black(&c).is_empty());
        assert_eq!(c.refreshes, 0);
        c.advance_to(SENSED_FULL_US);
        assert!(black(&c).is_empty());
    }

    #[test]
    fn activate_while_busy_preserves_original_refresh() {
        for sequence in [0x91, 0x83, 0xf7] {
            let mut c = chip();
            cmd(&mut c, 0x24, &[0x7f]);
            cmd(&mut c, 0x22, &[0xf7]); cmd(&mut c, 0x20, &[]);
            c.advance_to(1_000);
            cmd(&mut c, 0x24, &[0]);
            cmd(&mut c, 0x22, &[sequence]); cmd(&mut c, 0x20, &[]);
            assert_eq!(c.next_deadline(), Some(SENSED_FULL_US), "sequence {sequence:#x}");
            c.advance_to(SENSED_FULL_US - 1);
            assert!(c.busy() && black(&c).is_empty());
            c.advance_to(SENSED_FULL_US);
            assert_eq!(black(&c), [(0, 479)]);
            assert_eq!(c.refreshes, 1);
        }
    }
    fn window(c: &mut Ssd1677, mode: u8, x: [u16; 2], y: [u16; 2]) {
        let le = |v: [u16; 2]| { let [a, b] = v.map(u16::to_le_bytes); [a[0], a[1], b[0], b[1]] };
        cmd(c, 0x11, &[mode]);
        cmd(c, 0x44, &le(x)); cmd(c, 0x45, &le(y));
        cmd(c, 0x4e, &x[0].to_le_bytes()); cmd(c, 0x4f, &y[0].to_le_bytes());
    }

    /// GxEPD2 1.6.9 `GxEPD2_426_GDEQ0426T82`: `_setPartialRamArea` sends X up and Y down.
    #[test]
    fn gxepd2_windows_reach_every_corner_and_show_when_busy_falls() {
        let mut c = chip();
        for (x, y, b) in [(0u16, 0u16, 0x7fu8), (792, 0, 0xfe), (0, 479, 0x3f), (792, 479, 0xfd)] {
            window(&mut c, 1, [x, x + 7], [479 - y, 479 - y]);
            cmd(&mut c, 0x24, &[b]);
        }
        assert!(black(&c).is_empty(), "RAM alone does not reach the glass");
        cmd(&mut c, 0x22, &[0xf7]); cmd(&mut c, 0x20, &[]);
        // Written while the refresh runs: for the next one.
        window(&mut c, 1, [400, 407], [200, 200]);
        cmd(&mut c, 0x24, &[0]);
        c.advance_to(SENSED_FULL_US - 1);
        assert!(black(&c).is_empty() && c.busy());
        c.advance_to(SENSED_FULL_US);
        assert_eq!(black(&c), [(0, 0), (799, 0), (0, 479), (1, 479), (798, 479)]);
        assert_eq!((c.refreshes, c.bytes_written), (1, 5));
    }

    #[test]
    fn data_entry_modes_step_and_wrap_inside_the_window() {
        // Three bytes in a window of two byte columns and two gates, from its start corner.
        for (mode, cells) in [
            (0b011, [(0, 0), (1, 0), (0, 1)]), (0b010, [(1, 0), (0, 0), (1, 1)]), (0b001, [(0, 1), (1, 1), (0, 0)]),
            (0b000, [(1, 1), (0, 1), (1, 0)]), (0b111, [(0, 0), (0, 1), (1, 0)]), (0b100, [(1, 1), (1, 0), (0, 1)]),
        ] {
            let mut c = chip();
            let (x, y) = (if mode & 1 != 0 { [264, 279] } else { [279, 264] }, if mode & 2 != 0 { [300, 301] } else { [301, 300] });
            window(&mut c, mode, x, y);
            cmd(&mut c, 0x24, &[0x7f, 0xbf, 0xdf]);
            update(&mut c, 0xc7);
            let mut want: Vec<_> = cells.iter().enumerate().map(|(i, (cx, cy))| (264 + 8 * cx + i, 179 - cy)).collect();
            want.sort_by_key(|&(x, y)| (y, x));
            assert_eq!(black(&c), want, "mode {mode:03b}");
        }
    }

    #[test]
    fn the_counter_covers_the_whole_ram_and_nothing_past_it() {
        let mut c = chip();
        // 120 bytes per gate, although the glass ends at source 799.
        let mut line = [0xff; 121];
        (line[0], line[100], line[120]) = (0x7f, 0, 0xbf);
        cmd(&mut c, 0x24, &line);
        update(&mut c, 0xc7);
        assert_eq!(black(&c), [(1, 478), (0, 479)]);
        // Gate 679 wraps to gate 0.
        cmd(&mut c, 0x4e, &[0, 0]); cmd(&mut c, 0x4f, &[0xa7, 0x02]);
        cmd(&mut c, 0x24, &[0; 120]); cmd(&mut c, 0x24, &[0xff]);
        update(&mut c, 0xc7);
        assert_eq!(black(&c), [(1, 478)]);
        // Reserved address bits are dropped.
        cmd(&mut c, 0x4e, &[0x08, 0xfc]); cmd(&mut c, 0x4f, &[0, 0xfc]);
        cmd(&mut c, 0x24, &[0x7f]);
        update(&mut c, 0xc7);
        assert_eq!(black(&c), [(1, 478), (8, 479)]);
        // Addresses past the RAM store nothing.
        for mode in 0..8 {
            window(&mut c, mode, [0xffff, 0xfff0], [0xffff, 0xfff0]);
            cmd(&mut c, 0x24, &[0; 9]);
        }
        update(&mut c, 0xc7);
        assert_eq!(black(&c), [(1, 478), (8, 479)]);
    }

    #[test]
    fn sequences_take_their_own_time_and_only_display_ones_refresh() {
        let mut c = chip();
        for (sequence, us, refreshes) in [
            (0xe0, POWER_ON_US, 0), (0x83, POWER_OFF_US, 0), (0x91, SHORT_US, 0), (0x99, SHORT_US, 0), (0xd7, FAST_FULL_US, 1), (0xc7, FAST_FULL_US, 2),
            (0xf7, SENSED_FULL_US, 3), (0xfc, PARTIAL_US, 4), (0xff, PARTIAL_US, 5),
        ] {
            assert_eq!((update(&mut c, sequence), c.refreshes), (us, refreshes), "{sequence:#x}");
        }
        assert_eq!([POWER_ON_US, POWER_OFF_US, FAST_FULL_US, SENSED_FULL_US, PARTIAL_US], [84_000, 139_000, 1_567_000, 4_000_000, 500_000]);
        cmd(&mut c, 0x12, &[]);
        assert_eq!(c.next_deadline(), Some(c.now + SHORT_US));
    }

    #[test]
    fn the_red_plane_never_shows_and_0x21_changes_the_black_one() {
        let mut c = chip();
        cmd(&mut c, 0x26, &[0; 120]);
        cmd(&mut c, 0x4f, &[0, 0]);
        cmd(&mut c, 0x24, &[0x7f]);
        update(&mut c, 0xf7);
        assert_eq!(black(&c), [(0, 479)]);
        // GxEPD2 bypasses the red plane with 0x40 for a full refresh.
        cmd(&mut c, 0x21, &[0x40, 0]); update(&mut c, 0xf7);
        assert_eq!(black(&c), [(0, 479)]);
        cmd(&mut c, 0x21, &[0x48, 0]); update(&mut c, 0xf7);
        assert_eq!(black(&c).len(), 800 * 480 - 1, "inverted");
        cmd(&mut c, 0x21, &[0x04, 0]); update(&mut c, 0xf7);
        assert_eq!(black(&c).len(), 800 * 480, "bypassed as 0");
        // SWRESET sets the registers back and keeps the RAM.
        cmd(&mut c, 0x12, &[]); c.advance_to(c.now + SHORT_US); update(&mut c, 0xf7);
        assert_eq!(black(&c), [(0, 479)]);
    }

    #[test]
    fn deep_sleep_holds_busy_until_a_reset_pulse() {
        let mut c = chip();
        cmd(&mut c, 0x10, &[0]);
        assert!(!c.sleeping(), "0 is normal mode");
        cmd(&mut c, 0x24, &[0x7f]);
        cmd(&mut c, 0x21, &[0x08, 0]);
        cmd(&mut c, 0x10, &[1]);
        cmd(&mut c, 0x22, &[0xc7]); cmd(&mut c, 0x20, &[]);
        c.advance_to(10_000_000);
        assert!(c.busy() && c.sleeping() && c.refreshes == 0 && c.next_deadline().is_none(), "commands are ignored");
        c.reset(true);
        assert!(c.sleeping(), "RES# was high already");
        c.reset(false);
        cmd(&mut c, 0x24, &[0]);
        assert!(c.busy());
        c.reset(true);
        assert!(!c.busy());
        update(&mut c, 0xc7);
        assert_eq!(black(&c), [(0, 479)], "registers reset, RAM kept, bytes under reset dropped");
        // A reset during a refresh ends it and leaves the old picture.
        cmd(&mut c, 0x24, &[0; 100]);
        cmd(&mut c, 0x22, &[0xc7]); cmd(&mut c, 0x20, &[]);
        c.reset(false);
        cmd(&mut c, 0x12, &[]);
        assert!(!c.busy(), "a command under reset is dropped");
        c.advance_to(c.now + FAST_FULL_US);
        c.reset(true);
        update(&mut c, 0xe0);
        assert_eq!((black(&c).len(), c.refreshes), (1, 1), "the picture is lost, not late");
    }
}
