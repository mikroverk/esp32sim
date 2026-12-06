//! ES8311 control bus on the Cardputer ADV. PCM comes from the SoC's I²S engine.
use crate::i2c::{I2cDevice, Reg8Device};

pub(super) struct Es8311 {
    registers: Reg8Device,
    read_pending: bool,
}

impl Default for Es8311 {
    fn default() -> Self {
        Self { registers: Reg8Device::new("es8311", &[(0xfd, 0x83), (0xfe, 0x11)]), read_pending: false }
    }
}

impl I2cDevice for Es8311 {
    fn start(&mut self, read: bool) -> bool {
        self.read_pending = read;
        self.registers.start(read)
    }

    fn write(&mut self, byte: u8) -> bool { self.registers.write(byte) }

    fn read(&mut self) -> u8 {
        // ES8311 datasheet §5, Fig. 1b: one byte per addressed read.
        // A physical ADV read of 0xfd for two bytes returns 0x83, 0xff.
        if std::mem::take(&mut self.read_pending) { self.registers.read() } else { 0xff }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cardputer_codec_releases_sda_after_one_byte() {
        let mut codec = Es8311::default();
        assert!(codec.start(false));
        assert!(codec.write(0xfd));
        assert!(codec.start(true));
        assert_eq!([codec.read(), codec.read()], [0x83, 0xff]);

        assert!(codec.start(false));
        assert!(codec.write(0xfe));
        assert!(codec.start(true));
        assert_eq!(codec.read(), 0x11);
    }
}
