//! The M5Stack Basic (Core): an ESP32-D0WDQ6 (16 MB flash, no PSRAM) with a 2.0" 320×240 ILI9342C,
//! three buttons under it, an IP5306 for the battery and a microSD slot on the panel's SPI bus.
//!
//! Wiring (docs.m5stack.com/en/core/basic, M5GFX 0.3.1 `esp32_d0wdq6_board_data.hpp` `wiring::stack`):
//! LCD SCLK GPIO 18, MOSI GPIO 23, CS GPIO 14, D/C GPIO 27, RST GPIO 33, backlight GPIO 32 (active
//! high); SD MISO GPIO 19, CS GPIO 4; buttons A, B, C on GPIO 39, 38, 37 (input only, pulled up on
//! the board); internal I2C SDA 21 / SCL 22; speaker on GPIO 25 (DAC1).
//!
//! The panel has no MISO: it answers on the MOSI wire, which the master turns around. Two ways of
//! driving it are decoded, as M5GFX uses both. Its board detection bit-bangs RDDID on the GPIOs and
//! compares the first byte with 0xE3; drawing and RAMRD go through VSPI. Before that the detection
//! wants CS 4, SCLK and MOSI to read high against the chip's pull-downs, the pull-ups of the SD slot.
use esp_periph::i2c::I2cDevice;
use esp_soc::board::{BoardEdge, PowerInput, SpiPins, VirtualCycle};
use esp_soc::devices::{DcsPanel, Ip5306, Ip5306Shared, IP5306_ADDRESS};
use esp_soc::BoardModel;

pub const PIN_LCD_SCLK: u8 = 18;
pub const PIN_LCD_MOSI: u8 = 23;
pub const PIN_LCD_CS: u8 = 14;
pub const PIN_LCD_DC: u8 = 27;
pub const PIN_LCD_RST: u8 = 33;
pub const PIN_LCD_BL: u8 = 32;
pub const PIN_SD_CS: u8 = 4;
pub const PIN_BTN_A: u8 = 39;
pub const PIN_BTN_B: u8 = 38;
pub const PIN_BTN_C: u8 = 37;
pub const PIN_SDA: u8 = 21;
pub const PIN_SCL: u8 = 22;
pub const LCD_W: usize = 320;
pub const LCD_H: usize = 240;

const RDDID: u8 = 0x04;
const RAMRD: u8 = 0x2e;
/// M5GFX 0.3.1 `esp32_d0wdq6.inl` compares only the first byte (`common_panel_id`, mask 0xFF); the
/// others are not known and read 0.
const PANEL_ID: [u8; 3] = [0xe3, 0, 0];

/// The M5Stack Basic.
pub struct M5StackBasic {
    pub panel: DcsPanel,
    pub power: Ip5306Shared,
    /// the CS line, high (deselected) until the firmware drives GPIO 14 low
    pub cs_high: bool,
    pub backlight: bool,
    pub gpio_events: u64,
    /// SPI bytes delivered to the panel / dropped (CS high, or not on GPIO 18/23)
    pub spi_bytes: u64, pub spi_dropped: u64,
    command: u8,
    // the bit-banged side: SCLK's level, the byte being shifted in, and RDDID's falling clocks
    clock: bool, shift: u8, nbits: u8, id_clocks: usize,
    /// what the panel puts on the MOSI wire while RDDID is read
    data_out: Option<bool>,
    edges: Vec<BoardEdge>,
}
impl Default for M5StackBasic { fn default() -> Self { Self::new() } }
impl M5StackBasic {
    pub fn new() -> Self {
        M5StackBasic { panel: DcsPanel::ili9342(), power: Ip5306Shared::default(), cs_high: true, backlight: false, gpio_events: 0, spi_bytes: 0, spi_dropped: 0,
                       command: 0, clock: false, shift: 0, nbits: 0, id_clocks: 0, data_out: None, edges: Vec::new() }
    }
    fn panel_byte(&mut self, b: u8) {
        if !self.panel.dc { self.command = b; }
        self.panel.byte(b);
    }
    /// The level of the MOSI wire: the panel's bit, or the pull-up when it lets go.
    fn drive_data(&mut self, cycle: VirtualCycle, bit: Option<bool>) {
        if self.data_out.unwrap_or(true) != bit.unwrap_or(true) { self.edges.push(BoardEdge { cycle, pin: PIN_LCD_MOSI, level: bit.unwrap_or(true) }); }
        self.data_out = bit;
    }
    /// Software SPI: SCLK driven as a plain GPIO output while the panel is selected. RDDID takes no
    /// parameters, so D/C high after it is the read phase: M5GFX's `pinMode(input)` lets go of the wire
    /// by making the pad open drain with its latch high, which leaves the output enabled.
    fn bit_bang(&mut self, cycle: VirtualCycle, enabled: u64, output: u64) {
        let high = |pin: u8| (enabled & output) >> pin & 1 != 0;
        let (clock, data) = (high(PIN_LCD_SCLK), high(PIN_LCD_MOSI));
        let (rising, falling) = (clock && !self.clock, !clock && self.clock);
        self.clock = clock;
        let reading_id = !self.cs_high && self.command == RDDID && self.panel.dc;
        if !reading_id { self.id_clocks = 0; self.drive_data(cycle, None); }
        if self.cs_high { self.nbits = 0; return; }
        if reading_id && falling {
            // one dummy clock, then the ID; a bit changes as SCLK falls and is sampled before it rises
            let bit = self.id_clocks; self.id_clocks += 1;
            self.drive_data(cycle, Some(PANEL_ID.get(bit / 8).is_some_and(|b| b & (0x80 >> (bit % 8)) != 0)));
        } else if !reading_id && rising {
            self.shift = self.shift << 1 | u8::from(data); self.nbits += 1;
            if self.nbits == 8 { self.nbits = 0; self.panel_byte(self.shift); }
        }
    }
}

/// What the glass shows: the RAM as it is, landscape. Red and blue are exchanged unless MADCTL's BGR
/// bit is set (M5GFX sets it). INVON is not applied: it compensates the IPS panel's polarity. Asleep
/// or off, the glass is black.
pub fn lcd_visible(p: &DcsPanel) -> Vec<u16> {
    if !p.on || p.sleeping { return vec![0; LCD_W * LCD_H]; }
    if p.madctl & 0x08 != 0 { return p.gram.clone(); }
    p.gram.iter().map(|&px| (px & 0x07e0) | (px >> 11) | (px << 11)).collect()
}

impl BoardModel for M5StackBasic {
    fn name(&self) -> &'static str { "m5stack-basic" }
    fn gpio_changes(&mut self, changes: &[(u8, bool)]) {
        for &(pin, level) in changes {
            self.gpio_events += 1;
            match pin {
                PIN_LCD_CS => self.cs_high = level,
                PIN_LCD_DC => self.panel.dc = level,
                PIN_LCD_RST => if !level { self.panel.reset(); },
                PIN_LCD_BL => self.backlight = level,
                _ => {}
            }
        }
    }
    fn gpio_output_at(&mut self, cycle: VirtualCycle, changes: &[(u8, bool)], enabled: u64, output: u64) {
        self.gpio_changes(changes);
        self.bit_bang(cycle, enabled, output);
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn uses_spi_pins(&self) -> bool { true }
    fn spi_transfer_pins(&mut self, _host: u8, pins: SpiPins, tx: &[u8], rx_len: usize) -> Vec<u8> {
        if self.cs_high || pins.sclk & (1 << PIN_LCD_SCLK) == 0 || (!tx.is_empty() && pins.mosi & (1 << PIN_LCD_MOSI) == 0) {
            self.spi_dropped += tx.len() as u64;
            return vec![0xff; rx_len];                    // an empty SD slot: MISO pulled up
        }
        self.spi_bytes += tx.len() as u64;
        for &b in tx { self.panel_byte(b); }
        if !self.panel.dc { return vec![0xff; rx_len]; }
        match self.command {
            RAMRD => (0..rx_len).map(|_| self.panel.read_gram_byte()).collect(),
            RDDID => (0..rx_len).map(|i| PANEL_ID.get(i).copied().unwrap_or(0)).collect(),
            _ => vec![0; rx_len],
        }
    }
    /// The internal bus, for whichever controller is routed to GPIO 21/22.
    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn I2cDevice>)> {
        (0..2).map(|bus| (bus, IP5306_ADDRESS, Box::new(Ip5306::new(self.power.clone(), (PIN_SDA, PIN_SCL))) as Box<dyn I2cDevice>)).collect()
    }
    /// The IP5306 has no register for the battery's voltage, and its power key is not modelled.
    fn power_input(&mut self, _cycle: VirtualCycle, input: PowerInput) -> bool {
        let mut power = self.power.lock().unwrap_or_else(|e| e.into_inner());
        match input {
            PowerInput::Battery(battery) => power.battery = battery.map(|(_mv, percent)| percent),
            PowerInput::Usb(on) => power.usb = on,
            PowerInput::Key(_) => return false,
        }
        true
    }
    fn gpio_events(&self) -> u64 { self.gpio_events }
    fn input_levels(&self) -> Vec<(u8, bool)> {
        let mut levels: Vec<_> = [PIN_BTN_A, PIN_BTN_B, PIN_BTN_C, PIN_SD_CS, PIN_LCD_SCLK, PIN_SDA, PIN_SCL].map(|pin| (pin, true)).into();
        levels.push((PIN_LCD_MOSI, self.data_out.unwrap_or(true)));
        levels
    }
    fn named_pin(&self, name: &str) -> Option<u8> {
        match name { "a" | "btn1" | "left" => Some(PIN_BTN_A), "b" | "btn2" | "middle" => Some(PIN_BTN_B), "c" | "btn3" | "right" => Some(PIN_BTN_C), _ => None }
    }
    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> { Some((LCD_W as u32, LCD_H as u32, lcd_visible(&self.panel), self.display_version())) }
    fn display_version(&self) -> u64 { self.panel.pixels_written + self.panel.state_changes }
    fn display_frames(&self) -> u64 { self.panel.frames }
    fn gram(&self) -> Option<(Vec<u16>, usize, usize)> { Some((self.panel.gram.clone(), self.panel.cols, self.panel.rows)) }
    fn report(&self) -> String {
        let p = &self.panel;
        format!("[emu] m5stack-basic: {} RAMWR, {} pixels, madctl={:#x} colmod={:#x} inverted={} on={} backlight={}; spi {} bytes to the panel, {} dropped (CS high or off GPIO 18/23); gpio events {}",
                p.frames, p.pixels_written, p.madctl, p.colmod, p.inverted, p.on, self.backlight, self.spi_bytes, self.spi_dropped, self.gpio_events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::Bus;
    const GPIO: u32 = 0x3ff4_4000;
    const IO_MUX: u32 = 0x3ff4_9000;
    const SPI3: u32 = 0x3ff6_5000;
    // IO_MUX pad registers (soc/esp32/register/soc/io_mux_reg.h, IDF v5.5.4; the same offsets in v4.4.7)
    const PADS: [(u8, u32); 5] = [(PIN_LCD_SCLK, 0x70), (PIN_LCD_MOSI, 0x8c), (PIN_LCD_CS, 0x30), (PIN_LCD_DC, 0x2c), (PIN_LCD_RST, 0x20)];

    fn bus() -> crate::bus::SocBus {
        let mut b = crate::bus::SocBus::new(16 << 20, [0; 6]);
        b.board = Box::new(M5StackBasic::new());
        b.attach_board_devices();
        b
    }
    /// out_w1ts / out_w1tc
    fn set(b: &mut crate::bus::SocBus, pin: u8, level: bool) {
        let bank = if pin >= 32 { 0x14 } else { 0x08 };
        b.write32(GPIO + bank + if level { 0 } else { 4 }, 1 << (pin & 31)).unwrap();
    }
    /// M5GFX's `pinMode`: pad to GPIO with its input on, push-pull for an output, open drain with the
    /// latch high for an input, the output enabled in both.
    fn pin_mode(b: &mut crate::bus::SocBus, pin: u8, output: bool) {
        let mux = PADS.iter().find(|p| p.0 == pin).unwrap().1;
        b.write32(IO_MUX + mux, (2 << 12) | (1 << 9)).unwrap();
        b.write32(GPIO + 0x88 + 4 * u32::from(pin), if output { 0 } else { 1 << 2 }).unwrap();
        if !output { set(b, pin, true); }
        b.write32(GPIO + if pin >= 32 { 0x30 } else { 0x24 }, 1 << (pin & 31)).unwrap();
        b.write32(GPIO + 0x530 + 4 * u32::from(pin), 256).unwrap();
    }
    fn clock(b: &mut crate::bus::SocBus) { set(b, PIN_LCD_SCLK, true); set(b, PIN_LCD_SCLK, false); }

    /// `soft_spi_read32` of M5GFX 0.3.1's board detection, register for register.
    #[test]
    fn m5gfx_detection_reads_the_panel_id_over_the_gpios() {
        let mut b = bus();
        for (pin, _) in PADS { set(&mut b, pin, pin == PIN_LCD_CS || pin == PIN_LCD_RST); pin_mode(&mut b, pin, true); }
        for _ in 0..2 {
            set(&mut b, PIN_LCD_CS, false); set(&mut b, PIN_LCD_DC, false);
            for i in (0..8).rev() { set(&mut b, PIN_LCD_MOSI, RDDID >> i & 1 != 0); clock(&mut b); }
            set(&mut b, PIN_LCD_DC, true);
            pin_mode(&mut b, PIN_LCD_MOSI, false);
            clock(&mut b);
            let mut id = 0u32;
            for _ in 0..32 { id = id << 1 | (b.read32(GPIO + 0x3c).unwrap() >> PIN_LCD_MOSI & 1); clock(&mut b); }
            assert_eq!(id >> 24, 0xe3, "{id:08x}");
            set(&mut b, PIN_LCD_CS, true);
            assert_ne!(b.read32(GPIO + 0x3c).unwrap() & 1 << PIN_LCD_MOSI, 0, "deselected: the pull-up");
            set(&mut b, PIN_LCD_MOSI, false); pin_mode(&mut b, PIN_LCD_MOSI, true);
        }
    }

    /// Drawing and RAMRD through VSPI on the same wires, colours as sent with MADCTL's BGR bit.
    #[test]
    fn vspi_draws_and_reads_back() {
        let mut b = bus();
        for (pin, _) in PADS { set(&mut b, pin, pin == PIN_LCD_CS || pin == PIN_LCD_RST); pin_mode(&mut b, pin, true); }
        // VSPICLK_out 63 and VSPID_in/out 65 through the matrix (soc/esp32/include/soc/gpio_sig_map.h, IDF v5.5.4)
        b.write32(GPIO + 0x530 + 4 * u32::from(PIN_LCD_SCLK), 63).unwrap();
        b.write32(GPIO + 0x530 + 4 * u32::from(PIN_LCD_MOSI), 65).unwrap();
        let send = |b: &mut crate::bus::SocBus, dc: bool, bytes: &[u8]| {
            set(b, PIN_LCD_DC, dc);
            for (i, chunk) in bytes.chunks(4).enumerate() {
                let word = chunk.iter().rev().fold(0u32, |w, &v| w << 8 | u32::from(v));
                b.write32(SPI3 + 0x80 + 4 * i as u32, word).unwrap();
            }
            b.write32(SPI3 + 0x1c, 1 << 27).unwrap();                       // USER: MOSI phase
            b.write32(SPI3 + 0x28, bytes.len() as u32 * 8 - 1).unwrap();     // MOSI_DLEN
            b.write32(SPI3, 1 << 18).unwrap();                              // CMD.USR
        };
        let read = |b: &mut crate::bus::SocBus, len: u32| {
            b.write32(SPI3 + 0x1c, (1 << 28) | (1 << 16)).unwrap();          // USER: MISO phase, SIO
            b.write32(SPI3 + 0x2c, len * 8 - 1).unwrap();                    // MISO_DLEN
            b.write32(SPI3, 1 << 18).unwrap();
            b.read32(SPI3 + 0x80).unwrap()
        };
        set(&mut b, PIN_LCD_CS, false);
        for (command, params) in [(0x11, &[][..]), (0x29, &[]), (0x3a, &[0x55]), (0x36, &[0x08]), (0x2a, &[1, 0x3f, 1, 0x3f]), (0x2b, &[0, 2, 0, 2]), (0x2c, &[0xf8, 0x1f])] {
            send(&mut b, false, &[command]);
            if !params.is_empty() { send(&mut b, true, params); }
        }
        let (w, h, px, _) = b.board.display().unwrap();
        assert_eq!((w, h, px[2 * 320 + 319]), (320, 240, 0xf81f), "{}", b.board.report());
        assert_eq!(px.iter().filter(|&&p| p != 0).count(), 1);
        send(&mut b, false, &[RAMRD]);
        set(&mut b, PIN_LCD_DC, true);
        assert_eq!(read(&mut b, 1) & 0xff, 0, "the dummy byte");
        assert_eq!(read(&mut b, 3) & 0xff_ffff, 0xf8_00f8);
        // deselected, the bytes go nowhere: the SD slot is empty
        set(&mut b, PIN_LCD_CS, true);
        send(&mut b, true, &[1, 2, 3, 4]);
        assert!(b.board.report().contains("4 dropped"), "{}", b.board.report());
    }

    #[test]
    fn colours_blanking_and_reset() {
        let mut b = M5StackBasic::new();
        b.panel.on = true; b.panel.sleeping = false; b.panel.gram[0] = 0xf800;
        assert_eq!(b.display().unwrap().2[0], 0x001f, "BGR clear: red and blue exchanged");
        b.panel.madctl = 0x08;
        assert_eq!(b.display().unwrap().2[0], 0xf800);
        let version = b.display_version();
        b.panel.byte(0x28);
        assert_eq!(b.display().unwrap().2[0], 0, "display off is black");
        assert_ne!(b.display_version(), version, "and the page hears of it");
        b.gpio_changes(&[(PIN_LCD_RST, false)]);
        assert!(b.panel.sleeping && b.panel.madctl == 0 && b.panel.gram[0] == 0xf800);
    }

    #[test]
    fn buttons_sd_pull_ups_and_power_inputs() {
        let mut b = bus();
        for (off, pins) in [(0x3c, 1 << PIN_SD_CS | 1 << PIN_LCD_SCLK | 1 << PIN_LCD_MOSI), (0x40, 7 << 5)] {
            // IO_MUX: GPIO4 0x48, GPIO18, GPIO23 pulled down, as `probe_pin_pulls` does; GPIO37..39 0x08, 0x0c, 0x10
            for mux in [0x48, 0x70, 0x8c] { b.write32(IO_MUX + mux, (2 << 12) | (1 << 9) | (1 << 7)).unwrap(); }
            for mux in [0x08, 0x0c, 0x10] { b.write32(IO_MUX + mux, (2 << 12) | (1 << 9)).unwrap(); }
            assert_eq!(b.read32(GPIO + off).unwrap() & pins, pins);
        }
        let board = &mut b.board;
        assert_eq!(["a", "btn2", "right", "boot"].map(|n| board.named_pin(n)), [Some(39), Some(38), Some(37), None]);
        assert!(board.power_input(0, PowerInput::Battery(Some((3700, 40)))) && board.power_input(0, PowerInput::Usb(false)));
        assert!(!board.power_input(0, PowerInput::Key(true)));
        let mut chip = board.i2c_devices().pop().unwrap().2;
        let mut read = |reg| { chip.start(false); chip.write(reg); chip.start(true); chip.read() };
        assert_eq!((read(0x70) & 8, read(0x78)), (0, 0xc0), "on battery, two of four LEDs");
    }
}
