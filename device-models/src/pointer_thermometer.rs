//! Pointer-register thermometers TMP102 and MAX30205.
//!
//! TI TMP102 SBOS397I, sections 6.4–6.5: two-byte temperature, configuration and
//! threshold registers; normal and extended temperature formats. Analog Devices
//! MAX30205 19-8505 Rev 0, register tables 2–5: temperature, configuration and
//! thresholds; DATA FORMAT offsets all three temperature values by 64 °C.
//! Each read starts at the selected register's MSB; the pointer persists across
//! transactions. Conversions complete immediately, as required by docs/decisions.md.
//! SparkFun TMP102 1.1.2 and ProtoCentral MAX30205 3.0.0 use partial writes.
use esp_periph::i2c::I2cDevice;

const REG_TEMP: u8 = 0;
const REG_CONFIG: u8 = 1;
const REG_LOW: u8 = 2;
const REG_HIGH: u8 = 3;

/// The two related devices have different temperature and configuration formats.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThermometerKind {
    Tmp102,
    Max30205,
}

/// A TMP102 or MAX30205 on an I2C bus, with a host-controlled temperature.
pub struct PointerThermometer {
    kind: ThermometerKind,
    pointer: u8,
    first: bool,
    index: usize,
    config: u16,
    thresholds: [u16; 2],
    temperature: f64,
    sample: f64,
    alert_active: bool,
    faults: u8,
    settle: bool,
}

impl PointerThermometer {
    /// Construct a TMP102, initially measuring 25 °C.
    pub fn tmp102() -> Self {
        Self::new(ThermometerKind::Tmp102)
    }

    /// Construct a MAX30205, initially measuring 37 °C.
    pub fn max30205() -> Self {
        Self::new(ThermometerKind::Max30205)
    }

    fn new(kind: ThermometerKind) -> Self {
        let temperature = if kind == ThermometerKind::Tmp102 {
            25.0
        } else {
            37.0
        };
        Self {
            kind,
            pointer: REG_TEMP,
            first: true,
            index: 0,
            config: if kind == ThermometerKind::Tmp102 {
                0x0080
            } else {
                0
            },
            thresholds: [0x4b00, 0x5000],
            temperature,
            sample: temperature,
            alert_active: false,
            faults: 0,
            settle: false,
        }
    }

    /// Stage a physical temperature in degrees Celsius; continuous mode publishes it immediately.
    /// Non-finite values are ignored.
    pub fn set_temperature(&mut self, temperature: f64) {
        if temperature.is_finite() {
            self.temperature = temperature;
            if !self.shutdown() {
                self.convert();
                self.settle_alert();
            }
        }
    }

    /// Return the last host-supplied temperature in degrees Celsius.
    pub fn temperature(&self) -> f64 {
        self.temperature
    }

    fn shutdown(&self) -> bool {
        match self.kind {
            ThermometerKind::Tmp102 => self.config & 0x0100 != 0,
            ThermometerKind::Max30205 => self.config & 0x01 != 0,
        }
    }

    fn temperature_word(&self) -> u16 {
        match self.kind {
            ThermometerKind::Tmp102 => {
                let extended = self.config & 0x10 != 0;
                let (low, high, shift) = if extended {
                    (-4096.0, 4095.0, 3)
                } else {
                    (-2048.0, 2047.0, 4)
                };
                let raw = (self.sample * 16.0).round().clamp(low, high) as i16;
                ((raw as u16) << shift) | u16::from(extended)
            }
            ThermometerKind::Max30205 => {
                let offset = if self.config & 0x20 != 0 { 64.0 } else { 0.0 };
                ((self.sample - offset) * 256.0)
                    .round()
                    .clamp(-32768.0, 32767.0) as i16 as u16
            }
        }
    }

    fn convert(&mut self) {
        self.sample = self.temperature;
        if self.kind != ThermometerKind::Tmp102 {
            return;
        }
        let mask = if self.config & 0x10 != 0 {
            0xfff8
        } else {
            0xfff0
        };
        let sample = (self.temperature_word() & mask) as i16;
        let limit = (self.thresholds[usize::from(!self.alert_active)] & mask) as i16;
        let fault = if self.alert_active {
            sample < limit
        } else {
            sample >= limit
        };
        if fault {
            self.faults += 1;
            let required = [1, 2, 4, 6][((self.config >> 11) & 3) as usize];
            if self.faults >= required {
                self.alert_active = !self.alert_active;
                self.faults = 0;
            }
        } else {
            self.faults = 0;
        }
    }

    // SBOS397I §§6.4.1, 6.5.4: continuous conversions settle the fault queue.
    fn settle_alert(&mut self) {
        if self.kind != ThermometerKind::Tmp102 || self.shutdown() { return; }
        let mask = if self.config & 0x10 != 0 { 0xfff8 } else { 0xfff0 };
        let sample = (self.temperature_word() & mask) as i16;
        if sample >= (self.thresholds[1] & mask) as i16 { self.alert_active = true; }
        else if sample < (self.thresholds[0] & mask) as i16 { self.alert_active = false; }
        self.faults = 0;
    }

    fn register(&self) -> u16 {
        match self.pointer {
            REG_TEMP => self.temperature_word(),
            REG_CONFIG if self.kind == ThermometerKind::Tmp102 => {
                self.config
                    | 0x6000
                    | if self.alert_active == (self.config & 0x0400 != 0) {
                        0x20
                    } else {
                        0
                    }
            }
            REG_CONFIG => self.config << 8,
            REG_LOW | REG_HIGH if self.kind == ThermometerKind::Tmp102 => {
                self.thresholds[(self.pointer - REG_LOW) as usize]
                    & if self.config & 0x10 != 0 {
                        0xfff8
                    } else {
                        0xfff0
                    }
            }
            REG_LOW | REG_HIGH => self.thresholds[(self.pointer - REG_LOW) as usize],
            _ => 0xffff,
        }
    }

    fn write_data(&mut self, byte: u8) {
        match self.pointer {
            REG_CONFIG if self.kind == ThermometerKind::Tmp102 => {
                let was_shutdown = self.shutdown();
                let mut bytes = self.config.to_be_bytes();
                bytes[self.index & 1] = byte;
                let value = u16::from_be_bytes(bytes);
                // R1/R0 and AL are read-only; OS reports a completed one-shot.
                let one_shot = self.index & 1 == 0 && value & 0x8000 != 0 && value & 0x0100 != 0;
                // The second byte (CR, EM) leaves a finished one-shot's OS reading set.
                let finished = if self.index & 1 == 1 {
                    self.config & 0x8000
                } else {
                    0
                };
                self.config = (value & 0x1fd0) | finished;
                if one_shot {
                    self.convert();
                    self.config |= 0x8000;
                } else if was_shutdown && !self.shutdown() {
                    self.convert();
                }
            }
            REG_CONFIG if self.index == 0 => {
                // ONE-SHOT clears when the immediate conversion completes (register table 3).
                self.config = (byte & 0x7f) as u16;
                if !self.shutdown() || byte & 0x80 != 0 {
                    self.sample = self.temperature;
                }
            }
            REG_LOW | REG_HIGH => {
                let slot = (self.pointer - REG_LOW) as usize;
                let mut bytes = self.thresholds[slot].to_be_bytes();
                bytes[self.index & 1] = byte;
                self.thresholds[slot] = u16::from_be_bytes(bytes);
            }
            _ => {}
        }
        // Compare complete writes at STOP or repeated START (SBOS397I §6.5.4).
        if matches!(self.pointer, REG_CONFIG | REG_LOW | REG_HIGH) { self.settle = true; }
        self.index = self.index.wrapping_add(1);
    }
}

impl I2cDevice for PointerThermometer {
    fn start(&mut self, read: bool) -> bool {
        if std::mem::take(&mut self.settle) { self.settle_alert(); }
        self.index = 0;
        if !read {
            self.first = true;
        }
        true
    }

    fn stop(&mut self) {
        if std::mem::take(&mut self.settle) { self.settle_alert(); }
    }

    fn write(&mut self, byte: u8) -> bool {
        if self.first {
            // Both parts define pointers 0 to 3 only; anything else reads as 0xFF.
            self.pointer = byte;
            self.first = false;
        } else {
            self.write_data(byte);
        }
        true
    }

    fn read(&mut self) -> u8 {
        let bytes = self.register().to_be_bytes();
        let index = self.index & 1;
        self.index = self.index.wrapping_add(1);
        bytes[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(d: &mut PointerThermometer, bytes: &[u8]) {
        assert!(d.start(false));
        for &byte in bytes {
            assert!(d.write(byte));
        }
    }

    fn read(d: &mut PointerThermometer, reg: u8, count: usize) -> Vec<u8> {
        write(d, &[reg]);
        assert!(d.start(true));
        (0..count).map(|_| d.read()).collect()
    }

    #[test]
    fn tmp102_limit_write_settles_at_transaction_boundary() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[2, 15, 0]);
        write(&mut d, &[3, 0x19, 0x80]); // 25.5 °C at a 25 °C sample
        d.stop();
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[3, 25, 0]); // exact equality, using repeated start
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn tmp102_settle_boundaries_and_oneshot_equality() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[2, 15, 0]);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x78]); // continuous, six faults
        d.set_temperature(85.0);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x79]); // shutdown
        d.set_temperature(10.0);
        write(&mut d, &[1, 0x78]); // resume continuous
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x61]); // shutdown, one fault
        d.set_temperature(80.0);
        write(&mut d, &[1, 0xe1]); // one-shot at THIGH
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn tmp102_continuous_alert_settles_and_hysteresis() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[2, 15, 0]);
        write(&mut d, &[3, 20, 0]);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x64]);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x60]);
        d.set_temperature(17.0);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        d.set_temperature(15.0);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        d.set_temperature(14.9375);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        d.set_temperature(20.0);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn tmp102_alert_hysteresis_fault_queue_polarity_and_tm() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[1, 0x69]); // shutdown; two faults per transition
        write(&mut d, &[2, 15, 0]);
        write(&mut d, &[3, 20, 0]);
        d.set_temperature(25.0);
        write(&mut d, &[1, 0xe9]);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        d.set_temperature(17.0);
        write(&mut d, &[1, 0xe9]); // non-fault resets the queue
        d.set_temperature(25.0);
        write(&mut d, &[1, 0xe9]);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0xe9]);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0x75]); // invert polarity
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn tmp102_six_oneshots_required() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[1, 0x79]);
        write(&mut d, &[3, 20, 0]);
        for _ in 0..5 {
            write(&mut d, &[1, 0xf9]);
            assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        }
        write(&mut d, &[1, 0xf9]);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn alert_updates_on_one_shot_and_leaving_shutdown() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[1, 0x61]);
        write(&mut d, &[2, 15, 0]);
        write(&mut d, &[3, 20, 0]);
        d.set_temperature(25.0);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
        write(&mut d, &[1, 0xe1]);
        assert_eq!(read(&mut d, 1, 2)[1] & 0x20, 0);
        d.set_temperature(10.0);
        write(&mut d, &[1, 0x60]);
        assert_ne!(read(&mut d, 1, 2)[1] & 0x20, 0);
    }

    #[test]
    fn tmp102_threshold_reserved_bits() {
        let mut d = PointerThermometer::tmp102();
        write(&mut d, &[2, 0x22, 0x3f]);
        assert_eq!(read(&mut d, 2, 2), [0x22, 0x30]);
        write(&mut d, &[1, 0x60, 0xb0]);
        assert_eq!(read(&mut d, 2, 2), [0x22, 0x38]);
    }

    #[test]
    fn invalid_pointer_and_oneshot_outside_shutdown() {
        let mut d = PointerThermometer::tmp102();
        assert_eq!(read(&mut d, 4, 2), [0xff, 0xff]);
        write(&mut d, &[1, 0xe0]);
        assert_eq!(read(&mut d, 1, 2)[0] & 0x80, 0);
    }

    #[test]
    fn tmp102_sparkfun_registers_and_modes() {
        let mut d = PointerThermometer::tmp102();
        assert_eq!(read(&mut d, 0, 2), [0x19, 0]);
        assert_eq!(read(&mut d, 1, 2), [0x60, 0xa0]);
        assert_eq!(read(&mut d, 2, 2), [0x4b, 0]);
        assert_eq!(read(&mut d, 3, 2), [0x50, 0]);
        d.set_temperature(-10.25);
        assert_eq!(d.temperature(), -10.25);
        assert_eq!(read(&mut d, 0, 2), [0xf5, 0xc0]);
        write(&mut d, &[1, 0x60, 0xb0]);
        d.set_temperature(130.0);
        assert_eq!(read(&mut d, 0, 2), [0x41, 0x01]);
        write(&mut d, &[1, 0x61]);
        d.set_temperature(20.5);
        assert_eq!(read(&mut d, 0, 2), [0x41, 0x01]);
        write(&mut d, &[1, 0xe1]);
        assert_eq!(read(&mut d, 1, 2), [0xe1, 0xb0]);
        assert_eq!(read(&mut d, 0, 2), [0x0a, 0x41]);
        // A full two-byte config write with OS set: OS still reads 1 afterwards.
        d.set_temperature(-1.0);
        write(&mut d, &[1, 0xe1, 0xb0]);
        assert_eq!(read(&mut d, 1, 2), [0xe1, 0xb0]);
        assert_eq!(read(&mut d, 0, 2), [0xff, 0x81]);
        // POL set: AL reads 0 while the alert is inactive.
        write(&mut d, &[1, 0x64, 0xa0]);
        assert_eq!(read(&mut d, 1, 2), [0x64, 0x80]);
    }

    #[test]
    fn max30205_protocentral_formats_and_oneshot() {
        let mut d = PointerThermometer::max30205();
        d.set_temperature(25.0);
        assert_eq!(read(&mut d, 0, 2), [0x19, 0]);
        assert_eq!(read(&mut d, 2, 2), [0x4b, 0]);
        assert_eq!(read(&mut d, 3, 2), [0x50, 0]);
        write(&mut d, &[3, 0x26]);
        assert_eq!(read(&mut d, 3, 2), [0x26, 0]);
        write(&mut d, &[1, 0x20]);
        assert_eq!(read(&mut d, 0, 2), [0xd9, 0]);
        write(&mut d, &[2, 0xe1, 0x80]);
        assert_eq!(read(&mut d, 2, 2), [0xe1, 0x80]);
        write(&mut d, &[1, 1]);
        d.set_temperature(36.125);
        assert_eq!(read(&mut d, 0, 2), [0x19, 0]);
        write(&mut d, &[1, 0x81]);
        assert_eq!(read(&mut d, 1, 1), [1]);
        assert_eq!(read(&mut d, 0, 2), [0x24, 0x20]);
    }

    #[test]
    fn pointer_persists_partial_writes_and_invalid_inputs_are_safe() {
        for mut d in [PointerThermometer::tmp102(), PointerThermometer::max30205()] {
            write(&mut d, &[2, 0x22, 0x33]);
            let low = if d.kind == ThermometerKind::Tmp102 {
                0x30
            } else {
                0x33
            };
            assert_eq!(read(&mut d, 2, 3), [0x22, low, 0x22]);
            d.start(true);
            assert_eq!([d.read(), d.read()], [0x22, low]);
            write(&mut d, &[2, 0x44]);
            assert_eq!(read(&mut d, 2, 2), [0x44, low]);
            let t = d.temperature();
            d.set_temperature(f64::NAN);
            assert_eq!(d.temperature(), t);
            write(&mut d, &[0, 0xff, 0xff]);
            assert_ne!(read(&mut d, 0, 2), [0xff, 0xff]);
            write(&mut d, &[255, 0xaa]);
            d.start(true);
            for _ in 0..1024 {
                d.read();
            }
        }
    }
}
