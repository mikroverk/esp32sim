//! PCF8574/A and MCP23008/17 I2C GPIO expanders.
use esp_periph::i2c::I2cDevice;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GpioExpanderKind { Pcf8574, Pcf8574a, Mcp23008, Mcp23017 }

/// Shared pin state: external inputs default high; levels and driven are physical pins.
pub type GpioExpanderShared = Arc<Mutex<GpioExpanderPins>>;
pub struct GpioExpanderPins { pub input: u16, pub levels: u16, pub driven: u16 }
impl Default for GpioExpanderPins {
    fn default() -> Self { Self { input: 0xffff, levels: 0xffff, driven: 0 } }
}

pub struct GpioExpander {
    kind: GpioExpanderKind, regs: [[u8; 2]; 11], ptr: u8, first: bool,
    pub pins: GpioExpanderShared,
}
impl GpioExpander {
    pub fn new(kind: GpioExpanderKind) -> Self {
        let mut regs = [[0; 2]; 11];
        if matches!(kind, GpioExpanderKind::Pcf8574 | GpioExpanderKind::Pcf8574a) { regs[10] = [0xff; 2]; }
        else { regs[0] = [0xff; 2]; }
        Self { kind, regs, ptr: 0, first: true, pins: Arc::new(Mutex::new(GpioExpanderPins::default())) }
    }
    fn pcf(&self) -> bool { matches!(self.kind, GpioExpanderKind::Pcf8574 | GpioExpanderKind::Pcf8574a) }
    fn wide(&self) -> bool { self.kind == GpioExpanderKind::Mcp23017 }
    fn bank(&self) -> bool { self.wide() && self.regs[5][0] & 0x80 != 0 }
    // MCP23017 DS20001952 §3.0: BANK changes the register address map.
    fn locate(&self, ptr: u8) -> Option<(usize, usize)> {
        let a = usize::from(ptr);
        if !self.wide() { (a < 11).then_some((a, 0)) }
        else if self.bank() {
            let port = a >> 4; let reg = a & 15;
            (port < 2 && reg < 11).then_some((reg, port))
        } else { (a < 22).then_some((a / 2, a % 2)) }
    }
    // §3.2.1: byte mode toggles the port only in BANK=0 on the 17.
    fn advance(&mut self) {
        if self.regs[5][0] & 0x20 != 0 {
            if self.wide() && !self.bank() { self.ptr ^= 1; }
        } else {
            let end = if self.wide() { if self.bank() { 0x1a } else { 0x15 } } else { 0x0a };
            self.ptr = if self.ptr >= end { 0 } else { self.ptr + 1 };
        }
    }
    fn levels(&self) -> u16 {
        let input = self.pins.lock().unwrap_or_else(|e| e.into_inner()).input;
        let latch = u16::from_le_bytes(self.regs[10]);
        if self.pcf() { input & latch } else {
            let dir = u16::from_le_bytes(self.regs[0]);
            (input & dir) | (latch & !dir)
        }
    }
    fn publish(&self) {
        let levels = self.levels();
        let mask = if self.wide() { 0xffff } else { 0xff };
        let driven = if self.pcf() { !u16::from_le_bytes(self.regs[10]) } else { !u16::from_le_bytes(self.regs[0]) } & mask;
        let mut pins = self.pins.lock().unwrap_or_else(|e| e.into_inner());
        pins.levels = levels & mask; pins.driven = driven;
    }
    /// Update external levels and publish the resulting physical state.
    pub fn set_inputs(&self, input: u16) {
        self.pins.lock().unwrap_or_else(|e| e.into_inner()).input = input;
        self.publish();
    }
}
impl I2cDevice for GpioExpander {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, value: u8) -> bool {
        if self.pcf() { self.regs[10][0] = value; self.publish(); return true; }
        if self.first { self.ptr = value; self.first = false; return true; }
        if let Some((r, p)) = self.locate(self.ptr) {
            match r {
                // MCP23017 DS20001952D Register 3-5; MCP23008 DS21919E Register 1-6.
                5 => self.regs[5] = [value & if self.wide() { 0xfe } else { 0x3e }; 2],
                7 | 8 => (),
                9 | 10 => self.regs[10][p] = value,
                _ => self.regs[r][p] = value,
            }
        }
        self.publish(); self.advance(); true
    }
    fn read(&mut self) -> u8 {
        if self.pcf() { self.publish(); return self.levels() as u8; }
        let value = match self.locate(self.ptr) {
            Some((9, p)) => (self.levels().to_le_bytes()[p]) ^ (self.regs[1][p] & self.regs[0][p]),
            Some((r, p)) => self.regs[r][p],
            None => 0xff,
        };
        self.advance(); value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wr(d: &mut GpioExpander, b: &[u8]) { assert!(d.start(false)); for &v in b { assert!(d.write(v)); } }
    fn rd(d: &mut GpioExpander, reg: u8, n: usize) -> Vec<u8> {
        wr(d, &[reg]); assert!(d.start(true)); (0..n).map(|_| d.read()).collect()
    }
    #[test]
    fn gpio_expander_pcf_quasi_bidirectional() {
        for k in [GpioExpanderKind::Pcf8574, GpioExpanderKind::Pcf8574a] {
            let mut d = GpioExpander::new(k); d.set_inputs(0xfffb);
            assert_eq!(d.read(), 0xfb); wr(&mut d, &[0x7f]); assert_eq!(d.read(), 0x7b);
            let p = d.pins.lock().unwrap(); assert_eq!((p.levels, p.driven), (0x7b, 0x80));
        }
    }
    #[test]
    fn gpio_expander_mcp_registers_and_ports() {
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23017);
        assert_eq!(rd(&mut d, 0, 2), [0xff, 0xff]);
        wr(&mut d, &[0, 0xfe, 0x7f]); wr(&mut d, &[0x14, 1, 0x80]);
        d.set_inputs(0xfff7); assert_eq!(rd(&mut d, 0x12, 2), [0xf7, 0xff]);
        wr(&mut d, &[2, 8, 0]); assert_eq!(rd(&mut d, 0x12, 2), [0xff, 0xff]);
        let p = d.pins.lock().unwrap(); assert_eq!((p.levels, p.driven), (0xfff7, 0x8001));
    }
    #[test]
    fn gpio_expander_bank_and_byte_mode() {
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23017);
        wr(&mut d, &[0x0a, 0x20]); wr(&mut d, &[0x14, 0x55, 0xaa, 0x33]);
        assert_eq!(rd(&mut d, 0x14, 4), [0x33, 0xaa, 0x33, 0xaa]);
        wr(&mut d, &[0x0a, 0xa0]); wr(&mut d, &[0x0a, 0x11, 0x22]);
        assert_eq!(rd(&mut d, 0x0a, 2), [0x22, 0x22]);
        assert_eq!(rd(&mut d, 0x1a, 1), [0xaa]);
        wr(&mut d, &[0x05, 0x80]); wr(&mut d, &[0x10, 0x12, 0x34]);
        assert_eq!(rd(&mut d, 0x10, 2), [0x12, 0x34]);
    }
    #[test]
    fn gpio_expander_iocon_reserved_and_mirrored() {
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23008);
        wr(&mut d, &[5, 0xc1]); assert_eq!(rd(&mut d, 5, 1), [0]);
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23017);
        wr(&mut d, &[0x0a, 0x01]); assert_eq!(rd(&mut d, 0x0a, 2), [0, 0]);
        wr(&mut d, &[0x0a, 0x02]); assert_eq!(rd(&mut d, 0x0b, 1), [0x02]);
    }
    #[test]
    fn gpio_expander_read_only_interrupts_and_input_polarity() {
        for (kind, intf, intcap, ipol, gpio) in [
            (GpioExpanderKind::Mcp23008, 7, 8, 1, 9),
            (GpioExpanderKind::Mcp23017, 14, 16, 2, 18),
        ] {
            let mut d = GpioExpander::new(kind);
            wr(&mut d, &[intf, 0xff]); wr(&mut d, &[intcap, 0xff]);
            assert_eq!(rd(&mut d, intf, 1), [0]); assert_eq!(rd(&mut d, intcap, 1), [0]);
            wr(&mut d, &[0, 0xfe]); wr(&mut d, &[gpio, 1]); wr(&mut d, &[ipol, 1]);
            assert_eq!(rd(&mut d, gpio, 1), [0xff]);
        }
    }
    #[test]
    fn gpio_expander_sequential_rollovers() {
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23008);
        wr(&mut d, &[0, 0x12]); wr(&mut d, &[10, 0x34]);
        assert_eq!(rd(&mut d, 10, 2), [0x34, 0x12]);
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23017);
        wr(&mut d, &[0, 0x12]); wr(&mut d, &[0x15, 0x34]);
        assert_eq!(rd(&mut d, 0x15, 2), [0x34, 0x12]);
        wr(&mut d, &[0x0a, 0x80]);
        assert_eq!(rd(&mut d, 0x1a, 2), [0x34, 0x12]);
    }
    #[test]
    fn gpio_expander_mcp23008_and_invalid_register() {
        let mut d = GpioExpander::new(GpioExpanderKind::Mcp23008);
        wr(&mut d, &[5, 0x20]); wr(&mut d, &[9, 0xaa, 0x55]);
        assert_eq!(rd(&mut d, 10, 2), [0x55, 0x55]);
        assert_eq!(rd(&mut d, 0xfe, 1), [0xff]);
    }
}
