//! MAX6675 K-thermocouple-to-digital converter: the 16-bit word it shifts out on SO.
//!
//! Maxim 19-2235 Rev 1 (3/02), "Serial Interface" and Figure 2 (SO Output): D15 is a dummy sign
//! bit, always 0; D14..D3 the 12-bit reading, 0.25 °C per LSB, MSB first; D2 goes high when the
//! thermocouple input is open ("Open Thermocouple"); D1 is 0, the device ID; D0 is three-state
//! (modelled low; readers drop it with D2..D0). All zeros is 0 °C, all ones +1023.75 °C
//! ("Digitization"). CS low stops a conversion and CS high starts the next (0.17 to 0.22 s, Electrical
//! Characteristics); here it is done when CS falls, as docs/decisions.md asks of a device that
//! completes a command.
use super::shift_out::ShiftOutDevice;

/// A MAX6675 with a host-controlled thermocouple temperature, initially 25 °C.
pub struct Max6675 { temperature: f64, open: bool }

impl Default for Max6675 { fn default() -> Self { Max6675 { temperature: 25.0, open: false } } }

impl Max6675 {
    /// The thermocouple's hot-junction temperature in °C, clamped to the part's 0..1023.75 range.
    /// Non-finite values are ignored.
    pub fn set_temperature(&mut self, celsius: f64) { if celsius.is_finite() { self.temperature = celsius; } }
    /// Disconnect (or reconnect) the thermocouple: D2 reports it.
    pub fn set_open(&mut self, open: bool) { self.open = open; }
    /// The SO word, D15 first. With the input open the datasheet only defines D2; the reading
    /// bits keep the last temperature.
    pub fn word(&self) -> u16 {
        let counts = (self.temperature * 4.0).round().clamp(0.0, 4095.0) as u16;
        counts << 3 | u16::from(self.open) << 2
    }
}

impl ShiftOutDevice for Max6675 { fn select(&mut self) -> (u32, u8) { (self.word().into(), 16) } }

/// A MAX6675 the board wires and a host (or a test) sets the temperature of.
pub type Max6675Shared = std::sync::Arc<std::sync::Mutex<Max6675>>;

impl ShiftOutDevice for Max6675Shared {
    fn select(&mut self) -> (u32, u8) { self.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).select() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_carries_quarter_degrees_in_d14_to_d3() {
        let mut t = Max6675::default();
        assert_eq!(t.word(), 100 << 3, "25 °C is 100 counts");
        t.set_temperature(1023.75); assert_eq!(t.word(), 0x7ff8, "full scale; D15 stays 0");
        t.set_temperature(2000.0); assert_eq!(t.word(), 0x7ff8, "clamped to the range");
        t.set_temperature(-5.0); assert_eq!(t.word(), 0);
        t.set_temperature(f64::NAN); assert_eq!(t.word(), 0, "ignored");
        t.set_temperature(21.3); assert_eq!(t.word() >> 3, 85, "rounded to 0.25 °C");
        t.set_open(true); assert_eq!(t.word(), 85 << 3 | 4, "D2: open thermocouple");
        t.set_open(false); assert_eq!(t.word() & 7, 0, "D2..D0 low");
        assert_eq!(t.select(), (85 << 3, 16));
    }
}
