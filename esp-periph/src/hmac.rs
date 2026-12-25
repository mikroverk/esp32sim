use crate::device::{Device, WriteEffect};
use crate::sha::{sha256_block, sha256_init};

// ------------------------------------------------------------------ HMAC accelerator (HMAC-SHA256, upstream mode)
/// eFuse key purpose HMAC_UP: the result goes to software (IDF v5.4.3 hal/esp32s3/include/hal/hmac_ll.h:28).
pub const PURPOSE_HMAC_UP: u32 = 8;

/// The ESP32-S3's HMAC block: HMAC-SHA256 with a key software cannot read, taken from an eFuse key
/// block. Registers: IDF v5.4.3 components/soc/esp32s3/include/soc/hwcrypto_reg.h:92-113, used as
/// hal/hmac_hal.c and esp_security/src/esp_hmac.c do. Only the upstream purpose is modelled: the
/// downstream ones (JTAG re-enable, DS) report a configuration error.
pub struct Hmac {
    /// the purpose and key of the eFuse block `key_id` names, latched by the chip before SET_PARA_FINISH
    pub efuse_key: (u32, [u8; 32]),
    pub key_id: u32,
    purpose: u32, error: bool, active: bool, pad: bool, blocks: u64,
    inner: [u32; 16], wdata: [u32; 16], rdata: [u32; 8],
}
impl Hmac {
    pub fn new() -> Self {
        Hmac { efuse_key: (0, [0; 32]), key_id: 0, purpose: 0, error: false, active: false, pad: false, blocks: 0,
               inner: [0; 16], wdata: [0; 16], rdata: [0; 8] }
    }
    fn key_block(&self, xor: u32) -> [u32; 16] {
        std::array::from_fn(|i| xor ^ self.efuse_key.1.get(4 * i..4 * i + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])))
    }
    fn configure(&mut self) {
        self.error = self.purpose != PURPOSE_HMAC_UP || self.efuse_key.0 != self.purpose;
        self.active = !self.error;
        self.pad = false;
        self.blocks = 1;
        self.rdata = [0; 8];
        self.inner = sha256_init();
        let key = self.key_block(0x3636_3636);
        sha256_block(&mut self.inner, &key);
    }
    fn message_block(&mut self) {
        if !self.active { return; }
        let words = self.wdata.map(u32::swap_bytes);
        sha256_block(&mut self.inner, &words);
        self.blocks += 1;
        if self.pad { self.finish(); }
    }
    /// SET_MESSAGE_END: the message was whole blocks, the hardware appends the padding block.
    fn pad_block(&mut self) {
        if !self.active { return; }
        let bits = self.blocks * 512;
        let mut words = [0u32; 16];
        words[0] = 0x8000_0000; words[14] = (bits >> 32) as u32; words[15] = bits as u32;
        sha256_block(&mut self.inner, &words);
        self.finish();
    }
    fn finish(&mut self) {
        if !self.active { return; }
        self.active = false;
        let mut outer = sha256_init();
        sha256_block(&mut outer, &self.key_block(0x5c5c_5c5c));
        let mut words = [0u32; 16];
        words[..8].copy_from_slice(&self.inner[..8]);
        words[8] = 0x8000_0000; words[15] = 768;
        sha256_block(&mut outer, &words);
        self.rdata = std::array::from_fn(|i| outer[i].swap_bytes());
    }
    pub fn read(&self, off: u32) -> u32 {
        match off {
            0x68 => self.error as u32,
            0xc0..=0xdf => self.rdata[((off - 0xc0) / 4) as usize],
            _ => 0,                                                              // QUERY_BUSY (0x6c): done at once; the rest is write-only
        }
    }
    pub fn write(&mut self, off: u32, v: u32) {
        match off {
            0x44 => self.purpose = v & 0xf,
            0x48 => self.key_id = v & 7,
            0x80..=0xbf => self.wdata[((off - 0x80) / 4) as usize] = v,
            0x40 if v & 1 != 0 => *self = Hmac::new(),                           // SET_START
            0x4c if v & 1 != 0 => self.configure(),                              // SET_PARA_FINISH
            0x50 if v & 1 != 0 => self.message_block(),                          // SET_MESSAGE_ONE: WDATA holds a block
            0x58 if v & 1 != 0 => self.pad_block(),                              // SET_MESSAGE_END
            0x5c => { self.rdata = [0; 8]; self.active = false; }                // SET_RESULT_FINISH
            0xf0 if v & 1 != 0 => self.pad = true,                               // SET_MESSAGE_PAD: the next block is the last
            0xf4 if v & 1 != 0 => self.finish(),                                 // ONE_BLOCK: the block written was the only one
            _ => {}
        }
    }
}

impl Device for Hmac {
    fn read(&mut self, off: u32) -> u32 { Hmac::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { Hmac::write(self, off, v); WriteEffect::NONE }
}

impl Default for Hmac { fn default() -> Self { Self::new() } }

#[cfg(test)]
mod tests {
    use super::*;

    fn start(key: [u8; 32], efuse_purpose: u32, purpose: u32) -> Hmac {
        let mut h = Hmac::new();
        h.write(0x40, 1);
        h.write(0x44, purpose);
        h.write(0x48, 0);
        h.efuse_key = (efuse_purpose, key);
        h.write(0x4c, 1);
        h
    }
    fn block(h: &mut Hmac, bytes: &[u8]) {
        for (i, c) in bytes.chunks(4).enumerate() { h.write(0x80 + 4 * i as u32, u32::from_le_bytes(c.try_into().unwrap())); }
        h.write(0x50, 1);
    }
    fn result(h: &Hmac) -> String { (0..8).flat_map(|i| h.read(0xc0 + 4 * i).to_le_bytes()).map(|b| format!("{b:02x}")).collect() }
    /// `esp_hmac_calculate`'s register sequence (IDF v5.4.3 esp_security/src/esp_hmac.c).
    fn calculate(key: [u8; 32], message: &[u8]) -> String {
        let mut h = start(key, PURPOSE_HMAC_UP, PURPOSE_HMAC_UP);
        assert_eq!(h.read(0x68), 0);
        let mut padded = message.to_vec();
        padded.push(0x80);
        while padded.len() % 64 != 56 { padded.push(0); }
        padded.extend_from_slice(&(message.len() as u64 * 8 + 512).to_be_bytes());
        let count = padded.len() / 64;
        if count == 1 { block(&mut h, &padded); h.write(0xf4, 1); }
        else {
            for (i, b) in padded.chunks(64).enumerate() {
                if i > 0 { h.write(if i + 1 == count { 0xf0 } else { 0x54 }, 1); }
                block(&mut h, b);
            }
        }
        result(&h)
    }

    /// RFC 4231 test cases 1 to 3, whose keys fit a key block (HMAC pads a short key with zeros).
    #[test]
    fn rfc4231_vectors() {
        let key = |k: &[u8]| { let mut b = [0u8; 32]; b[..k.len()].copy_from_slice(k); b };
        assert_eq!(calculate(key(&[0x0b; 20]), b"Hi There"), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(calculate(key(b"Jefe"), b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(calculate(key(&[0xaa; 20]), &[0xdd; 50]), "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe");
    }

    /// A message of whole blocks ends either with software's padding block or with SET_MESSAGE_END.
    #[test]
    fn software_and_hardware_padding_agree_on_whole_blocks() {
        let message: Vec<u8> = (0..128).collect();
        let mut h = start([7; 32], PURPOSE_HMAC_UP, PURPOSE_HMAC_UP);
        block(&mut h, &message[..64]);
        h.write(0x54, 1);
        block(&mut h, &message[64..]);
        h.write(0x58, 1);
        assert_eq!(result(&h), calculate([7; 32], &message));
        h.write(0x5c, 2);
        assert_eq!(result(&h), "0".repeat(64), "SET_RESULT_FINISH clears the result");
    }

    #[test]
    fn a_key_with_another_purpose_is_a_configuration_error() {
        for (efuse, asked) in [(0, 8), (7, 8), (8, 7), (7, 7)] {
            let mut h = start([7; 32], efuse, asked);
            assert_eq!(h.read(0x68), 1, "eFuse purpose {efuse}, asked for {asked}");
            block(&mut h, &[0; 64]);
            h.write(0xf4, 1);
            assert_eq!(result(&h), "0".repeat(64));
        }
    }
}
