use crate::device::{Device, WriteEffect};
use crate::regram::RegRam;

// ------------------------------------------------------------------ efuse
/// The ESP32-S3's efuse block (IDF v5.5.5 components/soc/esp32s3/register/soc/efuse_reg.h:678-818,
/// 1014-1021). The C3 keeps these fields in the same bits and rewrites them with its own values;
/// the C6 and P4 lay BLK1 out differently and rewrite the words they use.
pub struct Efuse { pub ram: RegRam }
impl Efuse {
    pub fn new(mac: [u8; 6]) -> Self {
        let mut e = Efuse { ram: RegRam::new() };
        e.ram.write(0x44, u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]));
        e.ram.write(0x48, (mac[0] as u32) << 8 | mac[1] as u32);                // RD_MAC_SPI_SYS_1: MAC high; SPI_PAD_CONFIG_CLK (16..21) = 0, the default flash pins
        e.ram.write(0x50, 2 << 18);                                              // RD_MAC_SPI_SYS_3: WAFER_VERSION_MINOR_LO = 2 (rev v0.2)
        e.ram.write(0x6c, 1);                                                    // blk_version_major = 1
        e.ram.write(0x1cc, 0x8c);
        e.ram.write(0x1d0, 0);
        e
    }
    pub fn read(&self, off: u32) -> u32 { self.ram.read(off) }
    pub fn write(&mut self, off: u32, v: u32) { match off { 0x1d4 => {} /* CMD: read/pgm done immediately */ _ => self.ram.write(off, v) } }
}

impl Device for Efuse {
    fn read(&mut self, off: u32) -> u32 { Efuse::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { Efuse::write(self, off, v); WriteEffect::NONE }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IDF v5.5.5 esp32s3 efuse_reg.h: SPI_PAD_CONFIG_CLK is RD_MAC_SPI_SYS_1 (0x48) bits 16..21,
    /// WAFER_VERSION_MINOR_LO is RD_MAC_SPI_SYS_3 (0x50) bits 18..20. A nonzero CLK pad makes the
    /// S3 ROM run flash on custom pins; the wafer field is what the bootloader prints.
    #[test]
    fn the_s3_wafer_revision_sits_in_its_own_word_and_the_flash_pads_stay_default() {
        let e = Efuse::new([0x30, 0xed, 0xa0, 0x00, 0x11, 0x22]);
        assert_eq!(e.read(0x48), 0x30ed);
        assert_eq!(e.read(0x48) >> 16 & 0x3f, 0, "SPI_PAD_CONFIG_CLK");
        assert_eq!(e.read(0x50), 2 << 18, "WAFER_VERSION_MINOR_LO = 2, PKG_VERSION and BLK_VERSION_MINOR 0");
        assert_eq!(e.read(0x58) >> 23 & 7, 0, "WAFER_VERSION_MINOR_HI and MAJOR");
    }
}
