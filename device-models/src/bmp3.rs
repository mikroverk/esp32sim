//! Bosch BMP388 and BMP390 barometric pressure and temperature sensors on I2C (0x76 or 0x77),
//! modelled from datasheet BST-BMP388-DS001 revision 1.7. The BMP390 (BST-BMP390-DS002) has the
//! same trim layout and compensation; CHIP_ID and REV_ID differ. BMP390 EVENT bit 1
//! (`itf_act_pt`) is not modelled. Section and table
//! numbers below are the BMP388 revision:
//!
//! - 4.2 (Table 24) and 4.3.1: CHIP_ID 0x50 (BMP390: 0x60) at 0x00; DATA_2 and DATA_5 reset to 0x80, OSR to
//!   0x02.
//! - 4.3.3: STATUS `drdy_press` (bit 5) and `drdy_temp` (bit 6) set when a measurement lands and
//!   clear when one of that channel's DATA registers is read. `cmd_rdy` (bit 4) always reads
//!   set, because commands complete at once; Bosch's `bmp3_soft_reset` waits for it.
//! - 4.3.4 and 4.3.5: pressure at 0x04 and temperature at 0x07, 24 bits little-endian.
//! - 4.3.16: PWR_CTRL `press_en`, `temp_en` and `mode` (00 sleep, 01/10 forced, 11 normal). A
//!   forced measurement returns to sleep; here it completes in the write that starts it.
//!   Normal mode publishes every new host reading.
//! - 3.4.3: the IIR filter, `(old * c + adc) / (c + 1)` on the raw values, with c from CONFIG
//!   (4.3.20: 0, 1, 3 ... 127). A CONFIG write, disabling either sensor, and sleep to normal
//!   reset it; the next value passes through and seeds it.
//! - 3.11.1 and Table 23: the 21 trim bytes at 0x31..0x45; 4.3.22: 0xB6 to CMD at 0x7E is a
//!   soft reset.
//! - 5: a write transaction is pairs of register address and data; reads auto-increment.
//! - 9.1 to 9.3: the floating-point compensation, which Bosch's BMP3 API uses with
//!   `BMP3_DOUBLE_PRECISION_COMPENSATION` (Adafruit BMP3XX 2.1.6 defines it).
//!
//! Adafruit BMP3XX 2.1.6 also checks a CRC of the trim against 0x30 before `begin` succeeds
//! (`validate_trimming_param`, polynomial 0x1D, seed 0xFF, final XOR 0xFF), so 0x30 holds it.
use esp_periph::i2c::I2cDevice;

const REG_CHIP_ID: usize = 0x00;
const REG_STATUS: usize = 0x03;
const REG_PRESS: usize = 0x04;
const REG_TEMP: usize = 0x07;
const REG_EVENT: usize = 0x10;
const REG_INT_STATUS: usize = 0x11;
const INT_DRDY: u8 = 0x08;
const REG_PWR_CTRL: u8 = 0x1B;
const REG_OSR: u8 = 0x1C;
const REG_ODR: u8 = 0x1D;
const REG_CONFIG: u8 = 0x1F;
const REG_TRIM_CRC: usize = 0x30;
const REG_TRIM: usize = 0x31;
const REG_CMD: u8 = 0x7E;
const SOFT_RESET: u8 = 0xB6;

const CMD_RDY: u8 = 0x10;
const DRDY_PRESS: u8 = 0x20;
const DRDY_TEMP: u8 = 0x40;
const PRESS_EN: u8 = 0x01;
const TEMP_EN: u8 = 0x02;
const MODE: u8 = 0x30;
const MODE_NORMAL: u8 = 0x30;

/// Trim T1..P11 from a real BMP388, the sample calibration in Betaflight's
/// `baro_bmp388_unittest.cc`: T1 27772, T2 18638, T3 -10, P1 878, P2 -2023, P3 35, P4 0,
/// P5 24476, P6 30501, P7 -13, P8 -10, P9 16545, P10 21, P11 -60.
const TRIM: [u8; 21] = [
    0x7c, 0x6c, 0xce, 0x48, 0xf6, 0x6e, 0x03, 0x19, 0xf8, 0x23, 0x00, 0x9c, 0x5f, 0x25, 0x77, 0xf3,
    0xf6, 0xa1, 0x40, 0x15, 0xc4,
];
/// Adafruit BMP3XX's CRC over `TRIM`.
const TRIM_CRC: u8 = 0x7E;

/// The physical range the setter clamps to (datasheet 1: -40..85 °C, 300..1250 hPa).
const TEMPERATURE_RANGE: (f64, f64) = (-40.0, 85.0);
const PRESSURE_RANGE: (f64, f64) = (30_000.0, 125_000.0);

/// BMP388 or BMP390, with variant-specific chip and revision IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bmp3Variant {
    Bmp388,
    Bmp390,
}

impl Bmp3Variant {
    fn chip_id(self) -> u8 {
        match self {
            Bmp3Variant::Bmp388 => 0x50,
            Bmp3Variant::Bmp390 => 0x60,
        }
    }
}

/// Datasheet 9.1 to 9.3: (°C, Pa) from raw temperature and pressure.
fn compensate(uncomp_temp: f64, uncomp_press: f64) -> (f64, f64) {
    let u16_at = |i: usize| u16::from_le_bytes([TRIM[i], TRIM[i + 1]]) as f64;
    let i16_at = |i: usize| i16::from_le_bytes([TRIM[i], TRIM[i + 1]]) as f64;
    let i8_at = |i: usize| TRIM[i] as i8 as f64;
    let par_t1 = u16_at(0) * 256.0;
    let par_t2 = u16_at(2) / 1_073_741_824.0;
    let par_t3 = i8_at(4) / 281_474_976_710_656.0;
    let par_p1 = (i16_at(5) - 16384.0) / 1_048_576.0;
    let par_p2 = (i16_at(7) - 16384.0) / 536_870_912.0;
    let par_p3 = i8_at(9) / 4_294_967_296.0;
    let par_p4 = i8_at(10) / 137_438_953_472.0;
    let par_p5 = u16_at(11) * 8.0;
    let par_p6 = u16_at(13) / 64.0;
    let par_p7 = i8_at(15) / 256.0;
    let par_p8 = i8_at(16) / 32768.0;
    let par_p9 = i16_at(17) / 281_474_976_710_656.0;
    let par_p10 = i8_at(19) / 281_474_976_710_656.0;
    let par_p11 = i8_at(20) / 36_893_488_147_419_103_232.0;

    let partial1 = uncomp_temp - par_t1;
    let partial2 = partial1 * par_t2;
    let t = partial2 + partial1 * partial1 * par_t3;

    let out1 = par_p5 + par_p6 * t + par_p7 * t * t + par_p8 * t * t * t;
    let out2 = uncomp_press * (par_p1 + par_p2 * t + par_p3 * t * t + par_p4 * t * t * t);
    let square = uncomp_press * uncomp_press;
    let out3 = square * (par_p9 + par_p10 * t) + square * uncomp_press * par_p11;
    (t, out1 + out2 + out3)
}

/// The 24-bit raw code whose compensated value first reaches `target`; `f` must be monotonic,
/// rising unless `falling`.
fn raw_code(target: f64, falling: bool, f: impl Fn(f64) -> f64) -> u32 {
    let (mut lo, mut hi) = (0u32, 0xFF_FFFF);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if (f(mid as f64) < target) != falling {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Register file, staged reading, IIR state and I2C state of one BMP388/BMP390.
pub struct Bmp3 {
    variant: Bmp3Variant,
    regs: [u8; 256],
    ptr: u8,
    /// The next written byte is a register address (writes are address/data pairs).
    address_next: bool,
    /// Staged physical reading (°C, Pa).
    reading: (f64, f64),
    /// IIR memory for pressure and temperature, `None` until a value seeds it.
    filter: [Option<u32>; 2],
}

impl Bmp3 {
    /// A BMP388 or BMP390 after power-on, reading 25 °C and 101325 Pa.
    pub fn new(variant: Bmp3Variant) -> Self {
        let mut device = Self {
            variant,
            regs: [0; 256],
            ptr: 0,
            address_next: true,
            reading: (25.0, 101_325.0),
            filter: [None; 2],
        };
        device.reset();
        device
    }

    /// Power-on register values (4.2). The staged reading is the host's, so a reset keeps it.
    fn reset(&mut self) {
        self.regs = [0; 256];
        self.filter = [None; 2];
        self.regs[REG_CHIP_ID] = self.variant.chip_id();
        self.regs[0x01] = u8::from(self.variant == Bmp3Variant::Bmp390);
        self.regs[REG_EVENT] = 1;
        self.regs[0x15] = 1;
        self.regs[0x17] = 2;
        self.regs[0x18] = 2;
        self.regs[0x19] = 2;
        self.regs[REG_STATUS] = CMD_RDY;
        self.regs[REG_PRESS + 2] = 0x80;
        self.regs[REG_TEMP + 2] = 0x80;
        self.regs[REG_OSR as usize] = 0x02;
        self.regs[REG_TRIM_CRC] = TRIM_CRC;
        self.regs[REG_TRIM..REG_TRIM + TRIM.len()].copy_from_slice(&TRIM);
    }

    /// Stage a reading. Values are clamped to the operating range; a non-finite value leaves
    /// that channel unchanged. In normal mode it is measured at once.
    pub fn set_reading(&mut self, deg_c: f64, pa: f64) {
        if deg_c.is_finite() {
            self.reading.0 = deg_c.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1);
        }
        if pa.is_finite() {
            self.reading.1 = pa.clamp(PRESSURE_RANGE.0, PRESSURE_RANGE.1);
        }
        if self.regs[REG_PWR_CTRL as usize] & MODE == MODE_NORMAL {
            self.measure();
        }
    }

    /// The staged reading (°C, Pa).
    pub fn reading(&self) -> (f64, f64) {
        self.reading
    }

    /// One measurement of the enabled channels, through the IIR filter, into DATA.
    fn measure(&mut self) {
        let control = self.regs[REG_PWR_CTRL as usize];
        let temp = raw_code(self.reading.0, false, |code| compensate(code, 0.0).0);
        let press = raw_code(self.reading.1, true, |code| compensate(temp as f64, code).1);
        let coefficient = (1u64 << ((self.regs[REG_CONFIG as usize] >> 1) & 7)) - 1;
        let channels = [
            (REG_PRESS, press, PRESS_EN, DRDY_PRESS),
            (REG_TEMP, temp, TEMP_EN, DRDY_TEMP),
        ];
        for (i, (reg, raw, enable, ready)) in channels.into_iter().enumerate() {
            if control & enable == 0 {
                continue;
            }
            let value = match self.filter[i] {
                Some(old) => ((coefficient * old as u64 + raw as u64) / (coefficient + 1)) as u32,
                None => raw,
            };
            self.filter[i] = Some(value);
            self.regs[reg..reg + 3].copy_from_slice(&value.to_le_bytes()[..3]);
            self.regs[REG_STATUS] |= ready;
            self.regs[REG_INT_STATUS] |= INT_DRDY;
        }
    }

    fn write_pwr_ctrl(&mut self, value: u8) {
        let old = self.regs[REG_PWR_CTRL as usize];
        let disabled = old & !value & (PRESS_EN | TEMP_EN) != 0;
        let to_normal = old & MODE == 0 && value & MODE == MODE_NORMAL;
        if disabled || to_normal {
            self.filter = [None; 2];
        }
        self.regs[REG_PWR_CTRL as usize] = value & (MODE | TEMP_EN | PRESS_EN);
        if value & MODE != 0 {
            self.measure();
        }
        if value & MODE != MODE_NORMAL {
            // Forced mode is back in sleep by the time the guest can look.
            self.regs[REG_PWR_CTRL as usize] &= !MODE;
        }
    }
}

impl I2cDevice for Bmp3 {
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
        match self.ptr {
            0x15..=0x1A => self.regs[self.ptr as usize] = byte,
            REG_PWR_CTRL => self.write_pwr_ctrl(byte),
            REG_OSR => self.regs[REG_OSR as usize] = byte & 0x3F,
            REG_ODR => self.regs[REG_ODR as usize] = byte & 0x1F,
            REG_CONFIG => {
                self.regs[REG_CONFIG as usize] = byte & 0x0E;
                self.filter = [None; 2];
            }
            REG_CMD if byte == SOFT_RESET => self.reset(),
            _ => {}
        }
        self.address_next = true;
        true
    }

    fn read(&mut self) -> u8 {
        let reg = self.ptr as usize;
        let ctrl = self.regs[REG_PWR_CTRL as usize];
        let enabled_ready = ((ctrl & (PRESS_EN | TEMP_EN)) << 5) & (DRDY_PRESS | DRDY_TEMP);
        if ctrl & MODE == MODE_NORMAL && enabled_ready != 0 &&
            ((reg == REG_STATUS && self.regs[REG_STATUS] & enabled_ready != enabled_ready) ||
             (reg == REG_INT_STATUS && self.regs[REG_INT_STATUS] & INT_DRDY == 0)) {
            self.measure();
        }
        let value = self.regs[reg];
        if reg == REG_EVENT || reg == REG_INT_STATUS { self.regs[reg] = 0; }
        if (REG_PRESS..REG_PRESS + 3).contains(&reg) {
            self.regs[REG_STATUS] &= !DRDY_PRESS;
        }
        if (REG_TEMP..REG_TEMP + 3).contains(&reg) {
            self.regs[REG_STATUS] &= !DRDY_TEMP;
        }
        self.ptr = self.ptr.wrapping_add(1);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(d: &mut Bmp3, reg: u8, n: usize) -> Vec<u8> {
        d.start(false);
        d.write(reg);
        d.start(true);
        (0..n).map(|_| d.read()).collect()
    }

    fn write(d: &mut Bmp3, bytes: &[u8]) {
        d.start(false);
        for &byte in bytes {
            d.write(byte);
        }
    }

    fn word(bytes: &[u8]) -> u32 {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
    }

    /// Betaflight's `TestBmp388CalculateWithSampleCalibration`: this trim with raw temperature
    /// 9937920 and raw pressure 7323488 gives 48.80 °C and 101211.28 Pa.
    #[test]
    fn event_power_on_and_soft_reset_clear_on_read() {
        for variant in [Bmp3Variant::Bmp388, Bmp3Variant::Bmp390] {
            let mut d = Bmp3::new(variant);
            assert_eq!(read(&mut d, 0x10, 1), [1]);
            assert_eq!(read(&mut d, 0x10, 1), [0]);
            write(&mut d, &[0x7e, 0xb6]);
            assert_eq!(read(&mut d, 0x10, 1), [1]);
            assert_eq!(read(&mut d, 0x10, 1), [0]);
        }
    }

    #[test]
    fn interrupt_ready_and_normal_poll_remeasures() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        write(&mut d, &[0x1b, 0x13]);
        assert_eq!(read(&mut d, 0x11, 1), [8]);
        assert_eq!(read(&mut d, 0x11, 1), [0]);
        write(&mut d, &[0x1b, 0x33]);
        read(&mut d, 0x04, 6);
        assert_eq!(read(&mut d, 0x03, 1), [0x70]);
        assert_eq!(read(&mut d, 0x11, 1), [8]);
        assert_eq!(read(&mut d, 0x11, 1), [8]);
    }

    #[test]
    fn betaflight_sample_calibration() {
        let (t, p) = compensate(9_937_920.0, 7_323_488.0);
        assert_eq!((t * 100.0) as i64, 4880);
        assert_eq!((p * 100.0) as i64, 10_121_128);
    }

    /// Adafruit BMP3XX 2.1.6 `cal_crc` and `validate_trimming_param`, reimplemented.
    #[test]
    fn trim_crc_matches_adafruit() {
        let mut crc = 0xFFu8;
        for &byte in &TRIM {
            let mut data = byte;
            for _ in 0..8 {
                let feedback = (crc ^ data) & 0x80 != 0;
                crc <<= 1;
                if feedback {
                    crc ^= 0x1D;
                }
                data <<= 1;
            }
        }
        assert_eq!(crc ^ 0xFF, TRIM_CRC);
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        assert_eq!(
            read(&mut d, 0x30, 22),
            [&[TRIM_CRC][..], &TRIM[..]].concat()
        );
    }

    #[test]
    fn ids_reset_values_pairs_and_soft_reset() {
        for (variant, id) in [(Bmp3Variant::Bmp388, 0x50), (Bmp3Variant::Bmp390, 0x60)] {
            let mut d = Bmp3::new(variant);
            assert_eq!(read(&mut d, 0x00, 1), [id]);
            assert_eq!(read(&mut d, 0x03, 7), [0x10, 0, 0, 0x80, 0, 0, 0x80]);
            assert_eq!(read(&mut d, 0x1C, 1), [0x02]);
            // Address/data pairs, as Bosch's interleave_reg_addr sends them.
            write(&mut d, &[0x1C, 0xD2, 0x1D, 0xE3, 0x1F, 0xFF]);
            assert_eq!(read(&mut d, 0x1C, 4), [0x12, 0x03, 0, 0x0E]);
            write(&mut d, &[0x7E, 0xB0]);
            assert_eq!(read(&mut d, 0x1C, 1), [0x12]);
            write(&mut d, &[0x7E, 0xB6]);
            assert_eq!(read(&mut d, 0x1C, 4), [0x02, 0, 0, 0]);
        }
    }

    #[test]
    fn forced_measurement_data_ready_and_return_to_sleep() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        write(&mut d, &[0x1B, 0x13]);
        assert_eq!(read(&mut d, 0x1B, 1), [0x03]);
        assert_eq!(read(&mut d, 0x03, 1), [0x70]);
        let raw = read(&mut d, 0x04, 6);
        let (t, p) = compensate(word(&raw[3..]) as f64, word(&raw) as f64);
        assert!(
            (t - 25.0).abs() < 0.001 && (p - 101_325.0).abs() < 0.1,
            "{t} {p}"
        );
        assert_eq!(read(&mut d, 0x03, 1), [0x10]);
        // Reading one channel clears only its own flag.
        write(&mut d, &[0x1B, 0x23]);
        read(&mut d, 0x07, 1);
        assert_eq!(read(&mut d, 0x03, 1), [0x30]);
        // Sleep keeps the last result; only temperature enabled measures only temperature.
        d.set_reading(-10.0, 90_000.0);
        assert_eq!(read(&mut d, 0x04, 6), raw);
        write(&mut d, &[0x1B, 0x12]);
        let only_temp = read(&mut d, 0x04, 6);
        assert_eq!(only_temp[..3], raw[..3]);
        assert_ne!(only_temp[3..], raw[3..]);
        // A sleep write measures nothing and keeps only the defined bits.
        d.set_reading(30.0, 80_000.0);
        write(&mut d, &[0x1B, 0xC3]);
        assert_eq!(read(&mut d, 0x1B, 1), [0x03]);
        assert_eq!(read(&mut d, 0x04, 6), only_temp);
        // Reading a pressure byte leaves the temperature flag set.
        write(&mut d, &[0x1B, 0x13]);
        read(&mut d, 0x05, 1);
        assert_eq!(read(&mut d, 0x03, 1), [0x50]);
    }

    #[test]
    fn normal_mode_publishes_every_reading() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp390);
        write(&mut d, &[0x1B, 0x33]);
        assert_eq!(read(&mut d, 0x1B, 1), [0x33]);
        let first = read(&mut d, 0x04, 6);
        d.set_reading(10.0, 95_000.0);
        let second = read(&mut d, 0x04, 6);
        assert_ne!(second, first);
        let (t, p) = compensate(word(&second[3..]) as f64, word(&second) as f64);
        assert!(
            (t - 10.0).abs() < 0.001 && (p - 95_000.0).abs() < 0.1,
            "{t} {p}"
        );
    }

    #[test]
    fn iir_filter_and_its_resets() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        // coef_3, normal mode: the first value seeds the filter.
        write(&mut d, &[0x1F, 0x04, 0x1B, 0x33]);
        let seed = word(&read(&mut d, 0x04, 3));
        d.set_reading(25.0, 90_000.0);
        let filtered = word(&read(&mut d, 0x04, 3));
        // A CONFIG write resets it: the same input now passes through.
        write(&mut d, &[0x1F, 0x04]);
        d.set_reading(25.0, 90_000.0);
        let adc = word(&read(&mut d, 0x04, 3));
        assert_ne!(adc, seed);
        assert_eq!(filtered, ((3 * seed as u64 + adc as u64) / 4) as u32);
        // Disabling a sensor resets it.
        d.set_reading(25.0, 101_325.0);
        write(&mut d, &[0x1B, 0x32, 0x1B, 0x33]);
        assert_eq!(word(&read(&mut d, 0x04, 3)), seed);
        // So does sleep to normal.
        d.set_reading(25.0, 90_000.0);
        write(&mut d, &[0x1B, 0x03, 0x1B, 0x33]);
        assert_eq!(word(&read(&mut d, 0x04, 3)), adc);
    }

    #[test]
    fn register_defaults_round_trip_and_revision() {
        for (variant, rev) in [(Bmp3Variant::Bmp388, 0), (Bmp3Variant::Bmp390, 1)] {
            let mut d = Bmp3::new(variant);
            assert_eq!(read(&mut d, 1, 1), [rev]);
            assert_eq!(read(&mut d, 0x15, 6), [1, 0, 2, 2, 2, 0]);
            write(&mut d, &[0x15, 0xa1, 0x16, 0xa2, 0x17, 0xa3, 0x18, 0xa4, 0x19, 0xa5, 0x1a, 0xa6]);
            assert_eq!(read(&mut d, 0x15, 6), [0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6]);
            write(&mut d, &[0x7e, 0xb6]);
            assert_eq!(read(&mut d, 0x15, 6), [1, 0, 2, 2, 2, 0]);
        }
    }

    #[test]
    fn temperature_iir_and_soft_reset() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        write(&mut d, &[0x1f, 4, 0x1b, 0x33]);
        let seed = word(&read(&mut d, 7, 3));
        d.set_reading(10.0, 101_325.0);
        let filtered = word(&read(&mut d, 7, 3));
        write(&mut d, &[0x7e, 0xb6]);
        assert_eq!(d.filter, [None; 2]);
        write(&mut d, &[0x1f, 4, 0x1b, 0x33]);
        let adc = word(&read(&mut d, 7, 3));
        assert_ne!(seed, adc);
        assert_eq!(filtered, ((3 * seed as u64 + adc as u64) / 4) as u32);
        assert_ne!(filtered, adc);
    }

    #[test]
    fn enabling_channel_does_not_reset_filter() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        write(&mut d, &[0x1f, 4, 0x1b, 0x31]);
        let seed = word(&read(&mut d, 4, 3));
        d.set_reading(25.0, 90_000.0);
        let filtered = word(&read(&mut d, 4, 3));
        write(&mut d, &[0x1b, 0x33]);
        let after_enable = word(&read(&mut d, 4, 3));
        write(&mut d, &[0x1f, 4]);
        d.set_reading(25.0, 90_000.0);
        let adc = word(&read(&mut d, 4, 3));
        assert_ne!(seed, adc);
        assert_eq!(after_enable, ((3 * filtered as u64 + adc as u64) / 4) as u32);
    }

    #[test]
    fn setter_clamps_and_ignores_non_finite() {
        let mut d = Bmp3::new(Bmp3Variant::Bmp388);
        d.set_reading(200.0, 1e6);
        assert_eq!(d.reading(), (85.0, 125_000.0));
        d.set_reading(f64::NAN, -1.0);
        assert_eq!(d.reading(), (85.0, 30_000.0));
    }
}
