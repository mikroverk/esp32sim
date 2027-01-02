//! Physical GPIO matrix and IO_MUX route decoding shared by chip buses and board devices.
use esp_periph::{Gpio, GpSpi, RegRam};
use crate::board::SpiPins;

pub struct ChipPins {
    pub valid: u64,
    pub input_select: u32,
    /// OUT_SEL and OUT_INV, excluding output-enable control bits.
    pub output_mask: u32,
}
impl ChipPins {
    pub const C3: Self = Self { valid: (1 << 22) - 1, input_select: 0x40, output_mask: 0x1ff };
    pub const C6: Self = Self { valid: (1 << 31) - 1, input_select: 0x80, output_mask: 0x1ff };
    /// 29 pins; FUNCn_IN_SEL bit 8 routes through the matrix, FUNCn_OUT_SEL bits 8:0 and OUT_INV bit 9
    /// (IDF v5.5.4 components/soc/esp32c5/register/soc/gpio_reg.h:2788-2820,6142-6161).
    pub const C5: Self = Self { valid: (1 << 29) - 1, input_select: 0x100, output_mask: 0x3ff };
    pub const S3: Self = Self { valid: ((1u64 << 49) - 1) & !(15 << 22), input_select: 0x80, output_mask: 0x3ff };
    /// Classic ESP32 routes read the linear, S3-numbered pad copy kept by its GPIO adapter.
    pub const ESP32: Self = Self { valid: ((1u64 << 40) - 1) & !((1 << 20) | (1 << 24) | (15 << 28)), input_select: 0x80, output_mask: 0x3ff };
    pub fn routes<'a>(&'a self, gpio: &'a Gpio, mux: &'a RegRam) -> PinRoutes<'a> { PinRoutes { chip: self, gpio, mux } }
}

pub struct PinRoutes<'a> {
    chip: &'a ChipPins,
    gpio: &'a Gpio,
    mux: &'a RegRam,
}
impl PinRoutes<'_> {
    /// Programmed GPIO-latch drive, not electrical input/pull resolution or a peripheral output.
    /// IDF v5.5.4 components/soc/{esp32,esp32s3}/register/soc/gpio_reg.h:
    /// FUNC0_OUT_SEL/OUT_INV_SEL/OEN_INV_SEL bits 0..8/9/11 (lines 7065..7092 and
    /// 7790..7813); {esp32c3,esp32c6}: bits 0..7/8/10 (3883..3906 and 4992..5023).
    /// For the GPIO selector, using GPIO_ENABLE regardless of OEN_SEL is inferred
    /// model behavior shared with the classic adapter, not hardware calibration.
    pub fn software_output(&self, pin: u8) -> Option<bool> {
        let pin = usize::from(pin);
        if !self.function(pin, 1) { return None; }
        let signal = (self.chip.output_mask + 1) / 4;
        let route = self.gpio.func_out_sel[pin];
        if route & (signal * 2 - 1) != signal { return None; }
        let enabled = (self.gpio.enable & (1u64 << pin) != 0) ^ (route & (signal * 8) != 0);
        enabled.then(|| (self.gpio.out & (1u64 << pin) != 0) ^ (route & (signal * 2) != 0))
    }
    pub fn valid_pin(&self, pin: usize) -> bool { pin < 64 && self.chip.valid & (1u64 << pin) != 0 }
    fn mux(&self, pin: usize) -> u32 { self.mux.read(4 + 4 * pin as u32) }
    pub fn function(&self, pin: usize, function: u32) -> bool { self.valid_pin(pin) && self.mux(pin) & (7 << 12) == function << 12 }
    pub fn input_function(&self, pin: usize, function: u32) -> bool { self.function(pin, function) && self.mux(pin) & (1 << 9) != 0 }
    /// Matrix input selection and FUN_IE, independent of the output function.
    pub fn input_pin(&self, signal: usize) -> Option<u8> { self.input_route(signal).and_then(|(pin, inverted)| (!inverted).then_some(pin)) }
    /// `input_pin` with FUNCn_IN_INV_SEL: the pin, and whether the signal is its inverse.
    pub fn input_route(&self, signal: usize) -> Option<(u8, bool)> {
        let sel = self.gpio.func_in_sel[signal];
        let invert = self.chip.input_select >> 1;
        let pin = (sel & (invert - 1)) as usize;
        (sel & self.chip.input_select != 0 && self.valid_pin(pin) && self.mux(pin) & (1 << 9) != 0).then_some((pin as u8, sel & invert != 0))
    }
    pub fn matrix_input(&self, signal: usize) -> Option<u8> { self.input_pin(signal).filter(|&pin| self.function(pin as usize, 1)) }
    pub fn matrix_output(&self, pin: usize, signal: u32) -> bool {
        if !self.function(pin, 1) { return false; }
        let sel = self.gpio.func_out_sel[pin];
        let oen = self.chip.output_mask + 1;
        sel & (self.chip.output_mask | oen << 1) == signal && (sel & oen == 0 || self.gpio.enable & (1 << pin) != 0)
    }
    /// The peripheral signal that the matrix puts on a pin, and whether FUNCn_OUT_INV_SEL inverts it.
    pub fn output_route(&self, pin: u8) -> Option<(u32, bool)> {
        let invert = (self.chip.output_mask + 1) >> 1;
        let signal = self.gpio.func_out_sel.get(usize::from(pin))? & (invert - 1);
        [signal, signal | invert].into_iter().find(|&route| self.matrix_output(pin.into(), route)).map(|route| (signal, route & invert != 0))
    }
    pub fn output_pins(&self, signal: u32) -> impl Iterator<Item = u8> + '_ {
        (0..49).filter(move |&pin| self.matrix_output(pin, signal)).map(|pin| pin as u8)
    }
    pub fn i2c_pin(&self, signal: usize) -> Option<u8> {
        self.matrix_input(signal).filter(|&pin| self.matrix_output(pin as usize, signal as u32))
    }
    /// Signals are CLK, MISO, MOSI, CS0..5; native tuples hold function, CLK/MOSI/MISO and CS pins.
    /// IDF v5.5.4 components/soc/esp32c6/register/soc/spi_reg.h:365-403,497-559
    /// defines the shared USER phase and MISC CS disable/polarity fields.
    pub fn spi_pins(&self, spi: &GpSpi, signals: [u32; 9], gpio_signal: u32, native: &[(u32, usize, usize, usize, &[usize])]) -> SpiPins {
        let outputs = |signal, role| {
            let mut mask = 0;
            for pin in 0..64 {
                if self.valid_pin(pin)
                    && (self.matrix_output(pin, signal)
                        || native.iter().any(|&(f, c, o, _, _)| {
                            self.mux(pin) & (7 << 12) == f << 12 && [c, o][role] == pin
                        }))
                {
                    mask |= 1 << pin;
                }
            }
            mask
        };
        let user = spi.read(0x10);
        let mut pins = SpiPins {
            sclk: outputs(signals[0], 0),
            ..Default::default()
        };
        if user & (1 << 31 | 1 << 30 | 1 << 27) != 0 {
            pins.mosi = outputs(signals[2], 1);
        }
        for pin in 0..64 {
            if !self.valid_pin(pin) {
                continue;
            }
            if self.matrix_output(pin, gpio_signal)
                && self.gpio.enable & (1 << pin) != 0
                && self.gpio.out & (1 << pin) == 0
            {
                pins.cs |= 1 << pin;
            }
            for cs in 0..6 {
                if spi.read(0x20) & ((1 << cs) | (1 << (cs + 7))) == 0
                    && (self.matrix_output(pin, signals[3 + cs])
                        || native.iter().any(|&(f, _, _, _, selects)| {
                            selects.get(cs) == Some(&pin) && self.function(pin, f)
                        }))
                {
                    pins.cs |= 1 << pin;
                }
            }
        }
        if user & (1 << 28) != 0 {
            // SPI_USER.SIO shares the D pin for half-duplex transmit and receive
            // (ESP-IDF v5.5.5, ESP32-S3/C3/C6 soc/spi_reg.h).
            let single_io = user & ((1 << 17) | 1) == (1 << 17);
            let input = signals[if single_io { 2 } else { 1 }] as usize;
            pins.miso = self.matrix_input(input);
            if self.gpio.func_in_sel[input] & self.chip.input_select == 0 {
                pins.miso = native.iter().find_map(|&(f, _, mosi, miso, _)| {
                    let pin = if single_io { mosi } else { miso };
                    self.input_function(pin, f).then_some(pin as u8)
                });
            }
        }
        pins
    }
}
