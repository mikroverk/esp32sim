//! A read-only serial device on three software-driven GPIOs: the guest toggles SCLK and CS and
//! samples the device's data-out pin (the MAX6675's SO). There is no MOSI; the slave only talks.

/// What a GPIO-clocked, slave-to-master device sends: one frame per CS-low pulse.
pub trait ShiftOutDevice {
    /// CS fell. The frame this selection shifts out, MSB first, in the low `bits` (at most 32) of
    /// the word.
    fn select(&mut self) -> (u32, u8);
    /// CS rose.
    fn deselect(&mut self) {}
}

/// What the device does to its data-out pin after an edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Drive {
    Level(bool),
    /// High impedance: the pad resolves through its pulls.
    Release,
}

/// The slave's view of SCLK and CS, and the data-out pin it drives. CS falling puts the frame's
/// first bit on the pin; each SCLK falling edge while selected moves to the next bit, so a reader
/// that samples before (or on) the rising edge sees the bits in order. CS rising releases the
/// pin and ends the transaction. Past the frame's last bit the pin is held low. This is the
/// MAX6675's timing (19-2235 Rev 1, Figure 1b: tDV from CS fall, tDO from SCK fall, tTR to
/// three-state from CS rise). Only a falling edge after a rising one shifts: Adafruit's
/// MAX6675-library 1.1.2 leaves SCLK high after a read and lowers it first thing in the next,
/// before sampling D15, and it reads the same word every time.
pub struct ShiftOut {
    pub sclk_pin: u8, pub cs_pin: u8, pub out_pin: u8,
    sclk: bool, cs: bool,
    /// SCLK rose since CS fell.
    clocked: bool,
    frame: u32, bits: u8, sent: u8,
    device: Box<dyn ShiftOutDevice>,
}

impl ShiftOut {
    pub fn new(sclk_pin: u8, cs_pin: u8, out_pin: u8, device: Box<dyn ShiftOutDevice>) -> Self {
        ShiftOut { sclk_pin, cs_pin, out_pin, sclk: false, cs: true, clocked: false, frame: 0, bits: 0, sent: 0, device }
    }

    fn bit(&self) -> bool { self.sent < self.bits && self.frame >> (self.bits - 1 - self.sent) & 1 != 0 }

    /// Feed one GPIO output change, in order. Returns what the data-out pin does now, if anything.
    #[inline]
    pub fn pin(&mut self, pin: u8, level: bool) -> Option<Drive> {
        if pin == self.cs_pin {
            if std::mem::replace(&mut self.cs, level) == level { return None; }
            if level { self.device.deselect(); return Some(Drive::Release); }
            let (frame, bits) = self.device.select();
            (self.frame, self.bits, self.sent, self.clocked) = (frame, bits.min(32), 0, false);
            Some(Drive::Level(self.bit()))
        } else if pin == self.sclk_pin {
            let was = std::mem::replace(&mut self.sclk, level);
            if self.cs || was == level { return None; }
            if level { self.clocked = true; return None; }
            if !self.clocked { return None; }
            self.sent = self.sent.saturating_add(1);
            Some(Drive::Level(self.bit()))
        } else {
            None
        }
    }

    /// A chip reset: the guest's pins go back to inputs, so a transaction in flight ends. Returns
    /// whether the data-out pin was driven and must be released.
    pub fn reset(&mut self) -> bool {
        let selected = !self.cs;
        if selected { self.device.deselect(); }
        (self.sclk, self.cs, self.sent, self.clocked) = (false, true, 0, false);
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(u32, u8);
    impl ShiftOutDevice for Fixed { fn select(&mut self) -> (u32, u8) { (self.0, self.1) } }

    /// SCLK 2, CS 3, SO 4. Clock `n` bits as the Arduino MAX6675 driver does (SCLK low, sample,
    /// SCLK high) and collect what the reader sees on SO.
    fn read(s: &mut ShiftOut, first: Option<Drive>, n: usize) -> Vec<bool> {
        let mut so = match first { Some(Drive::Level(l)) => l, other => panic!("CS fall drove {other:?}") };
        let mut bits = Vec::new();
        for _ in 0..n {
            if let Some(Drive::Level(l)) = s.pin(2, false) { so = l; }
            bits.push(so);
            assert_eq!(s.pin(2, true), None, "a rising edge never moves SO");
        }
        bits
    }

    #[test]
    fn bits_come_out_msb_first_one_per_falling_clock() {
        let mut s = ShiftOut::new(2, 3, 4, Box::new(Fixed(0b1011_0010, 8)));
        let first = s.pin(3, false);
        let bits = read(&mut s, first, 10);
        assert_eq!(bits, [true, false, true, true, false, false, true, false, false, false], "then held low past the frame");
        assert_eq!(s.pin(3, true), Some(Drive::Release));
    }

    #[test]
    fn cs_restarts_the_frame_and_clocks_without_it_do_nothing() {
        let mut s = ShiftOut::new(2, 3, 4, Box::new(Fixed(0x8001, 16)));
        for level in [true, false, true, false] { assert_eq!(s.pin(2, level), None, "deselected: SO is not driven"); }
        let first = s.pin(3, false);
        assert_eq!(read(&mut s, first, 3), [true, false, false]);
        assert_eq!(s.pin(3, true), Some(Drive::Release));
        assert_eq!(s.pin(3, true), None, "CS already high");
        let first = s.pin(3, false);
        assert_eq!(read(&mut s, first, 16)[..2], [true, false], "the next selection starts at the MSB again");
    }

    /// SCLK high when CS falls, as the Arduino driver leaves it after a read: lowering it before
    /// the first sample must not skip D15.
    #[test]
    fn a_clock_left_high_does_not_skip_the_first_bit() {
        let mut s = ShiftOut::new(2, 3, 4, Box::new(Fixed(0b101, 3)));
        s.pin(2, true);
        assert_eq!(s.pin(3, false), Some(Drive::Level(true)));
        assert_eq!(s.pin(2, false), None, "no rising edge since CS fell");
        let first = Some(Drive::Level(true));
        assert_eq!(read(&mut s, first, 3), [true, false, true]);
    }

    #[test]
    fn other_pins_and_repeated_levels_do_not_advance() {
        let mut s = ShiftOut::new(2, 3, 4, Box::new(Fixed(0b10, 2)));
        assert_eq!(s.pin(3, false), Some(Drive::Level(true)));
        for (pin, level) in [(4, false), (5, true), (5, false), (2, false), (3, false)] { assert_eq!(s.pin(pin, level), None, "pin {pin}"); }
        assert_eq!(s.pin(2, true), None);
        assert_eq!(s.pin(2, false), Some(Drive::Level(false)), "one falling clock, one bit");
        assert!(s.reset(), "selected: the reset releases SO");
        assert!(!s.reset());
        assert_eq!(s.pin(2, true), None, "a reset deselects");
    }
}
