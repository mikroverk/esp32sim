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
    /// A key block whose RD_DIS bit (RD_REPEAT_DATA0 bits 0-5) is set reads as zero.
    pub fn read(&self, off: u32) -> u32 {
        if (0x9c..0x15c).contains(&off) && self.ram.read(0x30) >> ((off - 0x9c) / 0x20) & 1 != 0 { return 0; }
        self.ram.read(off)
    }
    /// The RD_* registers (0x2c RD_WR_DIS to 0x178 RD_SYS_PART2_DATA7) are read-only (RO in the S3's, C3's,
    /// C5's, C6's and P4's efuse_reg.h, IDF v5.5.4): firmware cannot lift a read protection. The chips
    /// seed them through `ram`.
    pub fn write(&mut self, off: u32, v: u32) {
        match off {
            0x2c..=0x17b => {}
            0x1d4 => {}                                                          // CMD: read/pgm done immediately
            _ => self.ram.write(off, v),
        }
    }

    fn burn_block(&mut self, off: u32, data: &[u8; 32]) {
        for (i, b) in data.chunks(4).enumerate() { self.ram.write(off + 4 * i as u32, u32::from_le_bytes([b[0], b[1], b[2], b[3]])); }
    }
    /// BLOCK3 (BLOCK_USR_DATA) as `espefuse burn_block_data BLOCK3` leaves it (IDF v5.4.3 efuse_reg.h:1195).
    pub fn burn_user_data(&mut self, data: &[u8; 32]) { self.burn_block(0x7c, data); }
    /// BLOCK_KEY`n` (0-5; others are ignored) as `espefuse burn_key BLOCK_KEYn FILE HMAC_UP` leaves it:
    /// the key, KEY_PURPOSE_n = 8, the key read-protected, the key and its purpose write-protected
    /// (IDF v5.4.3 efuse_reg.h:150-466, :1305-1785; efuse/esp32s3/esp_efuse_table.csv:38-43, :115-131).
    pub fn burn_hmac_key(&mut self, n: u32, key: &[u8; 32]) {
        if n > 5 { return; }
        self.burn_block(0x9c + 0x20 * n, key);
        let (off, shift) = Self::purpose_field(n);
        self.ram.write(off, self.ram.read(off) & !(0xf << shift) | crate::hmac::PURPOSE_HMAC_UP << shift);
        self.ram.write(0x2c, self.ram.read(0x2c) | 1 << (8 + n) | 1 << (23 + n));
        self.ram.write(0x30, self.ram.read(0x30) | 1 << n);
    }
    fn purpose_field(n: u32) -> (u32, u32) { if n < 2 { (0x34, 24 + 4 * n) } else { (0x38, 4 * (n - 2)) } }
    /// KEY_PURPOSE_n and the key, which the crypto blocks see whatever RD_DIS says; zeros for no such block.
    pub fn key(&self, n: u32) -> (u32, [u8; 32]) {
        if n > 5 { return (0, [0; 32]); }
        let (off, shift) = Self::purpose_field(n);
        (self.ram.read(off) >> shift & 0xf, std::array::from_fn(|i| self.ram.read(0x9c + 0x20 * n + (i as u32 & !3)).to_le_bytes()[i & 3]))
    }
}

impl Device for Efuse {
    fn read(&mut self, off: u32) -> u32 { Efuse::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { Efuse::write(self, off, v); WriteEffect::NONE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burnt_hmac_key_is_hidden_from_software_and_kept_for_the_hardware() {
        for n in 0..6 {
            let mut e = Efuse::new([0; 6]);
            let key: [u8; 32] = std::array::from_fn(|i| i as u8 + 1);
            e.burn_hmac_key(n, &key);
            assert_eq!(e.key(n), (8, key));
            assert!((0..8).all(|i| e.read(0x9c + 0x20 * n + 4 * i) == 0), "KEY{n} is read-protected");
            assert_eq!((e.read(0x2c), e.read(0x30)), (1 << (8 + n) | 1 << (23 + n), 1 << n));
            assert!((0..6).filter(|&k| k != n).all(|k| e.key(k) == (0, [0; 32])));
        }
    }

    #[test]
    fn user_data_reads_back_in_byte_order() {
        let mut e = Efuse::new([0; 6]);
        let mut data = [0u8; 32];
        data[..6].copy_from_slice(b"SN1234");
        e.burn_user_data(&data);
        assert_eq!((e.read(0x7c).to_le_bytes(), e.read(0x80).to_le_bytes()), (*b"SN12", *b"34\0\0"));
    }

    #[test]
    fn the_firmware_cannot_write_the_read_registers() {
        let mut e = Efuse::new([0; 6]);
        e.burn_hmac_key(0, &[0x5a; 32]);
        for off in (0x2c..=0x178).step_by(4) {
            let before = e.ram.read(off);
            e.write(off, !before);
            assert_eq!(e.ram.read(off), before, "{off:#x}");
        }
        assert_eq!(e.read(0x9c), 0, "KEY0 is still read-protected");
        for off in [0x28, 0x1c8] { e.write(off, 0x55); assert_eq!(e.read(off), 0x55, "{off:#x} is writable"); }
    }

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
