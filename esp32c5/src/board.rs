//! Boards around the ESP32-C5: the bare module and the Waveshare ESP32-C5-MINI-KIT.
use esp_soc::devices::Ws2812Chain;
use esp_soc::{Board, BoardModel, NoBoard};

/// The board named by `--board`, or `None` if this chip has no such board.
pub fn make_board(name: &str) -> Option<Board> {
    match name {
        "none" | "bare" => Some(Box::new(NoBoard)),
        "waveshare-c5-mini" | "c5-mini" | "esp32-c5-mini-kit" => Some(Box::new(WaveshareC5Mini::new())),
        _ => None,
    }
}

/// The Waveshare ESP32-C5-MINI-KIT (ESP32-C5-MINI-1 module, ESP32-C5HF4 v1.0), as its schematic
/// draws it (`schematic/ESP32-C5-MINI-KIT.pdf` in github.com/waveshareteam/ESP32-C5-MINI-KIT, one
/// page): the RGB block's LED1, a WS2812B-1010, has DI on net GPIO27 (U1 pin 35, IO27, pulled up to
/// 3V3 by R10 10K); the BOOT block's Key1 shorts net GPIO28 (U1 pin 4, IO28; C12 100nF to GND) to
/// GND; the RESET block's Key2 shorts CHIP_PU. USB-C goes to the chip's USB-Serial/JTAG (USB_N/USB_P),
/// so the console is USB; BAT_ADC (GPIO6, R13/R14 from VBAT) and the header pins are not modelled.
pub struct WaveshareC5Mini {
    pub led: Ws2812Chain,
    pub gpio_events: u64,
}
/// LED1's DI (schematic, RGB block).
pub const PIN_LED: u8 = 27;
/// Key1 BOOT (schematic, BOOT block). GPIO28 is the strap that selects SPI boot when high
/// (GPIO_STRAPPING bit 4, IDF v5.5.4 components/soc/esp32c5/register/soc/gpio_reg.h:18-29).
pub const PIN_BOOT: u8 = 28;
impl Default for WaveshareC5Mini { fn default() -> Self { Self::new() } }
impl WaveshareC5Mini {
    pub fn new() -> Self { WaveshareC5Mini { led: Ws2812Chain::new(1), gpio_events: 0 } }
}
impl BoardModel for WaveshareC5Mini {
    fn name(&self) -> &'static str { "waveshare-c5-mini" }
    fn gpio_changes(&mut self, changes: &[(u8, bool)]) { self.gpio_events += changes.len() as u64; }
    fn gpio_events(&self) -> u64 { self.gpio_events }
    /// The RMT frame on LED1's DI: one WS2812B.
    fn rmt_frame(&mut self, pin: u8, bits: &[bool]) { if pin == PIN_LED { self.led.from_bits(bits); } }
    fn leds(&self) -> Option<(&[[u8; 3]], u64)> { Some((&self.led.leds, self.led.updates)) }
    /// BOOT is released, so GPIO28 reads high.
    fn input_levels(&self) -> Vec<(u8, bool)> { vec![(PIN_BOOT, true)] }
    fn named_pin(&self, name: &str) -> Option<u8> { match name { "boot" | "btn" | "btn1" | "key1" => Some(PIN_BOOT), "led" | "rgb" => Some(PIN_LED), _ => None } }
    fn report(&self) -> String {
        format!("[emu] waveshare-c5-mini: led {:?} ({} updates); gpio events {}", self.led.leds[0], self.led.updates, self.gpio_events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_c5_boards_are_named_and_the_others_are_not() {
        assert_eq!(make_board("waveshare-c5-mini").unwrap().name(), "waveshare-c5-mini");
        assert!(make_board("none").is_some());
        assert!(make_board("waveshare-c6-lcd147").is_none());
        let b = WaveshareC5Mini::new();
        assert_eq!((b.named_pin("boot"), b.named_pin("led")), (Some(28), Some(27)));
    }
}
