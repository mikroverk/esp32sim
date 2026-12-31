//! A Bosch BMP180 barometric pressure and temperature sensor on I2C (0x77), modelled from
//! datasheet BST-BMP180-DS000-09 revision 2.5. Section numbers below are that revision:
//!
//! - 3.4 (Table 5) and 5.5: the 11 calibration words at 0xAA..0xBF, MSB first; 3.5 (Figure 4)
//!   types AC4..AC6 unsigned and the rest two's complement.
//! - 4 (Figure 6) and 5.4 (Table 8): `ctrl_meas` at 0xF4 takes 0x2E (temperature) or
//!   0x34 | oss << 6 (pressure). Bit 5 (`sco`) reads set while a conversion runs; here it only
//!   ever reads clear, because the conversion completes in the write that starts it.
//! - 5.5 and 3.5 (Figure 4): the result at 0xF6..0xF8, MSB first. UT is 16 bits; UP is 16 + oss
//!   bits, left-aligned, so the 24-bit read is shifted right by 8 - oss.
//! - 4 (Figure 6): chip ID 0x55 at 0xD0; 0xB6 written to `soft_reset` at 0xE0 runs the power-on
//!   reset; `out_msb` resets to 0x80.
//! - 3.5: the integer compensation, reproduced verbatim.
//!
//! The calibration is the 3.5 worked example, and the default raw values are its UT 27898 and
//! UP 23843 (oss 0), which compensate to exactly 150 (15.0 °C) and 69964 Pa. Adafruit BMP085
//! Library 1.2.4 reads the ID, the calibration block and the results this way.
use esp_periph::i2c::I2cDevice;

/// The BMP180's fixed address.
pub const BMP180_ADDRESS: u8 = 0x77;

const CHIP_ID: u8 = 0x55;
const REG_CALIB: usize = 0xAA;
const REG_ID: usize = 0xD0;
const REG_RESET: u8 = 0xE0;
const REG_CTRL_MEAS: u8 = 0xF4;
const REG_OUT: usize = 0xF6;
const RESET_MAGIC: u8 = 0xB6;
const CMD_TEMPERATURE: u8 = 0x2E;
const CMD_PRESSURE: u8 = 0x34;
const SCO: u8 = 0x20;

// Datasheet 3.5 worked-example calibration.
const AC1: i64 = 408;
const AC2: i64 = -72;
const AC3: i64 = -14383;
const AC4: i64 = 32741;
const AC5: i64 = 32757;
const AC6: i64 = 23153;
const B1: i64 = 6190;
const B2: i64 = 4;
const MB: i64 = -32768;
const MC: i64 = -8711;
const MD: i64 = 2868;
/// The calibration words in register order, 0xAA first.
const CALIBRATION: [i64; 11] = [AC1, AC2, AC3, AC4, AC5, AC6, B1, B2, MB, MC, MD];

/// Raw temperature the datasheet compensates to 15.0 °C.
const EXAMPLE_UT: i64 = 27898;

/// The operating range the setter clamps to (-40..85 °C, 300..1100 hPa).
const TEMPERATURE_RANGE: (f64, f64) = (-40.0, 85.0);
const PRESSURE_RANGE: (f64, f64) = (30_000.0, 110_000.0);

/// Datasheet 3.5: B5, shared by the temperature and pressure compensation.
fn b5(ut: i64) -> i64 {
    let x1 = ((ut - AC6) * AC5) >> 15;
    let x2 = (MC << 11) / (x1 + MD);
    x1 + x2
}

/// Datasheet 3.5: temperature in 0.1 °C.
fn temperature(ut: i64) -> i64 {
    (b5(ut) + 8) >> 4
}

/// Datasheet 3.5: B3, the pressure offset for one oversampling setting.
fn b3(b5: i64, oss: u8) -> i64 {
    let b6 = b5 - 4000;
    let x1 = (B2 * ((b6 * b6) >> 12)) >> 11;
    let x2 = (AC2 * b6) >> 11;
    let x3 = x1 + x2;
    (((AC1 * 4 + x3) << oss) + 2) / 4
}

/// Datasheet 3.5: pressure in Pa.
fn pressure(up: i64, b5: i64, oss: u8) -> i64 {
    let b6 = b5 - 4000;
    let x1 = (AC3 * b6) >> 13;
    let x2 = (B1 * ((b6 * b6) >> 12)) >> 16;
    let x3 = ((x1 + x2) + 2) >> 2;
    let b4 = (AC4 * (x3 + 32768)) >> 15;
    // B7 is unsigned long in the datasheet: from 0x80000000 it divides before doubling.
    let b7 = (up - b3(b5, oss)) * (50000 >> oss);
    let p = if b7 < 0x8000_0000 {
        (b7 * 2) / b4
    } else {
        (b7 / b4) * 2
    };
    let x1 = ((p >> 8) * (p >> 8) * 3038) >> 16;
    let x2 = (-7357 * p) >> 16;
    p + ((x1 + x2 + 3791) >> 4)
}

/// The raw code in `lo..=hi` whose compensated value is nearest `target`. `f` must be
/// non-decreasing over the range, which both compensations are.
fn nearest_code(mut lo: i64, mut hi: i64, target: i64, f: impl Fn(i64) -> i64) -> i64 {
    let min = lo;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if f(mid) < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo > min && (f(lo - 1) - target).abs() <= (f(lo) - target).abs() {
        lo - 1
    } else {
        lo
    }
}

/// Register file, staged reading and I2C state of one BMP180.
pub struct Bmp180 {
    regs: [u8; 256],
    /// Register pointer; reads and writes advance it.
    ptr: u8,
    /// The next written byte is a register address.
    address_next: bool,
    /// Raw temperature for the staged reading.
    ut: i64,
    /// Staged physical reading (°C, Pa).
    reading: (f64, f64),
}

impl Default for Bmp180 {
    fn default() -> Self {
        Self::new()
    }
}

impl Bmp180 {
    /// A BMP180 after power-on, reading the datasheet example (15.0 °C, 69964 Pa).
    pub fn new() -> Self {
        let mut device = Self {
            regs: [0; 256],
            ptr: 0,
            address_next: true,
            ut: EXAMPLE_UT,
            reading: (15.0, 69964.0),
        };
        device.reset();
        device
    }

    /// Power-on register values (datasheet 4, Figure 6). The staged reading is the host's, not
    /// the part's, so a reset keeps it.
    fn reset(&mut self) {
        self.regs = [0; 256];
        for (i, word) in CALIBRATION.iter().enumerate() {
            let at = REG_CALIB + i * 2;
            self.regs[at..at + 2].copy_from_slice(&(*word as u16).to_be_bytes());
        }
        self.regs[REG_ID] = CHIP_ID;
        self.regs[REG_OUT] = 0x80;
    }

    /// Stage a reading for the next conversions. Values are clamped to the operating range;
    /// non-finite inputs leave the reading unchanged. Raw codes are searched so the datasheet
    /// compensation returns the nearest value it can.
    pub fn set_reading(&mut self, deg_c: f64, pa: f64) {
        if !deg_c.is_finite() || !pa.is_finite() {
            return;
        }
        let deg_c = deg_c.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1);
        let pa = pa.clamp(PRESSURE_RANGE.0, PRESSURE_RANGE.1);
        self.reading = (deg_c, pa);
        let deci_c = (deg_c * 10.0).round() as i64;
        self.ut = nearest_code(20_000, 45_000, deci_c, temperature);
    }

    /// The staged reading (°C, Pa).
    pub fn reading(&self) -> (f64, f64) {
        self.reading
    }

    /// A `ctrl_meas` write: run the conversion it starts and leave its result at 0xF6.
    fn start_conversion(&mut self, cmd: u8) {
        if cmd == CMD_TEMPERATURE {
            self.regs[REG_OUT..REG_OUT + 2].copy_from_slice(&(self.ut as u16).to_be_bytes());
        } else if cmd & 0x3F == CMD_PRESSURE {
            let oss = cmd >> 6;
            let b5 = b5(self.ut);
            let target = self.reading.1.round() as i64;
            let max_code = (1 << (16 + oss)) - 1;
            let up = nearest_code(b3(b5, oss).max(0), max_code, target, |up| {
                pressure(up, b5, oss)
            });
            let bytes = ((up as u32) << (8 - oss)).to_be_bytes();
            self.regs[REG_OUT..REG_OUT + 3].copy_from_slice(&bytes[1..]);
        }
        // The conversion has already finished, so `sco` reads clear.
        self.regs[REG_CTRL_MEAS as usize] = cmd & !SCO;
    }
}

impl I2cDevice for Bmp180 {
    fn start(&mut self, read: bool) -> bool {
        if !read {
            self.address_next = true;
        }
        true
    }

    fn write(&mut self, byte: u8) -> bool {
        if self.address_next {
            self.ptr = byte;
            self.address_next = false;
            return true;
        }
        // Calibration, ID and results are read-only; only these two registers take writes.
        match self.ptr {
            REG_CTRL_MEAS => self.start_conversion(byte),
            REG_RESET if byte == RESET_MAGIC => self.reset(),
            _ => {}
        }
        self.ptr = self.ptr.wrapping_add(1);
        true
    }

    fn read(&mut self) -> u8 {
        let value = self.regs[self.ptr as usize];
        self.ptr = self.ptr.wrapping_add(1);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(d: &mut Bmp180, reg: u8, n: usize) -> Vec<u8> {
        d.start(false);
        d.write(reg);
        d.start(true);
        (0..n).map(|_| d.read()).collect()
    }

    fn write(d: &mut Bmp180, reg: u8, value: u8) {
        d.start(false);
        d.write(reg);
        d.write(value);
    }

    #[test]
    fn datasheet_example() {
        assert_eq!(temperature(27898), 150);
        assert_eq!(pressure(23843, b5(27898), 0), 69964);
    }

    /// Values from a separate reimplementation of the datasheet 3.5 code with C integer
    /// semantics (truncating division, arithmetic shifts), covering every oversampling
    /// setting and the rounding terms the worked example doesn't exercise.
    #[test]
    fn compensation_vectors() {
        assert_eq!(temperature(27892), 150);
        assert_eq!(temperature(30000), 313);
        assert_eq!(temperature(25000), -121);
        for (up, ut, oss, pa) in [
            (23843, 27898, 0, 69964),
            (23872, 27898, 0, 70050),
            (47686, 27898, 1, 69962),
            (95372, 27898, 2, 69963),
            (190744, 27898, 3, 69963),
            (40000, 30000, 1, 60649),
            (150000, 25000, 3, 51431),
        ] {
            assert_eq!(pressure(up, b5(ut), oss), pa, "UP {up} UT {ut} oss {oss}");
        }
    }

    #[test]
    fn setter_clamps_to_the_operating_range() {
        let mut d = Bmp180::new();
        d.set_reading(200.0, 200_000.0);
        assert_eq!(d.reading(), (85.0, 110_000.0));
        d.set_reading(-100.0, 0.0);
        assert_eq!(d.reading(), (-40.0, 30_000.0));
    }

    /// Adafruit BMP085 1.2.4 `begin` reads the ID and the calibration block; each reading
    /// writes 0x2E or 0x34 | oss << 6 to 0xF4 and reads the result from 0xF6.
    #[test]
    fn adafruit_sequence_and_all_oversampling() {
        let mut d = Bmp180::new();
        assert_eq!(read(&mut d, 0xD0, 1), [0x55]);
        assert_eq!(
            read(&mut d, 0xAA, 22),
            [
                1, 152, 255, 184, 199, 209, 127, 229, 127, 245, 90, 113, 24, 46, 0, 4, 128, 0, 221,
                249, 11, 52
            ]
        );
        for t in [-40.0, 15.0, 25.0, 85.0] {
            for p in [30000.0, 69964.0, 101325.0, 110000.0] {
                d.set_reading(t, p);
                write(&mut d, 0xF4, 0x2E);
                assert_eq!(read(&mut d, 0xF4, 1), [0x0E]);
                let out = read(&mut d, 0xF6, 2);
                let ut = u16::from_be_bytes([out[0], out[1]]) as i64;
                assert_eq!(temperature(ut), (t * 10.0_f64).round() as i64);
                for oss in 0..4 {
                    write(&mut d, 0xF4, 0x34 | oss << 6);
                    assert_eq!(read(&mut d, 0xF4, 1)[0] & SCO, 0);
                    let out = read(&mut d, 0xF6, 3);
                    let raw = ((out[0] as i64) << 16) | ((out[1] as i64) << 8) | out[2] as i64;
                    let up = raw >> (8 - oss);
                    let error = |up: i64| (pressure(up, b5(ut), oss) - p as i64).abs();
                    assert!(error(up) <= 2);
                    // The nearest code at this oss: a coarser setting's code is within 2 Pa too.
                    assert!(error(up - 1) >= error(up) && error(up + 1) >= error(up), "{t} C {p} Pa oss {oss}: UP {up}");
                }
            }
        }
    }

    #[test]
    fn reset_read_only_and_wrap() {
        let mut d = Bmp180::new();
        write(&mut d, 0xAA, 0);
        write(&mut d, 0xD0, 0);
        assert_eq!(read(&mut d, 0xAA, 2), [1, 152]);
        assert_eq!(read(&mut d, 0xD0, 1), [0x55]);
        write(&mut d, 0xF4, 0x2E);
        write(&mut d, 0xE0, 0);
        assert_eq!(read(&mut d, 0xF4, 1), [0x0E]);
        write(&mut d, 0xE0, 0xB6);
        assert_eq!(read(&mut d, 0xF4, 1), [0]);
        assert_eq!(read(&mut d, 0xF6, 3), [0x80, 0, 0]);
        assert_eq!(read(&mut d, 0xFF, 2).len(), 2);
        d.set_reading(f64::NAN, 1.0);
        assert_eq!(d.reading(), (15.0, 69964.0));
    }
}
