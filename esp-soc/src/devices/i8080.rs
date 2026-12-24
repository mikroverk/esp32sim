//! An 8-bit 8080-I write bus on GPIOs (WR, RS, CS, D0..D7), decoded from the chip's driven output state.

/// The panel side of an 8080-I bus driven by software: a byte is latched on each WR rising edge
/// while CS is low, with RS as D/C (ILI9341_DS_V1.11 §7.1.2 and §7.1.3; ILI9488_IDT_V100_20121128
/// §4.7.3). Reads (RD) are not modelled.
///
/// Levels come from the GPIO words after each output or enable write, not from the change list:
/// that list is in pin order, so a write that moves WR and data together (TFT_eSPI 2.5.43's S3
/// parallel `tft_Write_8` clears data and WR in one `GPIO.out_w1tc` write) would otherwise read
/// data from before or after the write depending on the pin numbers. A pin is high only when it is
/// both output-enabled and set, the level the GPIO model reports to the board for that pin.
pub struct I8080Bus { wr: u64, rs: u64, cs: u64, data: [u64; 8], wr_high: bool }

impl I8080Bus {
    /// Pins at or past 64 match no GPIO, so they never drive the bus.
    pub fn new(wr: u8, rs: u8, cs: u8, data: [u8; 8]) -> Self {
        let bit = |pin: u8| 1u64.checked_shl(pin.into()).unwrap_or(0);
        I8080Bus { wr: bit(wr), rs: bit(rs), cs: bit(cs), data: data.map(bit), wr_high: false }
    }

    /// The GPIO output and enable words after one write. Returns the byte and RS when WR rose
    /// while CS was low.
    #[inline]
    pub fn sample(&mut self, enabled: u64, output: u64) -> Option<(u8, bool)> {
        let driven = enabled & output;
        let wr = driven & self.wr != 0;
        let rose = wr && !self.wr_high;
        self.wr_high = wr;
        if !rose || driven & self.cs != 0 { return None; }
        let byte = self.data.iter().enumerate().fold(0u8, |b, (i, &m)| b | (u8::from(driven & m != 0) << i));
        Some((byte, driven & self.rs != 0))
    }
}
