//! Injoinic IP5306 power bank chip on I2C (0x75), the I2C variant M5Stack fits: what M5Unified
//! 0.3.1 reads and writes (`utility/power/IP5306_Class.inl`, `utility/Power_Class.inl`).
//!
//! The first byte of a write selects a register; reads and further writes move on by one. M5Unified
//! only does single-byte transfers and notes that the register document names no auto-increment.
//!
//! - REG 00 SYS_CTL0: bit 4 charge enable, bit 5 boost enable, bit 1 boost kept on at light load.
//! - REG 70 bit 3: charging is switched on (it stays set when the battery is full).
//! - REG 71 bit 3: the battery is full.
//! - REG 78 bits 7:4: the four charge LEDs, a set bit being a dark one: 0x0 100 %, 0x8 75 %,
//!   0xC 50 %, 0xE 25 %, 0xF 0 %, as `getBatteryLevel` decodes them.
//! - Everything else is storage. REG 00..02 and 20..24 start at what `Power_Class::begin` programs
//!   into them for the M5Stack, not at the chip's reset values. The other bits of REG 70 and 71, and
//!   REG 72 and 77, read what one M5Stack Basic (USB power, battery charging) returned.
//!
//! The battery's percentage (or none) and USB power are host inputs. How they reach the status
//! registers is a rule of this model: charging is on with USB power, a battery and REG 00 bit 4;
//! the battery is full at 100 %; each LED stands for a started quarter. The chip has no register
//! for the battery voltage. Not modelled: the boost output, light-load shutdown and the power key.
use std::sync::{Arc, Mutex};
use esp_periph::i2c::I2cDevice;

pub const IP5306_ADDRESS: u8 = 0x75;
const SYS_CTL0: u8 = 0x00;
const CHARGE_ENABLE: u8 = 1 << 4;
const STATUS_BIT: u8 = 1 << 3;

/// Host inputs and registers, shared between the board and the I2C controllers.
pub struct Ip5306State {
    regs: [u8; 256],
    /// charge in percent, or no battery
    pub battery: Option<u8>,
    pub usb: bool,
}
pub type Ip5306Shared = Arc<Mutex<Ip5306State>>;
impl Default for Ip5306State {
    fn default() -> Self {
        let mut regs = [0; 256];
        for (reg, value) in [(0x00, 0x31), (0x01, 0x1d), (0x02, 0x6c), (0x21, 0x09), (0x22, 0x02), (0x23, 0xae), (0x24, 0xc1),
                             (0x70, 0x91), (0x71, 0x70), (0x72, 0x61), (0x77, 0x80)] { regs[reg] = value; }
        Ip5306State { regs, battery: Some(90), usb: true }
    }
}
impl Ip5306State {
    pub fn charging(&self) -> bool { self.usb && self.battery.is_some() && self.regs[SYS_CTL0 as usize] & CHARGE_ENABLE != 0 }
    pub fn read(&self, reg: u8) -> u8 {
        let value = self.regs[reg as usize];
        match reg {
            0x70 => value | if self.charging() { STATUS_BIT } else { 0 },
            0x71 => value | if self.battery == Some(100) { STATUS_BIT } else { 0 },
            0x78 => match self.battery.unwrap_or(0) { 0 => 0xf0, 1..=25 => 0xe0, 26..=50 => 0xc0, 51..=75 => 0x80, _ => 0x00 },
            _ => value,
        }
    }
    pub fn write(&mut self, reg: u8, value: u8) { if !(0x70..=0x78).contains(&reg) { self.regs[reg as usize] = value; } }
}

/// One I2C attachment of the chip. `pins` are the board's (SDA, SCL), so that either controller
/// routed to them reaches it.
pub struct Ip5306 { state: Ip5306Shared, pins: (u8, u8), ptr: u8, first: bool }
impl Ip5306 { pub fn new(state: Ip5306Shared, pins: (u8, u8)) -> Self { Ip5306 { state, pins, ptr: 0, first: true } } }
impl I2cDevice for Ip5306 {
    fn pins(&self) -> Option<(u8, u8)> { Some(self.pins) }
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b; self.first = false; return true; }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).write(self.ptr, b);
        self.ptr = self.ptr.wrapping_add(1);
        true
    }
    fn read(&mut self) -> u8 {
        let value = self.state.lock().unwrap_or_else(|e| e.into_inner()).read(self.ptr);
        self.ptr = self.ptr.wrapping_add(1);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(d: &mut Ip5306, reg: u8) -> u8 { d.start(false); d.write(reg); d.start(true); d.read() }
    fn write(d: &mut Ip5306, reg: u8, value: u8) { d.start(false); d.write(reg); d.write(value); }

    /// The registers an M5Stack Basic returned after M5Unified's setup, USB plugged in and charging.
    #[test]
    fn reads_what_the_board_returned() {
        let mut d = Ip5306::new(Default::default(), (21, 22));
        let measured = [(0x00, 0x31), (0x01, 0x1d), (0x02, 0x6c), (0x20, 0x00), (0x21, 0x09), (0x22, 0x02), (0x23, 0xae), (0x24, 0xc1),
                        (0x70, 0x99), (0x71, 0x70), (0x72, 0x61), (0x77, 0x80), (0x78, 0x00)];
        for (reg, value) in measured { assert_eq!(read(&mut d, reg), value, "REG {reg:02X}"); }
    }

    #[test]
    fn status_follows_usb_battery_and_charge_enable() {
        let state = Ip5306Shared::default();
        let mut d = Ip5306::new(state.clone(), (21, 22));
        write(&mut d, 0x00, 0x21);
        assert_eq!(read(&mut d, 0x70) & 8, 0, "charge enable cleared");
        write(&mut d, 0x00, 0x31);
        state.lock().unwrap().usb = false;
        assert_eq!(read(&mut d, 0x70) & 8, 0, "no USB power");
        state.lock().unwrap().usb = true;
        for (percent, leds) in [(100, 0x00), (76, 0x00), (75, 0x80), (50, 0xc0), (25, 0xe0), (1, 0xe0), (0, 0xf0)] {
            state.lock().unwrap().battery = Some(percent);
            assert_eq!((read(&mut d, 0x78), read(&mut d, 0x71) & 8 != 0), (leds, percent == 100), "{percent} %");
        }
        state.lock().unwrap().battery = None;
        assert_eq!((read(&mut d, 0x70) & 8, read(&mut d, 0x78)), (0, 0xf0));
        write(&mut d, 0x78, 0x00);
        assert_eq!(read(&mut d, 0x78), 0xf0, "status registers are read-only");
    }
}
