//! M5Stack Cardputer ADV (K132-Adv): ST7789V2, TCA8418 keypad, ES8311 and BMI270.
//! Wiring: https://docs.m5stack.com/en/core/Cardputer-Adv
use std::collections::VecDeque;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use esp_soc::board::{BoardEdge, BoardModel, SpiPins, VirtualCycle};
use esp_soc::devices::{BMI270_ADDRESS, Bmi270, DcsPanel};
use esp_soc::devices::imu_motion::ImuMotion;

use crate::i2c::I2cDevice;

mod es8311;
use es8311::Es8311;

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
// Physical key labels in M5Cardputer 1.1.1 Keyboard.h, in display row order.
const KEY_NAMES: [[&str; 14]; 4] = [
    ["`", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "=", "Del"],
    ["Tab", "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]", "\\"],
    ["Fn", "Aa", "A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'", "Enter"],
    ["Ctrl", "Opt", "Alt", "Z", "X", "C", "V", "B", "N", "M", ",", ".", "/", "Space"],
];

// M5GFX 0.3.1, generated/esp32s3_board_data.hpp, specs::cardputer::probe_st7789v2:
// RDDID (0x04) matches 0x81 under mask 0xFB. The first byte is the low byte.
// https://github.com/m5stack/M5GFX/blob/0.3.1/src/board_detect/m5/generated/esp32s3_board_data.hpp#L944-L948
const PANEL_ID: [u8; 4] = [0x81, 0, 0, 0];

// TI TCA8418 (SCPS215G), §§8.3.1, 8.3.5 and 8.6.2. GPIO configuration registers are retained,
// but the attached matrix is the only source of events.
const CFG: usize = 0x01;
const INT_STAT: usize = 0x02;
const KEY_COUNT: usize = 0x03;
const KEY_EVENT_A: usize = 0x04;
const KEY_EVENT_B: usize = 0x05;
const KEY_EVENT_J: usize = 0x0d;
const KP_GPIO_1: usize = 0x1d;
const KP_GPIO_2: usize = 0x1e;
const GPIO_PULL_3: usize = 0x2e;
const CFG_AUTO_INCREMENT: u8 = 1 << 7;
const CFG_OVERFLOW_WRAP: u8 = 1 << 5;
const CFG_INTERRUPT_PULSE: u8 = 1 << 4;
const KEY_INT: u8 = 1;
const OVERFLOW: u8 = 1 << 3;
const KEY_IRQ_PULSE_CYCLES: VirtualCycle = crate::periph::CPU_HZ / 1_000_000 * 50;

struct Keypad {
    regs: [u8; 0x2f],
    held: [u16; 4],
    events: VecDeque<u8>,
    reg: usize,
    cycle: VirtualCycle,
    irq_pulse_until: Option<VirtualCycle>,
}
impl Default for Keypad {
    fn default() -> Self {
        let mut regs = [0; 0x2f];
        // Register 0 is reserved in SCPS215G but returned 0xc4 on the Cardputer ADV.
        // CFG still takes the documented power-on value: the SDK enables the IRQs.
        regs[0] = 0xc4;
        Self { regs, held: [0; 4], events: VecDeque::with_capacity(10), reg: 0, cycle: 0, irq_pulse_until: None }
    }
}
impl Keypad {
    fn irq_high(&self) -> bool {
        let cfg = self.regs[CFG];
        let pending = cfg & self.regs[INT_STAT];
        // The overflow interrupt requires wrap mode in addition to its enable bit (TI §8.6.4).
        let key_irq = pending & KEY_INT != 0;
        let overflow_irq = pending & OVERFLOW != 0 && cfg & CFG_OVERFLOW_WRAP != 0;
        self.irq_pulse_until.is_some_and(|until| self.cycle < until) || !(key_irq || overflow_irq)
    }

    fn key(&mut self, x: usize, y: usize, down: bool) {
        // Inverse of M5Cardputer 1.1.1's KeyboardReader/TCA8418.cpp remap.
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
            if self.regs[CFG] & CFG_OVERFLOW_WRAP == 0 { return; }
            self.events.pop_front();
        }
        self.events.push_back((row * 10 + col + 1) as u8 | if down { 0x80 } else { 0 });
        self.regs[INT_STAT] |= KEY_INT;
    }

    fn write(&mut self, reg: usize, value: u8) {
        match reg {
            INT_STAT => {
                let was_low = !self.irq_high();
                self.regs[INT_STAT] &= !value;
                if !self.events.is_empty() { self.regs[INT_STAT] |= KEY_INT; }
                if was_low && value & (KEY_INT | OVERFLOW) != 0 && !self.irq_high()
                    && self.regs[CFG] & CFG_INTERRUPT_PULSE != 0
                {
                    self.irq_pulse_until = Some(self.cycle.saturating_add(KEY_IRQ_PULSE_CYCLES));
                }
            }
            KEY_COUNT => self.regs[KEY_COUNT] = value & 0x40,
            0x19 | 0x1c | 0x1f | 0x22 | 0x25 | 0x28 | 0x2b | GPIO_PULL_3 => self.regs[reg] = value & 0x03,
            CFG | 0x0e..=0x10 | 0x17..=GPIO_PULL_3 => self.regs[reg] = value,
            _ => {}
        }
    }

    fn read(&mut self, reg: usize) -> u8 {
        match reg {
            KEY_COUNT => self.regs[KEY_COUNT] | self.events.len() as u8,
            KEY_EVENT_A => self.events.pop_front().unwrap_or(0),
            KEY_EVENT_B..=KEY_EVENT_J => self.events.get(reg - KEY_EVENT_A).copied().unwrap_or(0),
            _ => self.regs.get(reg).copied().unwrap_or(0),
        }
    }

    fn advance_register(&mut self) {
        if self.regs[CFG] & CFG_AUTO_INCREMENT != 0 && self.reg <= GPIO_PULL_3 {
            self.reg = if self.reg == GPIO_PULL_3 { 0 } else { self.reg + 1 };
        }
    }
}

struct KeypadPort {
    keypad: Arc<Mutex<Keypad>>,
    select: bool,
}
impl I2cDevice for KeypadPort {
    fn pins(&self) -> Option<(u8, u8)> { Some((I2C_SDA, I2C_SCL)) }
    fn start(&mut self, read: bool) -> bool {
        self.select = !read;
        true
    }
    fn write(&mut self, value: u8) -> bool {
        let mut keypad = self.keypad.lock().unwrap();
        if self.select {
            keypad.reg = usize::from(value);
            self.select = false;
        } else {
            let reg = keypad.reg;
            keypad.write(reg, value);
            keypad.advance_register();
        }
        true
    }
    fn read(&mut self) -> u8 {
        let mut keypad = self.keypad.lock().unwrap();
        let reg = keypad.reg;
        let value = keypad.read(reg);
        keypad.advance_register();
        value
    }
}

/// The ESP32-S3 can route either controller to the same physical I2C bus.
/// Both controllers see the same peripheral state, including its register pointer.
struct InternalI2c<T: I2cDevice>(Arc<Mutex<T>>);

impl<T: I2cDevice> I2cDevice for InternalI2c<T> {
    fn pins(&self) -> Option<(u8, u8)> { Some((I2C_SDA, I2C_SCL)) }
    fn start(&mut self, read: bool) -> bool { self.0.lock().unwrap().start(read) }
    fn write(&mut self, value: u8) -> bool { self.0.lock().unwrap().write(value) }
    fn read(&mut self) -> u8 { self.0.lock().unwrap().read() }
    fn stop(&mut self) { self.0.lock().unwrap().stop(); }
    fn stretch_ns(&mut self) -> u64 { self.0.lock().unwrap().stretch_ns() }
    fn stretch_before_ack_ns(&mut self) -> u64 { self.0.lock().unwrap().stretch_before_ack_ns() }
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
    motion: Arc<ImuMotion>,
    imu: Arc<Mutex<Bmi270>>,
    codec: Arc<Mutex<Es8311>>,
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
        let motion = Arc::new(ImuMotion::default());
        // M5Stack's Cardputer-Adv orientation diagram: +X right, +Y towards
        // the screen's top, +Z out of the case. The handling script uses +Y
        // towards the bottom and +Z into the case.
        let imu = Bmi270::new(motion.clone(), crate::periph::CPU_HZ).with_motion_signs([1.0, -1.0, -1.0]);
        Self {
            panel: DcsPanel::st7789(), i2c_probe: I2cProbe::default(), keypad: Default::default(), irq_high: true,
            motion, imu: Arc::new(Mutex::new(imu)),
            codec: Arc::default(),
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
            // M5GFX switches the shared DAT pin to input and samples it before
            // raising SCK. Put the next bit on DAT when SCK falls.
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
        if pins.sclk & (1 << LCD_CLOCK) == 0 || (!tx.is_empty() && pins.mosi & (1 << LCD_DATA) == 0)
            || pins.cs & (1 << LCD_CS) == 0
        {
            return vec![0xff; rx_len];
        }
        for &byte in tx { self.panel_byte(byte); }
        if rx_len == 0 { return Vec::new(); }
        if pins.miso != Some(LCD_DATA) { return vec![0xff; rx_len]; }
        if self.panel.dc && self.command == 0x2e && tx.is_empty() {
            return (0..rx_len).map(|_| self.panel.read_gram_byte()).collect();
        }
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
                keypad: self.keypad.clone(), select: false,
            })));
            devices.push((bus, CODEC_ADDRESS, Box::new(InternalI2c(self.codec.clone()))));
            // Cardputer-Adv schematic p. 3, U7: SDO pulled high, 7-bit address 0x69.
            devices.push((bus, BMI270_ADDRESS, Box::new(InternalI2c(self.imu.clone()))));
        }
        devices
    }

    fn set_imu_motion(&mut self, mode: u32) -> bool { self.motion.mode.store(mode, Relaxed); true }
    fn imu_motion(&self) -> u32 { self.motion.mode.load(Relaxed) }

    fn input_levels(&self) -> Vec<(u8, bool)> {
        vec![(0, true), (I2C_SDA, true), (I2C_SCL, true), (KEY_IRQ, self.keypad.lock().unwrap().irq_high())]
    }

    fn named_pin(&self, name: &str) -> Option<u8> {
        match name { "g0" | "boot" => Some(0), _ => None }
    }

    fn keypad_key(&self, name: &str) -> Option<u8> {
        KEY_NAMES.iter().flatten().position(|key| key.eq_ignore_ascii_case(name)).map(|key| key as u8)
    }

    fn keypad_at(&mut self, cycle: VirtualCycle, key: u8, down: bool) {
        let key = usize::from(key);
        let columns = KEY_NAMES[0].len();
        let (x, y) = (key % columns, key / columns);
        if y < KEY_NAMES.len() {
            self.keypad.lock().unwrap().key(x, y, down);
            self.irq_due = Some(cycle.saturating_add(1));
        }
    }

    fn next_deadline(&self) -> Option<VirtualCycle> {
        self.irq_due.into_iter().chain(self.keypad.lock().unwrap().irq_pulse_until).min()
    }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        self.motion.cycle.store(cycle, Relaxed);
        if self.irq_due.is_some_and(|due| cycle >= due) { self.irq_due = None; }
        let mut keypad = self.keypad.lock().unwrap();
        keypad.cycle = cycle;
        if keypad.irq_pulse_until.is_some_and(|until| cycle >= until) { keypad.irq_pulse_until = None; }
        let level = keypad.irq_high();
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

#[cfg(test)]
mod i2c_tests {
    use super::*;

    fn read_at<const N: usize>(sensor: &mut dyn I2cDevice, reg: u8) -> [u8; N] {
        assert!(sensor.start(false));
        assert!(sensor.write(reg));
        assert!(sensor.start(true));
        let result = std::array::from_fn(|_| sensor.read());
        sensor.stop();
        result
    }

    fn write_at(sensor: &mut dyn I2cDevice, reg: u8, value: u8) {
        assert!(sensor.start(false));
        assert!(sensor.write(reg));
        assert!(sensor.write(value));
        sensor.stop();
    }

    #[test]
    fn cardputer_ports_share_the_devices_on_the_internal_bus() {
        let mut devices = CardputerAdv::new().i2c_devices();
        let mut endpoints = Vec::new();
        for (controller, address, device) in &devices {
            assert_eq!(device.pins(), Some((8, 9)));
            endpoints.push((*controller, *address));
        }
        assert_eq!(endpoints, [(0, 0x34), (0, 0x18), (0, 0x69), (1, 0x34), (1, 0x18), (1, 0x69)]);

        for (address, id_reg, id, config) in [(0x18, 0xfd, 0x83, 0x32), (0x69, 0, 0x24, 0x43)] {
            let mut endpoints = devices.iter_mut().filter(|(_, addr, _)| *addr == address);
            let (_, _, first) = endpoints.next().unwrap();
            let (_, _, second) = endpoints.next().unwrap();
            assert_eq!(read_at(&mut **first, id_reg), [id]);
            write_at(&mut **first, config, 4);
            assert_eq!(read_at(&mut **second, config), [4]);
        }
    }

    #[test]
    fn cardputer_bmi270_clock_and_motion_follow_the_board() {
        let mut board = CardputerAdv::new();
        let mut devices = board.i2c_devices();
        let (_, _, imu) = devices.iter_mut().find(|(_, addr, _)| *addr == 0x69).unwrap();
        write_at(&mut **imu, 0x7d, 0x06); // Enable accelerometer and gyro.
        let accel = |device: &mut dyn I2cDevice| {
            let raw: [u8; 6] = read_at(device, 0x0c);
            std::array::from_fn::<_, 3, _>(|axis| i16::from_le_bytes([raw[2 * axis], raw[2 * axis + 1]]))
        };
        assert_eq!(board.imu_motion(), 0);
        assert_eq!(accel(&mut **imu), [0, 0, 4096], "face up, +1 g on raw Z");
        board.advance_to(2 * crate::periph::CPU_HZ);
        assert_eq!(read_at(&mut **imu, 0x18), [0x00, 0xc8, 0x00]);
        assert!(board.set_imu_motion(1));
        assert_eq!(board.imu_motion(), 1);
        assert_eq!(accel(&mut **imu), [0, 4096, 0], "upright, +1 g on raw Y");
        board.advance_to(13 * crate::periph::CPU_HZ / 2);
        let [x, y, z] = accel(&mut **imu);
        assert!(x < 0 && y > 0 && z > 0, "screen roll/lean in raw sensor axes: {x}, {y}, {z}");
        board.set_imu_motion(0);
        assert_eq!(accel(&mut **imu), [0, 0, 4096]);
    }

    #[test]
    fn cardputer_internal_bus_forwards_a_device_hold() {
        struct Holder;
        impl I2cDevice for Holder {
            fn write(&mut self, _: u8) -> bool { true }
            fn read(&mut self) -> u8 { 0 }
            fn stretch_ns(&mut self) -> u64 { 1234 }
            fn stretch_before_ack_ns(&mut self) -> u64 { 5678 }
        }
        let mut bus = InternalI2c(Arc::new(Mutex::new(Holder)));
        assert_eq!((bus.stretch_ns(), bus.stretch_before_ack_ns()), (1234, 5678));
    }
}

#[cfg(test)]
mod detection_tests;

#[cfg(test)]
mod display_tests;

#[cfg(test)]
mod keypad_tests;
