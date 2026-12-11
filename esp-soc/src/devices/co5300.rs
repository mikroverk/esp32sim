use crate::board::{BoardEdge, VirtualCycle};

/// Synthetic scan timing, not a calibration of a physical panel. The scan starts at
/// cycle zero and never restarts when STE or TE enable changes. All times are virtual cycles.
#[derive(Clone, Copy, Debug)]
pub struct Co5300Scan {
    pub lines: u16,
    pub period: VirtualCycle,
    pub pulse_width: VirtualCycle,
    pub pin: u8,
}

/// CO5300 QSPI command decoder and board-sized RGB565 frame memory.
///
/// Besides the window, memory-write and tear commands it keeps the display state a firmware sets:
/// sleep (`0x10`/`0x11`), display on/off (`0x28`/`0x29`) and the brightness value (`0x51`), in the
/// power-on state CO5300 Datasheet V0.01 (Chipone, 24 Jul 2023) gives: asleep (§7.5.11 SLPIN),
/// display off (§7.5.19 DISPOFF) and brightness 0 (§7.5.38 WRDISBV). Those five are user
/// commands: `0xFE` selects the command page by its high nibble (§7.5.61), and on a manufacturer
/// page the same numbers are other registers.
/// `visible()` is what the glass shows: black while the display is off or the panel asleep.
/// Frame memory takes writes and keeps its picture whatever the state. Brightness is reported,
/// not drawn.
pub struct Co5300 {
    width: usize,
    height: usize,
    column_offset: u16,
    pub frame: Vec<u16>,
    pub frames: u64,
    pub pixels_written: u64,
    x0: u16,
    x1: u16,
    y0: u16,
    y1: u16,
    x: u16,
    y: u16,
    pending: Option<u8>,
    args: [u8; 4],
    arg_count: usize,
    pixel_hi: Option<u8>,
    tear_row: u16,
    tear_enabled: bool,
    /// `0xFE`'s high nibble: 0 is the user command page.
    page: u8,
    sleeping: bool,
    display_on: bool,
    brightness: u8,
    /// Kept across resets: see `state_changes()`.
    state_changes: u64,
    scan: Option<Co5300Scan>,
    cycle: VirtualCycle,
    next_rise: Option<VirtualCycle>,
    next_fall: Option<VirtualCycle>,
    tear_level: bool,
    edges: Vec<BoardEdge>,
}

impl Co5300 {
    pub fn new(width: usize, height: usize, column_offset: u16) -> Self {
        assert!(width > 0 && width <= 65536 - usize::from(column_offset));
        assert!(height > 0 && height <= 65536);
        Self {
            width,
            height,
            column_offset,
            frame: vec![0; width * height],
            frames: 0,
            pixels_written: 0,
            x0: column_offset,
            x1: (usize::from(column_offset) + width - 1) as u16,
            y0: 0,
            y1: (height - 1) as u16,
            x: 0,
            y: 0,
            pending: None,
            args: [0; 4],
            arg_count: 0,
            pixel_hi: None,
            tear_row: 0,
            tear_enabled: false,
            page: 0,
            sleeping: true,
            display_on: false,
            brightness: 0,
            state_changes: 0,
            scan: None,
            cycle: 0,
            next_rise: None,
            next_fall: None,
            tear_level: false,
            edges: Vec::new(),
        }
    }

    /// Opt into STE-aware TE edges. Without this, only command state is retained;
    /// boards with a legacy TE source can continue to own their waveform.
    pub fn with_scan(mut self, scan: Co5300Scan) -> Self {
        assert!(scan.lines > 0 && scan.period >= u64::from(scan.lines));
        assert!(scan.pulse_width > 0 && scan.pulse_width < scan.period);
        self.scan = Some(scan);
        self.schedule_rise();
        self
    }

    pub fn width(&self) -> usize { self.width }
    pub fn height(&self) -> usize { self.height }
    pub fn tear_row(&self) -> u16 { self.tear_row }
    pub fn tear_enabled(&self) -> bool { self.tear_enabled }
    /// Asleep until `0x11`, and again after `0x10` or a reset.
    pub fn sleeping(&self) -> bool { self.sleeping }
    /// Off until `0x29`, and again after `0x28` or a reset.
    pub fn display_on(&self) -> bool { self.display_on }
    /// The last `0x51` value: 0 is the lowest and the reset value, 255 the highest.
    pub fn brightness(&self) -> u8 { self.brightness }
    /// What the glass shows: frame memory while the display is on and the panel awake, black
    /// otherwise. DISPOFF replaces frame memory's output with a blank page (§7.5.19) and Sleep In
    /// stops panel scanning (§7.5.11). Brightness is not applied.
    pub fn visible(&self) -> Vec<u16> {
        if self.display_on && !self.sleeping { self.frame.clone() } else { vec![0; self.frame.len()] }
    }
    /// How many times `visible()` turned between frame memory and black without a pixel written:
    /// display on/off, sleep in/out and resets. A board adds it to the change counter the page
    /// reads, so the page gets the new picture without waiting for the next drawing.
    pub fn state_changes(&self) -> u64 { self.state_changes }
    fn shown(&self) -> bool { self.display_on && !self.sleeping }
    pub fn tear_input(&self) -> Option<(u8, bool)> { self.scan.map(|scan| (scan.pin, self.tear_level)) }

    /// Reset command state, display state and RAM, retaining board geometry, scan parameters and phase.
    pub fn reset(&mut self) {
        self.disable_tear();
        let mut reset = Self::new(self.width, self.height, self.column_offset);
        reset.scan = self.scan;
        reset.cycle = self.cycle;
        reset.edges = std::mem::take(&mut self.edges);
        reset.state_changes = self.state_changes + u64::from(self.shown());
        *self = reset;
    }

    fn schedule_rise(&mut self) {
        self.next_rise = None;
        let Some(scan) = self.scan else { return };
        if !self.tear_enabled || self.tear_row >= scan.lines { return; }
        let offset = (u128::from(self.tear_row) * u128::from(scan.period) / u128::from(scan.lines)) as u64;
        let at = (self.cycle / scan.period * scan.period).checked_add(offset);
        self.next_rise = at.and_then(|at| if at > self.cycle { Some(at) } else { at.checked_add(scan.period) });
    }

    fn disable_tear(&mut self) {
        self.tear_enabled = false;
        self.next_rise = None;
        self.next_fall = None;
        if self.tear_level {
            self.tear_level = false;
            if let Some(scan) = self.scan { self.edges.push(BoardEdge { cycle: self.cycle, pin: scan.pin, level: false }); }
        }
    }

    pub fn next_deadline(&self) -> Option<VirtualCycle> {
        match (self.next_rise, self.next_fall) {
            (Some(rise), Some(fall)) => Some(rise.min(fall)),
            (rise, fall) => rise.or(fall),
        }
    }

    pub fn advance_to(&mut self, cycle: VirtualCycle) {
        assert!(cycle >= self.cycle, "panel time moved backwards");
        while let Some(at) = self.next_deadline().filter(|&at| at <= cycle) {
            self.cycle = at;
            let scan = self.scan.expect("TE deadline requires scan timing");
            if self.next_fall == Some(at) {
                self.tear_level = false;
                self.next_fall = None;
                self.edges.push(BoardEdge { cycle: at, pin: scan.pin, level: false });
            }
            if self.next_rise == Some(at) {
                if !self.tear_level {
                    self.tear_level = true;
                    self.next_fall = at.checked_add(scan.pulse_width);
                    self.edges.push(BoardEdge { cycle: at, pin: scan.pin, level: true });
                }
                self.schedule_rise();
            }
        }
        self.cycle = cycle;
    }

    pub fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }

    /// One GP-SPI transfer. A header is the instruction and a 24-bit address with the command in
    /// its middle byte: `02|32 00 command 00`. Parameters and pixels follow in the same transfer
    /// or in later ones without a header. The model is not told where a chip-select starts, so
    /// the whole shape is what separates the two, and a pixel transfer whose first four bytes
    /// have exactly that shape is still read as a header.
    pub fn transaction(&mut self, tx: &[u8]) {
        let data = if tx.len() >= 4 && matches!(tx[0], 0x02 | 0x32) && tx[1] == 0 && tx[3] == 0 {
            let command = tx[2];
            if command == 0x01 {
                self.reset();
                return;
            }
            self.pending = Some(command);
            self.arg_count = 0;
            self.pixel_hi = None;
            if command == 0x35 { self.tear_enabled = true; self.schedule_rise(); }
            if command == 0x34 { self.disable_tear(); }
            if command == 0x2c { self.x = self.x0; self.y = self.y0; self.frames += 1; }
            if self.page == 0 {
                let shown = self.shown();
                match command {
                    0x10 | 0x11 => self.sleeping = command == 0x10,
                    0x28 | 0x29 => self.display_on = command == 0x29,
                    _ => {}
                }
                if self.shown() != shown { self.state_changes += 1; }
            }
            &tx[4..]
        } else { tx };
        match self.pending {
            Some(command @ (0x2a | 0x2b | 0x44 | 0x51 | 0xfe)) => {
                let needed = match command { 0x51 | 0xfe => 1, 0x44 => 2, _ => 4 };
                let n = data.len().min(needed - self.arg_count);
                self.args[self.arg_count..self.arg_count + n].copy_from_slice(&data[..n]);
                self.arg_count += n;
                if self.arg_count == needed {
                    let start = u16::from_be_bytes([self.args[0], self.args[1]]);
                    let end = u16::from_be_bytes([self.args[2], self.args[3]]);
                    match command {
                        0x2a => { self.x0 = start; self.x1 = end; self.x = start; }
                        0x2b => { self.y0 = start; self.y1 = end; self.y = start; }
                        0x44 => { self.tear_row = start; self.schedule_rise(); }
                        0x51 => { if self.page == 0 { self.brightness = self.args[0]; } }
                        _ => self.page = self.args[0] >> 4,
                    }
                    self.pending = None;
                }
            }
            Some(0x2c | 0x3c) => self.write_pixel_bytes(data),
            Some(_) => self.pending = None,
            None => {}
        }
    }

    /// EX158/EX170: the per-byte loop, a row run at a time. Same window walk and `pixels_written`.
    fn write_pixel_bytes(&mut self, mut data: &[u8]) {
        if let Some(high) = self.pixel_hi {
            let Some((&low, rest)) = data.split_first() else { return };
            self.pixel_hi = None;
            self.write_pixel(u16::from_be_bytes([high, low]));
            data = rest;
        }
        let (pairs, rest) = data.as_chunks::<2>();
        let mut pairs = pairs;
        while !pairs.is_empty() {
            let (x, x1) = (self.x as usize, self.x1 as usize);
            let to_edge = if x < x1 { x1 - x + 1 } else { 1 };
            let run = to_edge.min(pairs.len());
            let (now, later) = pairs.split_at(run);
            if (self.y as usize) < self.height {
                let lo = x.max(self.column_offset as usize);
                let hi = (x + run).min(self.column_offset as usize + self.width);
                if lo < hi {
                    let row = self.y as usize * self.width;
                    let xo = self.column_offset as usize;
                    for (dst, src) in self.frame[row + lo - xo..row + hi - xo].iter_mut().zip(&now[lo - x..hi - x]) { *dst = u16::from_be_bytes(*src); }
                    self.pixels_written += (hi - lo) as u64;
                }
            }
            if run == to_edge {
                self.x = self.x0;
                if self.y >= self.y1 { self.y = self.y0; } else { self.y += 1; }
            } else {
                self.x += run as u16;
            }
            pairs = later;
        }
        if let [byte] = rest { self.pixel_hi = Some(*byte); }
    }

    fn write_pixel(&mut self, pixel: u16) {
        let framebuffer_x = self.x.checked_sub(self.column_offset).map(usize::from);
        if framebuffer_x.is_some_and(|x| x < self.width) && (self.y as usize) < self.height {
            self.frame[self.y as usize * self.width + framebuffer_x.expect("checked panel column must exist")] = pixel;
            self.pixels_written += 1;
        }
        if self.x >= self.x1 {
            self.x = self.x0;
            if self.y >= self.y1 { self.y = self.y0; } else { self.y += 1; }
        } else {
            self.x += 1;
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 368;
    const HEIGHT: usize = 448;
    const X_OFFSET: u16 = 16;

    fn panel() -> Co5300 { Co5300::new(WIDTH, HEIGHT, X_OFFSET) }

    fn command(panel: &mut Co5300, command: u8, params: &[u8]) {
        let mut tx = vec![0x02, 0, command, 0];
        tx.extend_from_slice(params);
        panel.transaction(&tx);
    }

    fn set_window(panel: &mut Co5300, x0: u16, x1: u16, y0: u16, y1: u16) {
        let mut columns = x0.to_be_bytes().to_vec();
        columns.extend_from_slice(&x1.to_be_bytes());
        let mut rows = y0.to_be_bytes().to_vec();
        rows.extend_from_slice(&y1.to_be_bytes());
        command(panel, 0x2a, &columns);
        command(panel, 0x2b, &rows);
    }

    #[test]
    fn window_boundaries_clip_at_both_board_geometries() {
        for (width, height, offset) in [(368, 448, 16), (468, 466, 6)] {
            let mut panel = Co5300::new(width, height, offset);
            assert_eq!((panel.width(), panel.height(), panel.frame.len()), (width, height, width * height));
            set_window(&mut panel, offset - 1, offset + width as u16, 0, height as u16);
            let mut bytes = Vec::new();
            for y in 0..=height {
                for x in 0..width + 2 {
                    bytes.extend_from_slice(&(0x8000 | ((y * (width + 2) + x) % 0x7000) as u16).to_be_bytes());
                }
            }
            command(&mut panel, 0x2c, &bytes);
            assert_eq!(panel.pixels_written, (width * height) as u64);
            for y in 0..height {
                for x in 0..width {
                    assert_eq!(panel.frame[y * width + x], 0x8000 | ((y * (width + 2) + x + 1) % 0x7000) as u16, "{width}x{height} at {x},{y}");
                }
            }
            assert_eq!((panel.x, panel.y), (offset - 1, 0));
        }
    }

    #[test]
    fn stopwatch_split_ramwr_ramwrc_strips_keep_the_468_column_stride() {
        let mut panel = Co5300::new(468, 466, 6);
        set_window(&mut panel, 6, 473, 0, 465);
        let expected: Vec<u16> = (0..466).flat_map(|y| (0..468).map(move |x| 0x8080 | ((y % 128) << 8) | (x % 128))).collect();
        for (strip, pixels) in expected.chunks(468 * 16).enumerate() {
            let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.to_be_bytes()).collect();
            panel.transaction(&dma_transfer(if strip == 0 { 0x2c } else { 0x3c }, &bytes[..1]));
            panel.transaction(&bytes[1..937]);
            panel.transaction(&bytes[937..]);
            assert_eq!(panel.pixels_written as usize, ((strip + 1) * 468 * 16).min(468 * 466));
        }
        assert_eq!(panel.frame, expected);
        assert_eq!(panel.frames, 1);
        assert_eq!((panel.x, panel.y), (6, 0));
    }

    fn scan_panel() -> Co5300 {
        Co5300::new(468, 466, 6).with_scan(Co5300Scan { lines: 500, period: 15_000, pulse_width: 120, pin: 38 })
    }

    fn next_rise(panel: &mut Co5300) -> VirtualCycle {
        loop {
            let at = panel.next_deadline().expect("enabled scan has an edge");
            panel.advance_to(at);
            if let Some(edge) = panel.take_edges().into_iter().find(|edge| edge.level) { return edge.cycle; }
        }
    }

    #[test]
    fn ste_changes_mid_scan_select_the_next_crossing_without_restarting_phase() {
        let mut panel = scan_panel();
        panel.advance_to(3_000);
        command(&mut panel, 0x35, &[0]);
        command(&mut panel, 0x44, &320u16.to_be_bytes());
        assert_eq!(panel.next_deadline(), Some(9_600));
        panel.advance_to(6_000);
        command(&mut panel, 0x44, &100u16.to_be_bytes());
        assert_eq!(panel.next_deadline(), Some(18_000));
        panel.advance_to(8_000);
        command(&mut panel, 0x44, &320u16.to_be_bytes());
        panel.advance_to(9_599);
        assert!(panel.take_edges().is_empty());
        panel.advance_to(9_600);
        assert_eq!(panel.take_edges(), [BoardEdge { cycle: 9_600, pin: 38, level: true }]);
        command(&mut panel, 0x44, &0u16.to_be_bytes());
        assert_eq!(panel.next_deadline(), Some(9_720));
        panel.advance_to(15_000);
        assert_eq!(panel.take_edges(), [
            BoardEdge { cycle: 9_720, pin: 38, level: false },
            BoardEdge { cycle: 15_000, pin: 38, level: true },
        ]);
    }

    #[test]
    fn alternating_ste_zero_and_320_recovers_the_synthetic_scan() {
        let mut panel = scan_panel();
        command(&mut panel, 0x35, &[0]);
        command(&mut panel, 0x44, &0u16.to_be_bytes());
        next_rise(&mut panel);
        next_rise(&mut panel);
        let (mut forward, mut total) = (0, 0);
        for _ in 0..16 {
            let zero = next_rise(&mut panel);
            panel.advance_to(zero + 50);
            command(&mut panel, 0x44, &320u16.to_be_bytes());
            let line = next_rise(&mut panel);
            panel.advance_to(line + 50);
            command(&mut panel, 0x44, &0u16.to_be_bytes());
            let next = next_rise(&mut panel);
            assert_eq!((line - zero, next - line), (320 * 30, (500 - 320) * 30));
            forward += line - zero;
            total += next - zero;
        }
        let line_ns = forward * 1000 / (16 * 320);
        let lines = (total * 1000 / 16 + line_ns / 2) / line_ns;
        assert_eq!((line_ns, lines), (30_000, 500));
    }

    #[test]
    fn tear_commands_split_parameters_disable_and_reset_keep_scan_configuration() {
        let mut panel = scan_panel();
        assert_eq!(panel.tear_input(), Some((38, false)));
        assert!(!panel.tear_enabled());
        assert_eq!(panel.next_deadline(), None);
        command(&mut panel, 0x44, &[]);
        panel.transaction(&[1]);
        assert_eq!(panel.tear_row(), 0);
        panel.transaction(&[64]);
        assert_eq!(panel.tear_row(), 320);
        command(&mut panel, 0x35, &[0]);
        assert!(panel.tear_enabled());
        assert_eq!(next_rise(&mut panel), 9_600);
        panel.advance_to(9_650);
        command(&mut panel, 0x34, &[]);
        assert_eq!(panel.take_edges(), [BoardEdge { cycle: 9_650, pin: 38, level: false }]);
        assert_eq!(panel.next_deadline(), None);
        assert_eq!(panel.tear_row(), 320);
        panel.advance_to(16_000);
        command(&mut panel, 0x35, &[0]);
        assert_eq!(next_rise(&mut panel), 24_600);
        command(&mut panel, 0x01, &[]);
        assert_eq!(panel.take_edges(), [BoardEdge { cycle: 24_600, pin: 38, level: false }]);
        assert_eq!((panel.tear_enabled(), panel.tear_row(), panel.next_deadline()), (false, 0, None));
        assert_eq!((panel.width(), panel.height(), panel.x0, panel.x1, panel.y1), (468, 466, 6, 473, 465));
        command(&mut panel, 0x35, &[0]);
        assert_eq!(next_rise(&mut panel), 30_000);
    }

    #[test]
    fn scan_edges_keep_their_timestamps_when_advanced_in_one_batch() {
        let mut panel = scan_panel();
        command(&mut panel, 0x44, &320u16.to_be_bytes());
        command(&mut panel, 0x35, &[0]);
        panel.advance_to(24_720);
        assert_eq!(panel.take_edges(), [
            BoardEdge { cycle: 9_600, pin: 38, level: true },
            BoardEdge { cycle: 9_720, pin: 38, level: false },
            BoardEdge { cycle: 24_600, pin: 38, level: true },
            BoardEdge { cycle: 24_720, pin: 38, level: false },
        ]);
        command(&mut panel, 0x44, &500u16.to_be_bytes());
        assert_eq!(panel.next_deadline(), None);
        panel.advance_to(30_000);
        command(&mut panel, 0x44, &0u16.to_be_bytes());
        assert_eq!(panel.next_deadline(), Some(45_000));
    }

    #[test]
    fn scan_deadline_overflow_does_not_wrap_time() {
        let mut panel = scan_panel();
        panel.advance_to(u64::MAX - 100);
        command(&mut panel, 0x35, &[0]);
        if let Some(at) = panel.next_deadline() { panel.advance_to(at); }
        panel.advance_to(u64::MAX);
        assert_eq!(panel.next_deadline(), None);
    }

    fn cpu_transfer(command: u8, data: &[u8]) -> Vec<u8> {
        let mut spi = esp_periph::gpspi::GpSpi::new();
        spi.write(0x10, (1 << 31) | (1 << 30) | (1 << 27));
        spi.write(0x14, 23 << 27);
        spi.write(0x18, (7 << 28) | 0x02);
        spi.write(0x04, (command as u32) << 16);
        spi.write(0x1c, data.len() as u32 * 8 - 1);
        for (index, &byte) in data.iter().enumerate() {
            spi.w[index / 4] |= u32::from(byte) << (8 * (index % 4));
        }
        spi.write(0, 1 << 24);
        spi.take_transfer().expect("CPU GP-SPI transfer must be ready").tx
    }

    fn dma_transfer(command: u8, data: &[u8]) -> Vec<u8> {
        let mut spi = esp_periph::gpspi::GpSpi::new();
        spi.write(0x30, 1 << 28);
        spi.write(0x10, (1 << 31) | (1 << 30) | (1 << 27));
        spi.write(0x14, 23 << 27);
        spi.write(0x18, (7 << 28) | 0x32);
        spi.write(0x04, (command as u32) << 16);
        spi.write(0x1c, data.len() as u32 * 8 - 1);
        spi.write(0, 1 << 24);
        spi.complete_dma_tx(data);
        spi.take_transfer().expect("DMA GP-SPI transfer must be ready").tx
    }

    #[test]
    fn bulk_pixel_bytes_match_the_per_byte_walk() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move |n: u32| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed % n };
        for _ in 0..300 {
            let (mut a, mut b) = (panel(), panel());
            let x0 = rnd(400) as u16; let x1 = if rnd(8) == 0 { x0.saturating_sub(rnd(5) as u16) } else { x0.saturating_add(rnd(420) as u16) };   // also windows with x1 < x0
            let y0 = rnd(460) as u16; let y1 = y0 + rnd(30) as u16;
            for p in [&mut a, &mut b] {
                p.transaction(&[0x02, 0, 0x2a, 0, (x0 >> 8) as u8, x0 as u8, (x1 >> 8) as u8, x1 as u8]);
                p.transaction(&[0x02, 0, 0x2b, 0, (y0 >> 8) as u8, y0 as u8, (y1 >> 8) as u8, y1 as u8]);
                p.transaction(&[0x32, 0, 0x2c, 0]);
            }
            for _ in 0..rnd(6) + 1 {
                let mut data: Vec<u8> = (0..rnd(3000)).map(|_| rnd(256) as u8).collect();
                if let Some(first) = data.first_mut() { *first |= 0x80; } // not a 0x02/0x32 command header
                a.transaction(&data);
                for &byte in &data { match b.pixel_hi.take() { None => b.pixel_hi = Some(byte), Some(h) => b.write_pixel(u16::from_be_bytes([h, byte])) } }
            }
            assert_eq!((a.x, a.y, a.pixel_hi, a.pixels_written), (b.x, b.y, b.pixel_hi, b.pixels_written));
            assert!(a.frame == b.frame);
        }
    }

    #[test]
    fn combined_gpspi_parameter_and_color_phases_update_panel_pixels() {
        let mut panel = panel();
        panel.transaction(&cpu_transfer(0x2a, &[0, 0x11, 0, 0x12]));
        panel.transaction(&cpu_transfer(0x2b, &[0, 3, 0, 3]));
        panel.transaction(&dma_transfer(0x2c, &[0xf8, 0, 0x07, 0xe0]));
        assert_eq!(panel.frame[3 * WIDTH + 1], 0xf800);
        assert_eq!(panel.frame[3 * WIDTH + 2], 0x07e0);
        assert_eq!(panel.pixels_written, 2);
        assert_eq!(panel.frames, 1);
    }

    #[test]
    fn split_gpspi_commands_and_parameters_place_partial_updates_in_the_window() {
        let mut panel = panel();
        // The IDF LCD SPI driver sends these headers separately from the parameters.
        panel.transaction(&[0x02, 0, 0x2a, 0]);
        panel.transaction(&[0, 0x60, 0, 0x61]);
        panel.transaction(&[0x02, 0, 0x2b, 0]);
        panel.transaction(&[0, 140, 0, 141]);
        panel.transaction(&[0x32, 0, 0x2c, 0]);
        panel.transaction(&[0xf8, 0, 0x07, 0xe0]);
        panel.transaction(&[0x32, 0, 0x3c, 0]);
        panel.transaction(&[0, 0x1f, 0xff, 0xff]);
        assert_eq!(&panel.frame[140 * WIDTH + 80..140 * WIDTH + 82], &[0xf800, 0x07e0]);
        assert_eq!(&panel.frame[141 * WIDTH + 80..141 * WIDTH + 82], &[0x001f, 0xffff]);
        assert_eq!(panel.pixels_written, 4);
        assert_eq!(panel.frame[0], 0);
    }

    #[test]
    fn physical_x_offset_maps_the_full_panel_width_to_the_framebuffer() {
        let mut panel = panel();
        let x1 = X_OFFSET + WIDTH as u16 - 1;
        panel.transaction(&cpu_transfer(0x2a, &[0, X_OFFSET as u8, (x1 >> 8) as u8, x1 as u8]));
        panel.transaction(&cpu_transfer(0x2b, &[0, 0, 0, 0]));
        let mut pixels = Vec::with_capacity(WIDTH * 2);
        for pixel in 1..=WIDTH as u16 { pixels.extend_from_slice(&pixel.to_be_bytes()); }
        panel.transaction(&dma_transfer(0x2c, &pixels));
        assert_eq!(panel.pixels_written, WIDTH as u64);
        assert_eq!(panel.frame[0], 1);
        assert_eq!(panel.frame[WIDTH - 1], WIDTH as u16);
        assert_eq!(&panel.frame[..WIDTH], &(1..=WIDTH as u16).collect::<Vec<_>>());
    }

    #[test]
    fn software_reset_clears_the_panel_parser_window_and_framebuffer() {
        let mut panel = panel();
        panel.transaction(&cpu_transfer(0x2a, &[0, 0x11, 0, 0x11]));
        panel.transaction(&cpu_transfer(0x2b, &[0, 3, 0, 3]));
        panel.transaction(&dma_transfer(0x2c, &[0xf8, 0]));
        assert_eq!(panel.frame[3 * WIDTH + 1], 0xf800);

        panel.transaction(&[0x02, 0, 0x01, 0]);
        assert!(panel.frame.iter().all(|&pixel| pixel == 0));
        assert_eq!((panel.x0, panel.x1, panel.y0, panel.y1),
                   (X_OFFSET, X_OFFSET + WIDTH as u16 - 1, 0, HEIGHT as u16 - 1));
        assert_eq!((panel.pending, panel.pixel_hi, panel.frames, panel.pixels_written), (None, None, 0, 0));
    }

    /// A 4-column, 2-row window at the panel's left edge and the first two pixels of a run.
    fn started_run() -> Co5300 {
        let mut panel = panel();
        set_window(&mut panel, X_OFFSET, X_OFFSET + 3, 0, 1);
        panel.transaction(&[0x32, 0, 0x2c, 0, 0xf8, 0x00, 0x07, 0xe0]);
        panel
    }

    #[test]
    fn a_pixel_transfer_that_starts_with_an_instruction_byte_continues_the_run() {
        // Arduino_GFX sends a pixel run as one header, then 2048-byte transfers without one. The
        // first three rows are how such transfers begin in Waveshare's 06_LVGL_Widgets for the
        // AMOLED 1.75. Their third byte used to be decoded as a command: 0x01 reset the panel,
        // 0x33 ended the run. The next two differ from a header in one address byte only, and
        // the last two would have started a new frame and a column window.
        for head in [[0x02, 0x91, 0x01, 0x28], [0x32, 0x91, 0x01, 0x2e], [0x32, 0xec, 0x33, 0x2d],
                     [0x02, 0x00, 0x01, 0x28], [0x02, 0x91, 0x01, 0x00],
                     [0x32, 0x08, 0x2c, 0x10], [0x02, 0x08, 0x2a, 0x10]] {
            let mut panel = started_run();
            panel.transaction(&head);
            let sent = [u16::from_be_bytes([head[0], head[1]]), u16::from_be_bytes([head[2], head[3]])];
            assert_eq!(panel.frame[..4], [0xf800, 0x07e0, sent[0], sent[1]], "{head:02x?}");
            assert_eq!((panel.frames, panel.pixels_written), (1, 4), "{head:02x?}");
            assert_eq!((panel.x, panel.y, panel.pending), (X_OFFSET, 1, Some(0x2c)), "{head:02x?}");
            // The run goes on into the second row.
            panel.transaction(&[0x00, 0x1f]);
            assert_eq!((panel.frame[WIDTH], panel.pixels_written), (0x001f, 5), "{head:02x?}");
        }
    }

    #[test]
    fn pixel_bytes_shaped_exactly_like_a_header_are_still_a_header() {
        // What is left of the limit: 0x0200 then 0x0100 are two dark greens and a software reset,
        // 0x3200 then 0x2c00 a new frame. Only where a chip-select starts could tell them apart.
        let mut panel = started_run();
        panel.transaction(&[0x32, 0x00, 0x2c, 0x00]);
        assert_eq!((panel.frames, panel.pixels_written, panel.x, panel.y), (2, 2, X_OFFSET, 0));
        panel.transaction(&[0x02, 0x00, 0x01, 0x00]);
        assert!(panel.frame.iter().all(|&pixel| pixel == 0));
        assert_eq!((panel.frames, panel.pixels_written, panel.pending), (0, 0, None));
    }

    #[test]
    fn parameters_that_start_with_an_instruction_byte_stay_parameters() {
        // Arduino_GFX's parameters ride in the header's transfer, esp_lcd's follow in their own.
        let mut panel = started_run();
        panel.transaction(&[0x02, 0, 0x2a, 0, 0x02, 0x91, 0x01, 0x28]);
        assert_eq!((panel.x0, panel.x1), (0x0291, 0x0128));
        panel.transaction(&[0x02, 0, 0x2b, 0]);
        panel.transaction(&[0x32, 0x91, 0x01, 0x2e]);
        assert_eq!((panel.y0, panel.y1, panel.frames, panel.pixels_written), (0x3291, 0x012e, 1, 2));
    }

    fn display_state(panel: &Co5300) -> (bool, bool, u8) { (panel.sleeping(), panel.display_on(), panel.brightness()) }

    #[test]
    fn power_on_state_is_asleep_display_off_and_dark() {
        let panel = panel();
        assert_eq!(display_state(&panel), (true, false, 0));
        assert_eq!(panel.page, 0);
    }

    #[test]
    fn arduino_gfx_init_wakes_turns_on_and_sets_brightness() {
        // The panel transfers of Waveshare's 01_HelloWorld for the 1.75 (Arduino_GFX 1.6.4,
        // Arduino_CO5300): each command and its parameter in one transfer.
        let mut panel = Co5300::new(466, 466, 6);
        command(&mut panel, 0x11, &[]);
        assert_eq!(display_state(&panel), (false, false, 0));
        command(&mut panel, 0xfe, &[0x00]);
        command(&mut panel, 0xc4, &[0x80]);
        command(&mut panel, 0x3a, &[0x55]);
        command(&mut panel, 0x53, &[0x20]);
        command(&mut panel, 0x63, &[0xff]);
        assert_eq!(display_state(&panel), (false, false, 0), "0x63 is the high brightness mode value, not 0x51");
        command(&mut panel, 0x29, &[]);
        assert_eq!(display_state(&panel), (false, true, 0));
        command(&mut panel, 0x51, &[0xd0]);
        assert_eq!(display_state(&panel), (false, true, 208));
        command(&mut panel, 0x58, &[0x00]);
        command(&mut panel, 0x20, &[]);
        command(&mut panel, 0x36, &[0x00]);
        assert_eq!(display_state(&panel), (false, true, 208));
        command(&mut panel, 0x51, &[0x80]);
        assert_eq!(display_state(&panel), (false, true, 128));
        assert_eq!((panel.frames, panel.pixels_written, panel.pending), (0, 0, None));
    }

    #[test]
    fn esp_lcd_split_parameters_reach_brightness_and_page() {
        // esp_lcd's SPI panel IO sends the header and the parameter as two transfers.
        let mut panel = panel();
        panel.transaction(&[0x02, 0, 0x11, 0]);
        panel.transaction(&[0x02, 0, 0x29, 0]);
        panel.transaction(&[0x02, 0, 0x51, 0]);
        assert_eq!(display_state(&panel), (false, true, 0), "the value has not arrived yet");
        panel.transaction(&[0xff]);
        assert_eq!(display_state(&panel), (false, true, 255));
        panel.transaction(&[0x40]);
        assert_eq!(panel.brightness(), 255, "0x51 takes one byte");
        panel.transaction(&[0x02, 0, 0xfe, 0]);
        assert_eq!(panel.page, 0);
        panel.transaction(&[0x20]);
        assert_eq!(panel.page, 2);
        panel.transaction(&[0x02, 0, 0xfe, 0]);
        panel.transaction(&[0x00]);
        assert_eq!(panel.page, 0);
    }

    #[test]
    fn display_off_and_sleep_in_keep_frame_memory_and_counters() {
        let mut panel = panel();
        command(&mut panel, 0x11, &[]);
        command(&mut panel, 0x29, &[]);
        command(&mut panel, 0x51, &[0xff]);
        set_window(&mut panel, X_OFFSET, X_OFFSET + 1, 0, 0);
        command(&mut panel, 0x2c, &[0xf8, 0x00, 0x07, 0xe0]);
        let (frame, frames, pixels) = (panel.frame.clone(), panel.frames, panel.pixels_written);
        assert_eq!((&frame[..2], frames, pixels), (&[0xf800, 0x07e0][..], 1, 2));

        // Arduino_CO5300::displayOff() after a fade to 0: display off, then sleep in.
        command(&mut panel, 0x51, &[0x00]);
        assert_eq!(display_state(&panel), (false, true, 0));
        command(&mut panel, 0x28, &[]);
        assert_eq!(display_state(&panel), (false, false, 0));
        command(&mut panel, 0x10, &[]);
        assert_eq!(display_state(&panel), (true, false, 0));
        assert!(panel.frame == frame);
        assert_eq!((panel.frames, panel.pixels_written), (frames, pixels));

        // Frame memory still takes a write while the panel is asleep with the display off.
        command(&mut panel, 0x2c, &[0x00, 0x1f]);
        assert_eq!((panel.frame[0], panel.frame[1], panel.frames, panel.pixels_written), (0x001f, 0x07e0, 2, 3));
        assert_eq!(display_state(&panel), (true, false, 0));

        // displayOn(): display on, then sleep out. Brightness stays what was last written.
        command(&mut panel, 0x29, &[]);
        assert_eq!(display_state(&panel), (true, true, 0));
        command(&mut panel, 0x11, &[]);
        assert_eq!(display_state(&panel), (false, true, 0));
        assert_eq!((panel.frame[0], panel.frame[1], panel.frames, panel.pixels_written), (0x001f, 0x07e0, 2, 3));
    }

    #[test]
    fn display_off_and_sleep_in_each_blank_the_glass_and_keep_frame_memory() {
        let mut panel = panel();
        set_window(&mut panel, X_OFFSET, X_OFFSET + 1, 0, 0);
        command(&mut panel, 0x2c, &[0xf8, 0x00, 0x07, 0xe0]);
        let black = vec![0; panel.frame.len()];
        assert!(panel.visible() == black, "after power-on the panel is asleep with the display off");
        command(&mut panel, 0x11, &[]);
        assert!(panel.visible() == black, "awake, with the display still off");
        command(&mut panel, 0x29, &[]);
        assert_eq!(panel.visible()[..2], [0xf800, 0x07e0]);
        assert!(panel.visible() == panel.frame);
        for (off, on) in [(0x28, 0x29), (0x10, 0x11)] {
            command(&mut panel, off, &[]);
            assert!(panel.visible() == black, "{off:#04x}");
            assert_eq!(panel.frame[..2], [0xf800, 0x07e0], "{off:#04x} keeps frame memory");
            command(&mut panel, on, &[]);
            assert!(panel.visible() == panel.frame, "{on:#04x}");
        }
        command(&mut panel, 0x51, &[0x00]);
        assert!(panel.visible() == panel.frame, "brightness is not drawn");
    }

    #[test]
    fn manufacturer_page_registers_do_not_change_display_state() {
        for split in [false, true] {
            let mut panel = panel();
            command(&mut panel, 0x11, &[]);
            command(&mut panel, 0x29, &[]);
            command(&mut panel, 0x51, &[0xd0]);
            if split { command(&mut panel, 0xfe, &[]); panel.transaction(&[0x20]); } else { command(&mut panel, 0xfe, &[0x20]); }
            assert_eq!(panel.page, 2);
            // On a manufacturer page 0x10, 0x11, 0x28, 0x29 and 0x51 are other registers.
            command(&mut panel, 0x10, &[0x01]);
            command(&mut panel, 0x28, &[0x01]);
            command(&mut panel, 0x51, &[0x12]);
            assert_eq!(display_state(&panel), (false, true, 208), "split={split}");
            // Window and memory-write decoding does not follow the page.
            set_window(&mut panel, X_OFFSET, X_OFFSET, 0, 0);
            command(&mut panel, 0x2c, &[0x12, 0x34]);
            assert_eq!((panel.frame[0], panel.frames, panel.pixels_written), (0x1234, 1, 1));
            command(&mut panel, 0xfe, &[0x00]);
            command(&mut panel, 0x28, &[]);
            command(&mut panel, 0x10, &[]);
            command(&mut panel, 0xfe, &[0x20]);
            command(&mut panel, 0x11, &[0x01]);
            command(&mut panel, 0x29, &[0x01]);
            assert_eq!(display_state(&panel), (true, false, 208), "split={split}");
            // The page is the high nibble: 0x0f is still the user page.
            command(&mut panel, 0xfe, &[0x0f]);
            assert_eq!(panel.page, 0);
            command(&mut panel, 0x29, &[]);
            command(&mut panel, 0x11, &[]);
            command(&mut panel, 0x51, &[0x12]);
            assert_eq!(display_state(&panel), (false, true, 18), "split={split}");
        }
    }

    #[test]
    fn pixel_bytes_that_start_like_a_header_do_not_change_display_state() {
        // Waveshare's 06_LVGL_Widgets sends its pixels in 2048-byte transfers without a header,
        // and some start with 0x02 or 0x32 (`02 4f 02 6f 08 c4 01 a9`, `32 2b 32 2b 32 2a 32 2a`).
        // Here the third byte is one of the state's commands, and each transfer is three pixels.
        let mut panel = Co5300::new(466, 466, 6);
        command(&mut panel, 0x11, &[]);
        command(&mut panel, 0x29, &[]);
        command(&mut panel, 0x51, &[0xc8]);
        for chunk in [[0x02, 0x4f, 0x10, 0x6f, 0x08, 0xc4], [0x32, 0x2b, 0x28, 0x2b, 0x32, 0x2a], [0x02, 0x4f, 0x51, 0x6f, 0x12, 0x34],
                      [0x32, 0x2b, 0xfe, 0x2b, 0x20, 0x20], [0x02, 0x00, 0x10, 0x6f, 0x08, 0xc4], [0x32, 0x2b, 0x28, 0x00, 0x32, 0x2a],
                      [0x02, 0x00, 0x51, 0x6f, 0x12, 0x34], [0x32, 0x2b, 0xfe, 0x00, 0x20, 0x20]] {
            command(&mut panel, 0x2c, &[]);
            panel.transaction(&chunk);
            assert_eq!((display_state(&panel), panel.page, panel.pending), ((false, true, 200), 0, Some(0x2c)), "{chunk:02x?}");
            panel.transaction(&[0x20, 0x55]);
            assert_eq!((display_state(&panel), panel.page), ((false, true, 200), 0), "{chunk:02x?}");
            assert_eq!(panel.frame[..4], [u16::from_be_bytes([chunk[0], chunk[1]]), u16::from_be_bytes([chunk[2], chunk[3]]),
                                          u16::from_be_bytes([chunk[4], chunk[5]]), 0x2055], "{chunk:02x?}");
        }
        // Four pixel bytes shaped exactly like a header are still that command.
        command(&mut panel, 0x2c, &[]);
        panel.transaction(&[0x02, 0x00, 0x28, 0x00]);
        assert_eq!(display_state(&panel), (false, false, 200));
    }

    #[test]
    fn reset_returns_display_state_and_page_to_power_on() {
        for software in [true, false] {
            let mut panel = panel();
            command(&mut panel, 0x11, &[]);
            command(&mut panel, 0x29, &[]);
            command(&mut panel, 0x51, &[0xff]);
            command(&mut panel, 0xfe, &[0x20]);
            assert_eq!((display_state(&panel), panel.page), ((false, true, 255), 2));
            // 0x01 is taken on any page, as it was before pages were kept.
            if software { command(&mut panel, 0x01, &[]); } else { panel.reset(); }
            assert_eq!((display_state(&panel), panel.page), ((true, false, 0), 0), "software={software}");
        }
    }

    #[test]
    fn state_changes_count_each_turn_between_frame_memory_and_black() {
        let mut panel = panel();
        let mut seen = Vec::new();
        for (command_byte, params) in [(0x29, &[][..]), (0x11, &[]), (0x11, &[]), (0x51, &[0x80]), (0x28, &[]),
                                       (0x10, &[]), (0x29, &[]), (0x11, &[]), (0x2c, &[0x12, 0x34])] {
            command(&mut panel, command_byte, params);
            seen.push(panel.state_changes());
        }
        // on while asleep, a second SLPOUT, brightness and pixels move nothing; DISPOFF and the
        // SLPOUT that shows frame memory again do
        assert_eq!(seen, [0, 1, 1, 1, 2, 2, 2, 3, 3]);
        assert_eq!(panel.pixels_written, 1, "the counter is not pixels_written");
        command(&mut panel, 0x01, &[]);
        assert_eq!(panel.state_changes(), 4, "a reset of a shown panel turns it black and keeps the count");
        panel.reset();
        assert_eq!(panel.state_changes(), 4, "a hidden panel's reset changes nothing on the glass");
        command(&mut panel, 0xfe, &[0x20]);
        command(&mut panel, 0x11, &[]);
        command(&mut panel, 0x29, &[]);
        assert_eq!(panel.state_changes(), 4, "the same numbers on another page are other registers");
    }

    #[test]
    fn a_brightness_write_between_ramwr_and_ramwrc_keeps_the_pixel_walk() {
        let mut panel = panel();
        set_window(&mut panel, X_OFFSET, X_OFFSET + 3, 0, 0);
        command(&mut panel, 0x2c, &[0x00, 0x01, 0x00, 0x02]);
        panel.transaction(&[0x02, 0, 0x51, 0]);
        panel.transaction(&[0x80]);
        command(&mut panel, 0x3c, &[0x00, 0x03, 0x00, 0x04]);
        assert_eq!(&panel.frame[..4], &[1, 2, 3, 4]);
        assert_eq!((panel.frames, panel.pixels_written, panel.brightness()), (1, 4, 128));
    }

}
