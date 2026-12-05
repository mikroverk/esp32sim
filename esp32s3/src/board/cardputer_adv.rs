//! M5Stack Cardputer ADV (K132-Adv): ST7789V2, TCA8418 keypad, ES8311 and BMI270.
//! Wiring: https://docs.m5stack.com/en/core/Cardputer-Adv
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use esp_soc::board::{BoardEdge, BoardModel, SpiPins, VirtualCycle};
use esp_soc::devices::{BMI270_ADDRESS, Bmi270, DcsPanel};

use crate::i2c::{I2cDevice, Reg8Device};

const LCD_RST: u8 = 33;
const LCD_DC: u8 = 34;
const LCD_DATA: u8 = 35;
const LCD_CLOCK: u8 = 36;
const LCD_CS: u8 = 37;
const I2C_SDA: u8 = 8;
const I2C_SCL: u8 = 9;
const KEY_IRQ: u8 = 11;
const KEY_ADDRESS: u8 = 0x34;
const CODEC_ADDRESS: u8 = 0x18;
const WIDTH: usize = 240;
const HEIGHT: usize = 135;
const KEY_X: u16 = 256;

// ST7789V2 RDDID, in wire byte order. M5GFX reads the first byte as the low byte.
const PANEL_ID: [u8; 4] = [0x81, 0, 0, 0];

// TI TCA8418 (Rev. G), §§8.6.2–8.6.15. GPIO configuration registers are retained,
// but the attached matrix is the only source of events.
const CFG: usize = 0x01;
const INT_STAT: usize = 0x02;
const KEY_COUNT: usize = 0x03;
const KEY_EVENT_A: usize = 0x04;
const KP_GPIO_1: usize = 0x1d;
const KP_GPIO_2: usize = 0x1e;
const KEY_INT: u8 = 1;
const OVERFLOW: u8 = 1 << 3;

struct Keypad {
    regs: [u8; 0x2f],
    held: [u16; 4],
    events: VecDeque<u8>,
}
impl Default for Keypad {
    fn default() -> Self {
        let mut regs = [0; 0x2f];
        regs[0] = 0x12;
        regs[0x2c..=0x2e].fill(0xff);
        Self { regs, held: [0; 4], events: VecDeque::with_capacity(10) }
    }
}
impl Keypad {
    fn irq_high(&self) -> bool {
        self.regs[CFG] & self.regs[INT_STAT] & (KEY_INT | OVERFLOW) == 0
    }

    fn key(&mut self, x: usize, y: usize, down: bool) {
        // Inverse of M5Cardputer KeyboardReader/TCA8418.cpp's remap.
        let row = x / 2;
        let col = y + 4 * (x % 2);
        let bit = 1 << x;
        if self.regs[KP_GPIO_1] & (1 << row) == 0
            || self.regs[KP_GPIO_2] & (1 << col) == 0
            || (self.held[y] & bit != 0) == down
        {
            return;
        }
        if down { self.held[y] |= bit; } else { self.held[y] &= !bit; }
        if self.events.len() == 10 {
            self.regs[INT_STAT] |= OVERFLOW;
            if self.regs[CFG] & (1 << 5) == 0 { return; }
            self.events.pop_front();
        }
        self.events.push_back((row * 10 + col + 1) as u8 | if down { 0x80 } else { 0 });
        self.regs[INT_STAT] |= KEY_INT;
    }

    fn write(&mut self, reg: usize, value: u8) {
        match reg {
            INT_STAT => {
                self.regs[INT_STAT] &= !value;
                if !self.events.is_empty() { self.regs[INT_STAT] |= KEY_INT; }
            }
            KEY_COUNT => self.regs[KEY_COUNT] = value & 0x70,
            CFG | 0x0e..=0x2e => self.regs[reg] = value,
            _ => {}
        }
    }

    fn read(&mut self, reg: usize) -> u8 {
        match reg {
            KEY_COUNT => self.regs[KEY_COUNT] | self.events.len() as u8,
            KEY_EVENT_A => self.events.pop_front().unwrap_or(0),
            _ => self.regs.get(reg).copied().unwrap_or(0),
        }
    }
}

struct KeypadPort {
    keypad: Arc<Mutex<Keypad>>,
    reg: u8,
    select: bool,
}
impl I2cDevice for KeypadPort {
    fn pins(&self) -> Option<(u8, u8)> { Some((I2C_SDA, I2C_SCL)) }
    fn start(&mut self, read: bool) -> bool {
        self.select = !read;
        true
    }
    fn write(&mut self, value: u8) -> bool {
        if self.select {
            self.reg = value;
            self.select = false;
        } else {
            self.keypad.lock().unwrap().write(self.reg as usize, value);
            self.reg = self.reg.wrapping_add(1);
        }
        true
    }
    fn read(&mut self) -> u8 {
        let reg = self.reg;
        // The event registers mirror the FIFO; each read consumes its oldest entry.
        self.reg = self.reg.wrapping_add(1);
        let reg = if (KEY_EVENT_A..KEY_EVENT_A + 10).contains(&(reg as usize)) {
            KEY_EVENT_A
        } else {
            reg as usize
        };
        self.keypad.lock().unwrap().read(reg)
    }
}

/// Address-only software I2C probe used by M5GFX before it opens a hardware
/// controller. Register operations go through the SoC's I2C peripheral.
struct I2cProbe {
    sda_high: bool,
    scl_high: bool,
    ack: bool,
    bit: Option<u8>,
    address: u8,
}
impl Default for I2cProbe {
    fn default() -> Self {
        Self { sda_high: true, scl_high: true, ack: false, bit: None, address: 0 }
    }
}
impl I2cProbe {
    fn drive(&mut self, cycle: VirtualCycle, sda_high: bool, scl_high: bool, edges: &mut Vec<BoardEdge>) {
        let previous_sda = self.sda_high && !self.ack;
        if self.scl_high && scl_high && self.sda_high != sda_high {
            // START and STOP are the only data transitions while clock is high.
            self.bit = if sda_high { None } else { Some(0) };
            self.address = 0;
            self.ack = false;
        } else if !self.scl_high && scl_high {
            if let Some(bit) = self.bit {
                if bit < 8 { self.address = (self.address << 1) | u8::from(sda_high); }
                self.bit = Some(bit + 1);
            }
        } else if self.scl_high && !scl_high {
            if self.bit == Some(8) {
                self.ack = matches!(self.address >> 1, KEY_ADDRESS | CODEC_ADDRESS | BMI270_ADDRESS);
            } else if self.bit == Some(9) {
                self.ack = false;
                self.bit = None;
            }
        }
        let sda_level = sda_high && !self.ack;
        if sda_level != previous_sda { edges.push(BoardEdge { cycle, pin: I2C_SDA, level: sda_level }); }
        if scl_high != self.scl_high { edges.push(BoardEdge { cycle, pin: I2C_SCL, level: scl_high }); }
        self.sda_high = sda_high;
        self.scl_high = scl_high;
    }
}

pub struct CardputerAdv {
    panel: DcsPanel,
    i2c_probe: I2cProbe,
    keypad: Arc<Mutex<Keypad>>,
    irq_high: bool,
    irq_due: Option<VirtualCycle>,
    edges: Vec<BoardEdge>,
    release_data: bool,
    data_level: Option<bool>,
    clock: bool,
    soft_byte: u8,
    soft_bits: u8,
    read_bit: usize,
    command: u8,
    version: u64,
}
impl CardputerAdv {
    pub fn new() -> Self {
        Self {
            panel: DcsPanel::st7789(), i2c_probe: I2cProbe::default(), keypad: Default::default(), irq_high: true,
            irq_due: None, edges: Vec::new(), release_data: false, data_level: None,
            clock: false, soft_byte: 0, soft_bits: 0, read_bit: 0, command: 0, version: 0,
        }
    }

    fn panel_byte(&mut self, byte: u8) {
        if !self.panel.dc { self.command = byte; }
        let before = (self.panel.pixels_written, self.panel.on, self.panel.sleeping, self.panel.madctl);
        self.panel.byte(byte);
        if before != (self.panel.pixels_written, self.panel.on, self.panel.sleeping, self.panel.madctl) {
            self.version += 1;
        }
    }

    fn read_panel_bit(&mut self, cycle: VirtualCycle, level: bool) {
        if self.data_level != Some(level) {
            self.edges.push(BoardEdge { cycle, pin: LCD_DATA, level });
            self.data_level = Some(level);
        }
    }
}
impl Default for CardputerAdv { fn default() -> Self { Self::new() } }

impl BoardModel for CardputerAdv {
    fn name(&self) -> &'static str { "cardputer-adv" }

    fn gpio_changes(&mut self, changes: &[(u8, bool)]) {
        for &(pin, level) in changes {
            match pin {
                LCD_DC => self.panel.dc = level,
                LCD_RST if !level => { self.panel.reset(); self.version += 1; }
                _ => {}
            }
        }
    }

    fn gpio_output_at(&mut self, cycle: VirtualCycle, changes: &[(u8, bool)], enabled: u64, output: u64) {
        self.gpio_changes(changes);
        let drive = |pin| (enabled & (1u64 << pin) != 0).then(|| output & (1u64 << pin) != 0);
        self.i2c_probe.drive(cycle, drive(I2C_SDA) != Some(false), drive(I2C_SCL) != Some(false), &mut self.edges);
        let clock = drive(LCD_CLOCK);
        let data = drive(LCD_DATA);
        let selected = drive(LCD_CS) == Some(false);
        let reading_id = selected && clock.is_some() && self.panel.dc && self.command == 4;
        if !selected || clock.is_none() {
            self.soft_bits = 0;
            self.read_bit = 0;
        } else if reading_id {
            // Set the next bit on the falling edge. M5GFX releases its open-drain
            // SDA by writing one with output enable still set.
            if clock == Some(false) && self.clock { self.read_bit = self.read_bit.saturating_add(1); }
            let id_bit = self.read_bit.checked_sub(1); // one dummy clock precedes the ID
            let level = id_bit.is_some_and(|bit|
                PANEL_ID.get(bit / 8).is_some_and(|byte| byte & (0x80 >> (bit % 8)) != 0));
            self.read_panel_bit(cycle, level);
        } else if let Some(data) = data {
            self.read_bit = 0;
            if clock == Some(true) && !self.clock {
                self.soft_byte = (self.soft_byte << 1) | u8::from(data);
                self.soft_bits += 1;
                if self.soft_bits == 8 {
                    if let Some(dc) = drive(LCD_DC) { self.panel.dc = dc; }
                    self.panel_byte(self.soft_byte);
                    self.soft_bits = 0;
                }
            }
        }
        if !reading_id && self.data_level.take().is_some() { self.release_data = true; }
        self.clock = clock == Some(true);
    }

    fn uses_spi_pins(&self) -> bool { true }
    fn spi_transfer_pins(&mut self, _host: u8, pins: SpiPins, tx: &[u8], rx_len: usize) -> Vec<u8> {
        if pins.sclk & (1 << LCD_CLOCK) == 0 || pins.mosi & (1 << LCD_DATA) == 0
            || pins.cs & (1 << LCD_CS) == 0
        {
            return vec![0xff; rx_len];
        }
        for &byte in tx { self.panel_byte(byte); }
        let mut rx = vec![0; rx_len];
        if self.command == 4 {
            let n = rx_len.min(PANEL_ID.len());
            rx[..n].copy_from_slice(&PANEL_ID[..n]);
        }
        rx
    }

    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn I2cDevice>)> {
        // Both S3 controllers can be routed to G8/G9. M5GFX probes before
        // M5Unified configures its internal port; ESP-IDF apps may select either.
        let mut devices: Vec<(u8, u8, Box<dyn I2cDevice>)> = Vec::new();
        for bus in 0..2 {
            devices.push((bus, KEY_ADDRESS, Box::new(KeypadPort {
                keypad: self.keypad.clone(), reg: 0, select: false,
            })));
            devices.push((bus, CODEC_ADDRESS, Box::new(Reg8Device::new("es8311", &[(0xfd, 0x83), (0xfe, 0x11)]))));
            devices.push((bus, BMI270_ADDRESS, Box::new(Bmi270::new(Default::default(), crate::periph::CPU_HZ))));
        }
        devices
    }

    fn input_levels(&self) -> Vec<(u8, bool)> {
        vec![(0, true), (I2C_SDA, true), (I2C_SCL, true), (KEY_IRQ, self.keypad.lock().unwrap().irq_high())]
    }

    fn named_pin(&self, name: &str) -> Option<u8> {
        match name { "g0" | "boot" => Some(0), _ => None }
    }

    fn touch_at(&mut self, cycle: VirtualCycle, x: u16, y: u16, down: bool) {
        // Reuse the web/script coordinate input transport. Reserve x >= 256
        // for keys, keeping clicks and pointer releases on the LCD out.
        if (KEY_X..KEY_X + 14).contains(&x) && y < 4 {
            self.keypad.lock().unwrap().key((x - KEY_X) as usize, y as usize, down);
            self.irq_due = Some(cycle.saturating_add(1));
        }
    }

    fn next_deadline(&self) -> Option<VirtualCycle> { self.irq_due }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        if self.irq_due.is_some_and(|due| cycle >= due) { self.irq_due = None; }
        let level = self.keypad.lock().unwrap().irq_high();
        if self.irq_high != level {
            self.irq_high = level;
            self.edges.push(BoardEdge { cycle, pin: KEY_IRQ, level });
        }
    }

    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn released_inputs(&mut self) -> Vec<u8> {
        if std::mem::take(&mut self.release_data) { vec![LCD_DATA] } else { Vec::new() }
    }

    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> {
        let mut frame = vec![0; WIDTH * HEIGHT];
        if self.panel.on && !self.panel.sleeping {
            // Physical glass in landscape: mirrored RAM column -> output row,
            // RAM row -> output column. The 135x240 glass starts at (52,40).
            for (y, out) in frame.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
                for (x, pixel) in out.iter_mut().enumerate() {
                    *pixel = self.panel.gram[(40 + x) * self.panel.cols + 52 + HEIGHT - 1 - y];
                }
            }
        }
        Some((WIDTH as u32, HEIGHT as u32, frame, self.version))
    }

    fn display_version(&self) -> u64 { self.version }
    fn display_frames(&self) -> u64 { self.panel.frames }
    fn gram(&self) -> Option<(Vec<u16>, usize, usize)> {
        Some((self.panel.gram.clone(), self.panel.cols, self.panel.rows))
    }

    fn report(&self) -> String {
        format!("[cardputer-adv] LCD: {} windows, {} pixels, MADCTL {:#04x}",
            self.panel.frames, self.panel.pixels_written, self.panel.madctl)
    }
}
