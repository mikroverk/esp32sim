//! TE MS5611-01BA03 (datasheet rev B3, figures 2–4) and MS5837-30BA (rev C5,
//! figures 1 and 9–10): command I2C barometers with PROM CRC4 and 24-bit ADC.
//! Conversions and reset complete immediately; no clock or conversion latency is modelled.
use esp_periph::i2c::I2cDevice;

const MS5611_C: [u16; 6] = [40127, 36924, 23317, 23282, 33464, 28312];
const MS5837_C: [u16; 6] = [34982, 36352, 20328, 22354, 26646, 26146];

// TE AN520 CRC4, with the appropriate CRC field cleared by the caller.
fn crc4(words: &[u16; 8]) -> u16 {
    let mut rem = 0u16;
    for i in 0..16 {
        rem ^= if i % 2 == 0 { words[i / 2] >> 8 } else { words[i / 2] & 0xff };
        for _ in 0..8 {
            rem = if rem & 0x8000 != 0 { (rem << 1) ^ 0x3000 } else { rem << 1 };
        }
    }
    (rem >> 12) & 15
}

// Datasheet first and second order: output is hundredths of °C and Pa.
fn compensate(ms5837: bool, c: &[u16; 6], d1: u32, d2: u32) -> (i64, i64) {
    let c = c.map(i64::from);
    let dt = i64::from(d2) - c[4] * 256;
    let temp = 2000 + dt * c[5] / 8388608;
    let mut off = c[1] * 65536 + c[3] * dt / 128;
    let mut sens = c[0] * 32768 + c[2] * dt / 256;
    let low = temp - 2000;
    let very_low = temp + 1500;
    let (ti, offi, sensi) = if ms5837 {
        if temp < 2000 {
            let (mut o, mut s) = (3 * low * low / 2, 5 * low * low / 8);
            if temp < -1500 { o += 7 * very_low * very_low; s += 4 * very_low * very_low; }
            (3 * dt * dt / 8589934592, o, s)
        } else {
            (2 * dt * dt / 137438953472, low * low / 16, 0)
        }
    } else if temp < 2000 {
        let (mut o, mut s) = (5 * low * low / 2, 5 * low * low / 4);
        if temp < -1500 { o += 7 * very_low * very_low; s += 11 * very_low * very_low / 2; }
        (dt * dt / 2147483648, o, s)
    } else { (0, 0, 0) };
    off -= offi;
    sens -= sensi;
    let raw = (i64::from(d1) * sens / 2097152 - off) / if ms5837 { 8192 } else { 32768 };
    (temp - ti, if ms5837 { raw * 10 } else { raw })
}

// Binary search the monotonic transfer function, selecting the nearest 24-bit code.
fn nearest(target: i64, f: impl Fn(u32) -> i64) -> u32 {
    let (mut lo, mut hi) = (0u32, 0xff_ffffu32);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if f(mid) < target { lo = mid + 1; } else { hi = mid; }
    }
    if lo > 0 && (f(lo - 1) - target).abs() <= (f(lo) - target).abs() { lo - 1 } else { lo }
}

/// One command-based MS5611 or MS5837-30BA sensor.
pub struct Ms56xx {
    ms5837: bool,
    coefficients: [u16; 6],
    prom: [u16; 8],
    reading: (f64, f64),
    result: Option<u32>,
    response: [u8; 3],
    response_len: usize,
    pos: usize,
}

impl Ms56xx {
    /// A sensor at ambient temperature and pressure; select MS5837 with `true`.
    pub fn new(ms5837: bool) -> Self {
        let coefficients = if ms5837 { MS5837_C } else { MS5611_C };
        let mut prom = [0; 8];
        prom[1..7].copy_from_slice(&coefficients);
        if ms5837 { prom[0] = 0x1a << 5; prom[0] |= crc4(&prom) << 12; }
        else { prom[7] = 0xd300; prom[7] |= crc4(&prom); }
        Self { ms5837, coefficients, prom, reading: (25.0, 101325.0), result: None, response: [0; 3], response_len: 0, pos: 0 }
    }

    /// Stage °C and Pa for subsequent conversions, clamped to the sensor operating range.
    pub fn set_reading(&mut self, deg_c: f64, pa: f64) {
        if !deg_c.is_finite() || !pa.is_finite() { return; }
        let (tmin, pmin, pmax) = if self.ms5837 { (-20.0, 0.0, 3_000_000.0) } else { (-40.0, 1000.0, 120_000.0) };
        self.reading = (deg_c.clamp(tmin, 85.0), pa.clamp(pmin, pmax));
    }

    /// Current staged physical values (°C, Pa).
    pub fn reading(&self) -> (f64, f64) { self.reading }

    fn d2(&self) -> u32 {
        nearest((self.reading.0 * 100.0).round() as i64, |d2| compensate(self.ms5837, &self.coefficients, 0, d2).0)
    }

    fn command(&mut self, cmd: u8) -> bool {
        self.pos = 0;
        self.response_len = 0;
        match cmd {
            0x1e => self.result = None,
            0x00 => {
                self.response = self.result.take().unwrap_or(0).to_be_bytes()[1..].try_into().unwrap();
                self.response_len = 3;
            }
            // The MS5837 PROM is 7 words (0xA0..0xAC); the MS5611's is 8.
            0xa0..=0xae if cmd & 1 == 0 && (cmd <= 0xac || !self.ms5837) => {
                let bytes = self.prom[((cmd - 0xa0) / 2) as usize].to_be_bytes();
                self.response[..2].copy_from_slice(&bytes);
                self.response_len = 2;
            }
            0x40..=0x5a if cmd & 1 == 0 && (cmd & 15) <= if self.ms5837 { 10 } else { 8 } => {
                let d2 = self.d2();
                self.result = Some(if cmd < 0x50 {
                    nearest(self.reading.1.round() as i64, |d1| compensate(self.ms5837, &self.coefficients, d1, d2).1)
                } else { d2 });
            }
            _ => return false,
        }
        true
    }
}

impl I2cDevice for Ms56xx {
    fn start(&mut self, _read: bool) -> bool { true }
    fn write(&mut self, byte: u8) -> bool { self.command(byte) }
    fn read(&mut self) -> u8 {
        let byte = if self.pos < self.response_len { self.response[self.pos] } else { 0xff };
        self.pos = self.pos.saturating_add(1);
        byte
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(d: &mut Ms56xx, cmd: u8) -> bool { d.start(false); d.write(cmd) }
    fn read(d: &mut Ms56xx, cmd: u8, n: usize) -> u32 {
        assert!(command(d, cmd));
        d.start(true);
        (0..n).fold(0, |v, _| (v << 8) | u32::from(d.read()))
    }

    #[test]
    fn ms56xx_second_order_reference_vectors() {
        // Independent vectors from the review, in hundredths of °C and Pa. MS5837
        // pressure in Figure 10 (rev C5) is in 10 Pa units.
        for (model, d1, d2, expected) in [
            (false, 9085466, 7700000, (-1274, 93606)),
            (false, 9085466, 7400000, (-2570, 90942)),
            (true, 4958179, 7200000, (3178, 406230)),
            (true, 4958179, 6300000, (281, 391810)),
            (true, 4958179, 5500000, (-2727, 378270)),
        ] {
            let c = if model { &MS5837_C } else { &MS5611_C };
            assert_eq!(compensate(model, c, d1, d2), expected);
        }
    }

    #[test]
    fn ms56xx_datasheet_examples_and_crc() {
        assert_eq!(compensate(false, &MS5611_C, 9085466, 8569150), (2007, 100009));
        // MS5837-30BA rev C5 Figure 9 floors TEMP to 1981; Rust and the Blue Robotics
        // driver truncate the negative division toward zero, giving 1982 instead.
        assert_eq!(compensate(true, &MS5837_C, 4958179, 6815414), (1982, 399980));
        assert_eq!(crc4(&[0x3132, 0x3334, 0x3536, 0x3738, 0x3940, 0x4142, 0x4344, 0x4500]), 0xb);
        for model in [false, true] {
            let mut d = Ms56xx::new(model);
            let mut prom = std::array::from_fn(|i| if model && i == 7 { 0 } else { read(&mut d, 0xa0 + i as u8 * 2, 2) as u16 });
            assert_eq!(&prom[1..7], &d.coefficients);
            if model { assert_eq!((prom[0] >> 5) & 0x7f, 0x1a); }
            let crc = if model { let c = prom[0] >> 12; prom[0] &= 0x0fff; c } else { let c = prom[7] & 15; prom[7] &= 0xff00; c };
            assert_eq!(crc4(&prom), crc);
        }
    }

    // Blue Robotics MS5837 and Arduino MS5611 drivers reset, read PROM, then convert D1/D2.
    #[test]
    fn ms56xx_driver_sequence_and_reset() {
        for model in [false, true] {
            let mut d = Ms56xx::new(model);
            assert!(command(&mut d, 0x1e));
            assert_eq!(read(&mut d, 0, 3), 0);
            for i in 0..7 { assert_eq!(read(&mut d, 0xa0 + 2 * i, 2), u32::from(d.prom[i as usize])); }
            for t in [-20.0, 4.5, 25.0, 85.0] {
                for p in [1000.0, 85000.0, 120000.0] {
                    d.set_reading(t, p);
                    for osr in (0..=if model { 10 } else { 8 }).step_by(2) {
                        assert!(command(&mut d, 0x40 + osr));
                        let d1 = read(&mut d, 0, 3);
                        assert_eq!(read(&mut d, 0, 3), 0);
                        assert!(command(&mut d, 0x50 + osr));
                        let d2 = read(&mut d, 0, 3);
                        let (got_t, got_p) = compensate(model, &d.coefficients, d1, d2);
                        assert_eq!(got_t, (t * 100.0_f64).round() as i64);
                        assert!((got_p - p as i64).abs() <= 10, "{model} {t} {p} {got_p}");
                    }
                }
            }
            assert!(command(&mut d, 0x40));
            assert!(command(&mut d, 0x1e));
            assert_eq!(read(&mut d, 0, 3), 0);
            assert!(!command(&mut d, 0x41));
            assert_eq!(command(&mut d, 0x4a), model);
            assert_eq!(command(&mut d, 0xae), !model, "the MS5837 PROM ends at 0xAC");
        }
    }

    #[test]
    fn ms56xx_clamping_and_extremes() {
        for model in [false, true] {
            let mut d = Ms56xx::new(model);
            let limits = if model { ((-20.0, 0.0), (85.0, 3_000_000.0)) } else { ((-40.0, 1000.0), (85.0, 120_000.0)) };
            d.set_reading(-1000.0, -1000.0); assert_eq!(d.reading(), limits.0);
            d.set_reading(1000.0, 10_000_000.0); assert_eq!(d.reading(), limits.1);
            d.set_reading(f64::NAN, 1.0); assert_eq!(d.reading(), limits.1);
            for t in [limits.0.0, limits.1.0] { for p in [limits.0.1, limits.1.1] {
                d.set_reading(t, p);
                command(&mut d, 0x48); let d1 = read(&mut d, 0, 3);
                command(&mut d, 0x58); let d2 = read(&mut d, 0, 3);
                let (gt, gp) = compensate(model, &d.coefficients, d1, d2);
                assert_eq!(gt, (t * 100.0_f64).round() as i64);
                assert!((gp - p as i64).abs() <= 10, "{model} {t} {p} {gp}");
            }}
        }
    }
}
