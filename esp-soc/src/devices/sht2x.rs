//! HTU21D, SHT21 and Si7021 temperature/humidity sensors at 0x40.
//!
//! Measurement commands, user register and CRC follow HTU21D datasheet rev 3 §3.1–3.5,
//! SHT21 datasheet v4 §5 and Si7021 rev 1.2 §5.1–5.5. Conversions complete on command.
//! Adafruit HTU21DF 1.1.2 and Adafruit Si7021 1.5.3 use the no-hold commands.
use esp_periph::i2c::I2cDevice;

use super::Measured;

pub const SHT2X_ADDRESS: u8 = 0x40;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sht2xVariant { Htu21d, Sht21, Si7021 }

fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        crc ^= byte;
        for _ in 0..8 { crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x31 } else { crc << 1 }; }
    }
    crc
}

pub struct Sht2x {
    variant: Sht2xVariant,
    temperature: f32,
    humidity: f32,
    user: u8,
    previous_temperature: u16,
    cmd: [u8; 2],
    cmd_len: usize,
    reply: [u8; 8],
    rx_pos: usize,
    /// Measurements taken, and the last temperature and humidity codes (status bits clear).
    conversions: u64,
    last: [Option<u16>; 2],
}

impl Sht2x {
    pub fn new(variant: Sht2xVariant) -> Self {
        let user = if variant == Sht2xVariant::Si7021 { 0x3a } else { 0x02 };
        Self { variant, temperature: 25.0, humidity: 50.0, user, previous_temperature: 0,
            cmd: [0; 2], cmd_len: 0, reply: [0xff; 8], rx_pos: 0, conversions: 0, last: [None; 2] }
    }
    /// Values in degrees Celsius and percent relative humidity.
    pub fn set_reading(&mut self, temperature: f32, humidity: f32) {
        self.temperature = temperature;
        self.humidity = humidity;
    }
    pub fn reading(&self) -> (f32, f32) { (self.temperature, self.humidity) }
    fn code(value: f32, offset: f32, span: f32, bits: u32) -> u16 {
        let step = (1u32 << (16 - bits)) as f32;
        (((value + offset) * 65536.0 / span / step).round() * step).clamp(0.0, 65536.0 - step) as u16
    }
    fn temperature_code(&self) -> u16 {
        let r = (((self.user >> 6) & 2) | (self.user & 1)) as usize;
        Self::code(self.temperature, 46.85, 175.72, [14, 12, 13, 11][r])
    }
    fn respond(&mut self, bytes: &[u8]) {
        self.reply = [0xff; 8];
        self.reply[..bytes.len()].copy_from_slice(bytes);
    }
    fn measure(&mut self, humidity: bool) {
        let t = self.temperature_code();
        let r = (((self.user >> 6) & 2) | (self.user & 1)) as usize;
        self.conversions += 1;
        let code = if humidity {
            // The Si7021 measures temperature with every humidity conversion (§5.1.2).
            if self.variant == Sht2xVariant::Si7021 {
                self.previous_temperature = t;
                self.last[0] = Some(t);
            }
            Self::code(self.humidity, 6.0, 125.0, [12, 8, 10, 11][r]) | 2
        } else { t };
        self.last[usize::from(humidity)] = Some(code & !3);
        let [a, b] = code.to_be_bytes();
        self.respond(&[a, b, crc8(&[a, b])]);
    }
}

/// Channel 0 is temperature in °C and channel 1 relative humidity in %, from the last code of
/// each, by the datasheets' conversion formulas (HTU21D §3.5, Si7021 §5.1.1 and §5.1.2).
impl Measured for Sht2x {
    fn conversions(&self) -> u64 { self.conversions }

    fn measured(&self, channel: usize) -> Option<f64> {
        let code = f64::from((*self.last.get(channel)?)?);
        Some(if channel == 0 { -46.85 + 175.72 * code / 65536.0 } else { -6.0 + 125.0 * code / 65536.0 })
    }
}

impl I2cDevice for Sht2x {
    fn start(&mut self, read: bool) -> bool {
        if read { self.rx_pos = 0; } else { self.cmd_len = 0; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.cmd_len >= self.cmd.len() { return false; }
        self.cmd[self.cmd_len] = b;
        self.cmd_len += 1;
        let si = self.variant == Sht2xVariant::Si7021;
        match (self.cmd_len, self.cmd[0], b) {
            (1, 0xe3 | 0xf3, _) => self.measure(false),
            (1, 0xe5 | 0xf5, _) => self.measure(true),
            (1, 0xe7, _) => self.respond(&[self.user]),
            (1, 0xfe, _) => {
                self.user = if si { 0x3a } else { 0x02 | (self.user & 4) };
                self.respond(&[]);
            }
            (1, 0xe0, _) if si => self.respond(&self.previous_temperature.to_be_bytes()),
            (1, 0xe6, _) => (),
            (1, 0xfa | 0xfc | 0x84, _) if si => (),
            (2, 0xe6, _) => {
                let mask = if si { 0x85 } else { 0x87 };
                self.user = (self.user & !mask) | (b & mask);
            }
            (2, 0xfa, 0x0f) if si => {
                let a = [0x53, 0x49, 0x37, 0x01];
                self.respond(&[a[0], crc8(&a[0..1]), a[1], crc8(&a[1..2]), a[2], crc8(&a[2..3]), a[3], crc8(&a[3..4])]);
            }
            (2, 0xfc, 0xc9) if si => {
                let a = [0x15, 0xff]; let b = [0xff, 0xff];
                self.respond(&[a[0], a[1], crc8(&a), b[0], b[1], crc8(&b)]);
            }
            (2, 0x84, 0xb8) if si => self.respond(&[0x20]),
            _ => return false,
        }
        true
    }
    fn read(&mut self) -> u8 {
        let byte = self.reply.get(self.rx_pos).copied().unwrap_or(0xff);
        self.rx_pos = self.rx_pos.saturating_add(1);
        byte
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(d: &mut Sht2x, bytes: &[u8], n: usize) -> Vec<u8> {
        assert!(d.start(false));
        for &b in bytes { assert!(d.write(b)); }
        assert!(d.start(true));
        (0..n).map(|_| d.read()).collect()
    }
    #[test]
    fn datasheet_crc_example() {
        // HTU21D datasheet CRC worked example: 68 3a -> 7c.
        assert_eq!(crc8(&[0x68, 0x3a]), 0x7c);
        let mut d = Sht2x::new(Sht2xVariant::Htu21d);
        d.set_reading(25.0, -6.0 + 125.0 * 0x6830 as f32 / 65536.0);
        // Independent formula: RH = -6 + 125 * 0x6830 / 65536; status is 2.
        // Polynomial long division with 0x131 and init 0 gives CRC 0xc5 for 68 32.
        assert_eq!(command(&mut d, &[0xf5], 3), [0x68, 0x32, 0xc5]);
    }
    #[test]
    fn measurement_commands_and_user_register() {
        for variant in [Sht2xVariant::Htu21d, Sht2xVariant::Sht21, Sht2xVariant::Si7021] {
            let mut d = Sht2x::new(variant);
            d.set_reading(21.5, 40.0);
            for c in [0xe3, 0xf3] { assert_eq!(command(&mut d, &[c], 3), [0x63, 0x94, 0x85]); }
            for c in [0xe5, 0xf5] { assert_eq!(command(&mut d, &[c], 3), [0x5e, 0x32, 0x2d]); }
            command(&mut d, &[0xe6, 0xff], 0);
            assert_eq!(command(&mut d, &[0xe7], 1)[0], if variant == Sht2xVariant::Si7021 { 0xbf } else { 0x87 });
            command(&mut d, &[0xfe], 0);
            assert_eq!(command(&mut d, &[0xe7], 1)[0], if variant == Sht2xVariant::Si7021 { 0x3a } else { 0x06 });
        }
    }
    #[test]
    fn resolution_heater_mask_and_reset() {
        // Independent rounding of datasheet inverse formulas at 21.5 C and 40 %RH.
        for variant in [Sht2xVariant::Htu21d, Sht2xVariant::Sht21, Sht2xVariant::Si7021] {
            let mut d = Sht2x::new(variant);
            d.set_reading(21.5, 40.0);
            for (res, temp, rh) in [(0x00, 0x6394u16, 0x5e32u16), (0x01, 0x6390, 0x5e02),
                                    (0x80, 0x6390, 0x5e42), (0x81, 0x63a0, 0x5e42)] {
                command(&mut d, &[0xe6, res], 0);
                let t = command(&mut d, &[0xe3], 2);
                let h = command(&mut d, &[0xe5], 2);
                assert_eq!(u16::from_be_bytes([t[0], t[1]]), temp, "RES={res:#x}");
                assert_eq!(u16::from_be_bytes([h[0], h[1]]), rh, "RES={res:#x}");
            }
            let default = if variant == Sht2xVariant::Si7021 { 0x3a } else { 0x02 };
            let mask = if variant == Sht2xVariant::Si7021 { 0x85 } else { 0x87 };
            command(&mut d, &[0xe6, 0x04], 0);
            assert_eq!(command(&mut d, &[0xe7], 1), [(default & !mask) | 4]);
            command(&mut d, &[0xe6, 0x00], 0);
            assert_eq!(command(&mut d, &[0xe7], 1), [default & !mask]);
            command(&mut d, &[0xe6, 0x81], 0);
            command(&mut d, &[0xfe], 0);
            assert_eq!(command(&mut d, &[0xe7], 1), [default]);
        }
    }
    #[test]
    fn si7021_driver_identification_and_previous_temperature() {
        let mut d = Sht2x::new(Sht2xVariant::Si7021);
        d.set_reading(21.5, 40.0);
        command(&mut d, &[0xf5], 3);
        d.set_reading(30.0, 40.0);
        assert_eq!(command(&mut d, &[0xe0], 2), [0x63, 0x94]);
        assert_eq!(command(&mut d, &[0xfc, 0xc9], 6), [0x15, 0xff, 0xb5, 0xff, 0xff, 0x2d]);
        assert_eq!(command(&mut d, &[0xfa, 0x0f], 8), [0x53, 0x2d, 0x49, 0xb5, 0x37, 0x52, 0x01, 0x31]);
        assert_eq!(command(&mut d, &[0x84, 0xb8], 1), [0x20]);
    }

    #[test]
    fn measured_decodes_the_last_code_of_each_channel() {
        let mut d = Sht2x::new(Sht2xVariant::Htu21d);
        assert_eq!((d.conversions(), d.measured(0), d.measured(1)), (0, None, None));
        let t = command(&mut d, &[0xf3], 3);
        let code = f64::from(u16::from_be_bytes([t[0], t[1]]) & !3);
        assert_eq!(d.measured(0), Some(-46.85 + 175.72 * code / 65536.0));
        assert!((d.measured(0).unwrap() - 25.0).abs() < 0.01);
        assert_eq!((d.conversions(), d.measured(1)), (1, None));
        d.set_reading(30.0, 60.0);
        command(&mut d, &[0xf5], 3);
        assert_eq!(d.conversions(), 2);
        assert!((d.measured(1).unwrap() - 60.0).abs() < 0.01);
        assert!((d.measured(0).unwrap() - 25.0).abs() < 0.01, "HTU21D humidity leaves temperature alone");
        assert_eq!(d.measured(2), None);
        // The Si7021 measures temperature along with humidity.
        let mut si = Sht2x::new(Sht2xVariant::Si7021);
        si.set_reading(30.0, 60.0);
        command(&mut si, &[0xf5], 3);
        assert!((si.measured(0).unwrap() - 30.0).abs() < 0.01);
    }
}
