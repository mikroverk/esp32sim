//! Si5351A clock generator (10-pin, CLK0 to CLK2) on a 25 MHz crystal: the register file and the frequencies it asks for.
use std::sync::{Arc, Mutex};
use esp_periph::i2c::I2cDevice;

pub const SI5351_ADDRESS: u8 = 0x60;
const CRYSTAL_HZ: f64 = 25e6;
/// The range of the PLLs' VCOs (AN619 §2).
const VCO_HZ: std::ops::RangeInclusive<f64> = 600e6..=900e6;

/// Register addresses, fields and formulas: Skyworks AN619 Rev. 0.8.
pub struct Si5351 { regs: [u8; 256], ptr: u8, selecting: bool }

impl Default for Si5351 { fn default() -> Self { Self::new() } }
impl Si5351 {
    /// AN619's reset value of the registers modelled here is 0: every output on, straight from the crystal. A part with
    /// a programmed NVM starts from that instead, which is not modelled.
    pub fn new() -> Self { Self { regs: [0; 256], ptr: 0, selecting: false } }

    /// a + b/c of the eight parameter registers at `at` (AN619 §3.2, §4.1.2): P1 = 128a + floor(128b/c) - 512, P2 = 128b - c·floor(128b/c),
    /// P3 = c, so (P1 + 512 + P2/P3) / 128 gives it back. None while P3 is 0, as before the first write.
    fn ratio(&self, at: usize) -> Option<f64> {
        let r = |n: usize| u32::from(self.regs[at + n]);
        let p1 = (r(2) & 3) << 16 | r(3) << 8 | r(4);
        let p2 = (r(5) & 0x0f) << 16 | r(6) << 8 | r(7);
        let p3 = (r(5) & 0xf0) << 12 | r(0) << 8 | r(1);
        (p3 != 0).then(|| (f64::from(p1) + 512.0 + f64::from(p2) / f64::from(p3)) / 128.0)
    }

    /// PLL A (0) or B (1) in Hz, None while its feedback divider is unset or puts it out of range.
    pub fn pll_hz(&self, pll: usize) -> Option<f64> {
        self.ratio(26 + 8 * pll).map(|n| CRYSTAL_HZ * n).filter(|hz| VCO_HZ.contains(hz))
    }

    /// What CLK0, CLK1 or CLK2 puts out in Hz; None when disabled, powered down, or without a source.
    pub fn output_hz(&self, clk: usize) -> Option<f64> {
        let control = self.regs[16 + clk];
        if self.regs[3] >> clk & 1 != 0 || control & 0x80 != 0 { return None; }
        let divided = 1u32 << (self.regs[44 + 8 * clk] >> 4 & 7);
        let source = match control >> 2 & 3 {
            0 => CRYSTAL_HZ,
            // CLKIN is not on the 10-pin part; 10b is Multisynth 0 for CLK1 and CLK2, and reserved for CLK0
            1 => return None,
            from => {
                if from == 2 && clk == 0 { return None; }
                let ms = if from == 2 { 0 } else { clk };
                let at = 42 + 8 * ms;
                // AN619 §4.1.3: MSx_DIVBY4 = 11b divides by 4, whatever P1 says
                let by = if self.regs[at + 2] >> 2 & 3 == 3 { 4.0 } else { self.ratio(at)? };
                self.pll_hz(usize::from(self.regs[16 + ms] >> 5 & 1))? / by
            }
        };
        Some(source / f64::from(divided))
    }

    /// Register 0: SYS_INIT and the crystal's LOS are clear, LOL_A and LOL_B (bits 5 and 6) are set while that PLL cannot lock.
    fn status(&self) -> u8 { u8::from(self.pll_hz(0).is_none()) << 5 | u8::from(self.pll_hz(1).is_none()) << 6 }
}

impl I2cDevice for Si5351 {
    fn start(&mut self, read: bool) -> bool { self.selecting = !read; true }
    fn write(&mut self, b: u8) -> bool {
        if self.selecting { self.ptr = b; self.selecting = false; return true; }
        // 0 is read only; 177's PLL resets clear themselves
        if self.ptr != 0 { self.regs[usize::from(self.ptr)] = if self.ptr == 177 { b & !0xa0 } else { b }; }
        self.ptr = self.ptr.wrapping_add(1);
        true
    }
    fn read(&mut self) -> u8 {
        let b = if self.ptr == 0 { self.status() } else { self.regs[usize::from(self.ptr)] };
        self.ptr = self.ptr.wrapping_add(1);
        b
    }
}

/// The chip on the bus and in the board's report: it has its own supply, so a reset of the ESP32 leaves it running.
#[derive(Clone, Default)]
pub struct Si5351Shared(pub Arc<Mutex<Si5351>>);
impl I2cDevice for Si5351Shared {
    fn start(&mut self, read: bool) -> bool { self.0.lock().unwrap().start(read) }
    fn write(&mut self, b: u8) -> bool { self.0.lock().unwrap().write(b) }
    fn read(&mut self) -> u8 { self.0.lock().unwrap().read() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(d: &mut Si5351, reg: u8, bytes: &[u8]) { assert!(d.start(false)); for &b in [reg].iter().chain(bytes) { assert!(d.write(b)); } }
    fn get(d: &mut Si5351, reg: u8) -> u8 { put(d, reg, &[]); assert!(d.start(true)); d.read() }
    /// AN619's formulas the other way round, for a + b/c.
    fn parameters(a: u32, b: u32, c: u32) -> [u8; 8] {
        let f = 128 * b / c;
        let (p1, p2, p3) = (128 * a + f - 512, 128 * b - c * f, c);
        [(p3 >> 8) as u8, p3 as u8, (p1 >> 16) as u8 & 3, (p1 >> 8) as u8, p1 as u8, (p3 >> 12) as u8 & 0xf0 | (p2 >> 16) as u8 & 15, (p2 >> 8) as u8, p2 as u8]
    }

    #[test]
    fn fractional_dividers_give_the_frequency_asked_for() {
        let mut d = Si5351::new();
        assert_eq!((get(&mut d, 0), d.output_hz(0)), (0x60, Some(25e6)), "no PLL locked, the crystal on the output");
        put(&mut d, 16, &[0x8f]);
        put(&mut d, 26, &parameters(35, 936_000, 1_000_000)); // 898.4 MHz
        assert_eq!(get(&mut d, 0), 0x40, "PLL A locked");
        put(&mut d, 42, &parameters(32, 0, 1));
        assert_eq!(d.output_hz(0), None, "still powered down");
        put(&mut d, 16, &[0x4f]);
        assert!((d.output_hz(0).unwrap() - 28.075e6).abs() < 0.01);
        put(&mut d, 3, &[0xff]); assert_eq!(d.output_hz(0), None, "register 3 disables");
        put(&mut d, 3, &[0xfe]);
        // R0 = 128
        let r = get(&mut d, 44); put(&mut d, 44, &[r | 7 << 4]);
        assert!((d.output_hz(0).unwrap() - 28.075e6 / 128.0).abs() < 0.01);
    }

    #[test]
    fn outputs_choose_their_source() {
        let mut d = Si5351::new();
        put(&mut d, 26, &parameters(36, 0, 1)); put(&mut d, 34, &parameters(24, 0, 1));
        assert_eq!((get(&mut d, 0), d.pll_hz(0), d.pll_hz(1)), (0, Some(900e6), Some(600e6)));
        put(&mut d, 42, &parameters(90, 0, 1)); put(&mut d, 58, &parameters(6, 1, 2));
        put(&mut d, 16, &[0x0f, 0x0b, 0x2f]); // MS0 on PLL A, CLK1 from MS0, MS2 on PLL B
        assert_eq!([0, 1].map(|c| d.output_hz(c)), [Some(10e6), Some(10e6)]);
        assert!((d.output_hz(2).unwrap() - 600e6 / 6.5).abs() < 0.01);
        put(&mut d, 16, &[0x03, 0x07, 0x2f]);
        assert_eq!([0, 1].map(|c| d.output_hz(c)), [Some(25e6), None], "the crystal, and the CLKIN this part lacks");
        put(&mut d, 60, &[0x0c]); // MS2_DIVBY4
        assert_eq!(d.output_hz(2), Some(150e6));
        put(&mut d, 34, &parameters(40, 0, 1));
        assert_eq!((get(&mut d, 0), d.output_hz(2)), (0x40, None), "1 GHz is out of the PLL's range");
    }

    #[test]
    fn registers_read_back_wrap_and_reset_bits_clear() {
        let mut d = Si5351::new();
        put(&mut d, 0, &[0xff, 0x12]); assert_eq!((get(&mut d, 0), get(&mut d, 1)), (0x60, 0x12), "register 0 is read only");
        put(&mut d, 177, &[0xac]); assert_eq!(get(&mut d, 177), 0x0c);
        put(&mut d, 255, &[7, 9, 5]); assert_eq!((get(&mut d, 255), get(&mut d, 1)), (7, 5));
        for reg in 0..=255 { put(&mut d, reg, &[0xff; 9]); for c in 0..3 { d.output_hz(c); } get(&mut d, 0); }
    }
}
