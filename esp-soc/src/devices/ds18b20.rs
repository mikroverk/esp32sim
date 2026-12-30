//! DS18B20 digital thermometer: one externally powered slave on a 1-Wire line.
//!
//! Analog Devices (Maxim) 19-7487 Rev 6. The board reports when the master pulls the line low and
//! lets go (`master`), and applies the slave's own pull (`take_due`). Slots start on the master's
//! falling edge ("1-Wire Signaling", AC Electrical Characteristics):
//! - reset: low for 480 us or more; the slave waits 15 to 60 us and pulls low for 60 to 240 us;
//! - write: the slave samples 15 to 60 us after the edge, so a short low is a 1 and a long one a 0;
//! - read: the slave holds a 0 past the 15 us in which the master samples, and leaves a 1 alone.
//!
//! Bits go least significant first. Convert T takes the longest time the datasheet gives for the
//! resolution, 750 ms at 12 bits: read slots after it read 0 until it is done, then 1, and only then
//! does the scratchpad change. Not modelled: parasite power and alarms (Alarm Search does not find the slave).
use std::collections::VecDeque;

/// The datasheet's 480 us, less a margin: the board may see a software master's edges up to a round of
/// bus cycles late.
const RESET_US: u64 = 475;
/// Within the datasheet's ranges, as measured on one DS18B20 at about 29 C with a C6's RMT.
const PRESENCE_WAIT_US: u64 = 34;
const PRESENCE_US: u64 = 124;
const SAMPLE_US: u64 = 31;
const READ_ZERO_US: u64 = 32;
/// About the time from the end of Convert T until read slots read 0, measured on the same one. The
/// datasheet does not mention it: a master that polls sooner reads 1, as if the conversion were done.
const BUSY_US: u64 = 50;
/// tCONV at 9 bits; each further bit doubles it.
const CONVERT_US: u64 = 93_750;

/// The EEPROM's TH, TL and configuration: +75 and +70 C, 12 bits.
const EEPROM: [u8; 3] = [0x4b, 0x46, 0x7f];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// Deselected or done: waits for a reset.
    Idle,
    RomCommand,
    /// The next bit of the ROM code to compare with the master's.
    Match(u8),
    Search(u8),
    Function,
    /// Convert T was the last command: read slots tell whether it is done.
    Convert,
    /// The next of TH, TL and the configuration.
    WriteScratchpad(usize),
}

pub struct Ds18b20 {
    rom: [u8; 8],
    /// What Convert T measures, in 1/16 C.
    temperature: i16,
    scratchpad: [u8; 8],
    eeprom: [u8; 3],
    phase: Phase,
    /// Answers to the next read slots; past the last one the line reads 1.
    answer: VecDeque<bool>,
    /// The bits of a byte the master is writing, and how many.
    byte: u8,
    bits: u8,
    low_since: Option<u64>,
    /// When the slave pulls the line low and lets go, and whether it has pulled.
    pull: Option<(u64, u64)>,
    pulling: bool,
    /// From when the running conversion shows, when it is done, and what it will have measured.
    conversion: Option<(u64, u64, i16)>,
    conversions: u64,
    cycles_per_us: u64,
}

/// The CRC of the ROM code and the scratchpad: x^8 + x^5 + x^4 + 1, least significant bit first.
fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| (0..8).fold(crc ^ byte, |crc, _| crc >> 1 ^ if crc & 1 != 0 { 0x8c } else { 0 }))
}

impl Ds18b20 {
    /// A slave with this serial number that measures `temperature`, in 1/16 C. Times are in cycles of `clock_hz`.
    pub fn new(serial: u8, temperature: i16, clock_hz: u64) -> Self {
        let mut rom = [0x28, serial, 0, 0, 0, 0, 0, 0];
        rom[7] = crc8(&rom[..7]);
        // At power-up the temperature reads +85 C; bytes 5 to 7 are reserved (Figure 9).
        let scratchpad = [0x50, 0x05, EEPROM[0], EEPROM[1], EEPROM[2], 0xff, 0x0c, 0x10];
        Ds18b20 { rom, temperature, scratchpad, eeprom: EEPROM, phase: Phase::Idle, answer: VecDeque::new(), byte: 0, bits: 0, low_since: None, pull: None, pulling: false, conversion: None, conversions: 0, cycles_per_us: clock_hz / 1_000_000 }
    }
    pub fn temperature(&self) -> i16 { self.temperature }
    /// How many times the master has sent Convert T.
    pub fn conversions(&self) -> u64 { self.conversions }

    /// The master pulls the line low, or lets go of it.
    pub fn master(&mut self, at: u64, low: bool) {
        if let Some((_, _, temperature)) = self.conversion.take_if(|&mut (_, done, _)| done <= at) {
            self.scratchpad[..2].copy_from_slice(&temperature.to_le_bytes());
        }
        if low {
            if self.low_since.is_some() { return; }
            self.low_since = Some(at);
            if self.phase == Phase::Convert && self.conversion.is_some_and(|(busy, ..)| busy <= at) { self.answer = [false].into(); }
            if self.answer.front() == Some(&false) { self.pull(at, READ_ZERO_US); }
            return;
        }
        let Some(since) = self.low_since.take() else { return };
        let low_for = at.saturating_sub(since);
        if low_for >= RESET_US * self.cycles_per_us {
            self.phase = Phase::RomCommand;
            self.answer.clear();
            (self.byte, self.bits) = (0, 0);
            self.pull(at + PRESENCE_WAIT_US * self.cycles_per_us, PRESENCE_US);
        } else if self.answer.pop_front().is_none() {
            self.written(at, low_for < SAMPLE_US * self.cycles_per_us);
        }
    }
    fn pull(&mut self, from: u64, us: u64) { self.pull = Some((from, from + us * self.cycles_per_us)); }
    /// When the slave next pulls the line low or lets go.
    pub fn next_event(&self) -> Option<u64> { self.pull.map(|(from, to)| if self.pulling { to } else { from }) }
    /// That event, once `now` reaches it: its cycle, and whether the slave pulls.
    pub fn take_due(&mut self, now: u64) -> Option<(u64, bool)> {
        let at = self.next_event().filter(|&at| at <= now)?;
        self.pulling = !self.pulling;
        if !self.pulling { self.pull = None; }
        Some((at, self.pulling))
    }

    fn rom_bit(&self, bit: u8) -> bool { self.rom[usize::from(bit / 8)] >> (bit % 8) & 1 != 0 }
    fn send(&mut self, bytes: &[u8]) { self.answer.extend(bytes.iter().flat_map(|byte| (0..8).map(move |bit| byte >> bit & 1 != 0))); }
    /// Search ROM: a bit of the ROM code and its complement, then the master writes the one it follows.
    fn search(&mut self, bit: u8) -> Phase {
        let value = self.rom_bit(bit);
        self.answer.extend([value, !value]);
        Phase::Search(bit)
    }
    fn written(&mut self, at: u64, value: bool) {
        match self.phase {
            Phase::Idle | Phase::Convert => {}
            Phase::Match(bit) | Phase::Search(bit) if value != self.rom_bit(bit) => self.phase = Phase::Idle,
            Phase::Match(63) | Phase::Search(63) => self.phase = Phase::Function,
            Phase::Match(bit) => self.phase = Phase::Match(bit + 1),
            Phase::Search(bit) => self.phase = self.search(bit + 1),
            _ => {
                self.byte |= u8::from(value) << self.bits;
                self.bits += 1;
                if self.bits == 8 {
                    let byte = std::mem::take(&mut self.byte);
                    self.bits = 0;
                    self.phase = self.command(at, byte);
                }
            }
        }
    }
    /// A whole byte: a ROM command, a function command or scratchpad data ("DS18B20 Commands").
    fn command(&mut self, at: u64, byte: u8) -> Phase {
        match (self.phase, byte) {
            (Phase::RomCommand, 0x33) => { let rom = self.rom; self.send(&rom); Phase::Function }
            (Phase::RomCommand, 0x55) => Phase::Match(0),
            (Phase::RomCommand, 0xcc) => Phase::Function,
            (Phase::RomCommand, 0xf0) => self.search(0),
            (Phase::Function, 0x44) => {
                self.conversions += 1;
                // R1 and R0 of the configuration: 9 to 12 bits. The bits below are undefined; they read 0 here.
                let bits = self.scratchpad[4] >> 5 & 3;
                let unused = 3 - bits;
                // A conversion that runs goes on: the sensor measured ignores another Convert T.
                self.conversion.get_or_insert((at + BUSY_US * self.cycles_per_us, at + (CONVERT_US << bits) * self.cycles_per_us, self.temperature >> unused << unused));
                Phase::Convert
            }
            (Phase::Function, 0xbe) => {
                let scratchpad = self.scratchpad;
                self.send(&scratchpad);
                self.send(&[crc8(&scratchpad)]);
                Phase::Idle
            }
            (Phase::Function, 0x4e) => Phase::WriteScratchpad(0),
            // Only R1 and R0 of the configuration can be written (Figure 10).
            (Phase::WriteScratchpad(2), _) => { self.scratchpad[4] = byte & 0x60 | 0x1f; Phase::Idle }
            (Phase::WriteScratchpad(n), _) => { self.scratchpad[2 + n] = byte; Phase::WriteScratchpad(n + 1) }
            (Phase::Function, 0x48) => { self.eeprom.copy_from_slice(&self.scratchpad[2..5]); Phase::Idle }
            (Phase::Function, 0xb8) => { self.scratchpad[2..5].copy_from_slice(&self.eeprom); Phase::Idle }
            // Read Power Supply (0xb4) does not need an answer: with external power the slot reads 1.
            _ => Phase::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A master with the slot times of PaulStoffregen's OneWire 2.3.8; one cycle is 1 us.
    struct Master { slave: Ds18b20, now: u64, pulled: bool }
    impl Master {
        fn new(temperature: i16) -> Self { Master { slave: Ds18b20::new(7, temperature, 1_000_000), now: 0, pulled: false } }
        fn wait(&mut self, us: u64) {
            self.now += us;
            while let Some((_, low)) = self.slave.take_due(self.now) { self.pulled = low; }
        }
        fn low(&mut self, us: u64) { self.slave.master(self.now, true); self.wait(us); self.slave.master(self.now, false); }
        fn reset(&mut self) -> bool { self.low(480); self.wait(70); let present = self.pulled; self.wait(410); present }
        fn write_bit(&mut self, bit: bool) { let low = if bit { 10 } else { 65 }; self.low(low); self.wait(70 - low); }
        fn write(&mut self, bytes: &[u8]) { for byte in bytes { for bit in 0..8 { self.write_bit(byte >> bit & 1 != 0); } } }
        fn read_bit(&mut self) -> bool { self.low(3); self.wait(10); let bit = !self.pulled; self.wait(53); bit }
        fn read<const N: usize>(&mut self) -> [u8; N] { std::array::from_fn(|_| (0..8).fold(0, |byte, bit| byte | u8::from(self.read_bit()) << bit)) }
        fn command(&mut self, bytes: &[u8]) { assert!(self.reset(), "presence"); self.write(&[0xcc]); self.write(bytes); }
        fn temperature(&mut self) -> i16 {
            self.command(&[0x44]);
            self.wait(100);
            while !self.read_bit() { self.wait(1000); }
            self.command(&[0xbe]);
            let data: [u8; 9] = self.read();
            assert_eq!(crc8(&data[..8]), data[8]);
            i16::from_le_bytes([data[0], data[1]])
        }
    }

    #[test]
    fn the_crc_is_the_datasheets() {
        // The ROM code of Maxim application note 27's example.
        assert_eq!(crc8(&[0x02, 0x1c, 0xb8, 0x01, 0x00, 0x00, 0x00]), 0xa2);
    }
    #[test]
    fn a_reading_follows_convert_t() {
        let mut m = Master::new(-162);
        m.command(&[0xbe]);
        assert_eq!(m.read(), [0x50, 0x05, 0x4b, 0x46, 0x7f, 0xff, 0x0c, 0x10, 0x1c], "+85 C at power-up");
        assert_eq!(m.temperature(), -162);
    }
    #[test]
    fn a_conversion_takes_its_time() {
        let mut m = Master::new(400);
        m.command(&[0x44]);
        m.wait(700_000);
        assert!(!m.read_bit(), "12 bits: 750 ms");
        m.command(&[0xbe]);
        assert_eq!(m.read(), [0x50, 0x05], "the scratchpad keeps the last value until then");
        assert_eq!(m.temperature(), 400);
        m.command(&[0x4e, 0, 0, 0x1f]);
        m.command(&[0x44]);
        m.wait(94_000);
        assert!(m.read_bit(), "9 bits: 93.75 ms");
    }
    #[test]
    fn a_conversion_shows_after_a_moment() {
        let mut m = Master::new(400);
        m.command(&[0x44]);
        assert!(m.read_bit(), "5 us after the command");
        assert!(!m.read_bit(), "75 us after it");
    }
    #[test]
    fn a_second_convert_t_does_not_restart_the_conversion() {
        let mut m = Master::new(400);
        m.command(&[0x44]);
        m.wait(400_000);
        m.command(&[0x44]);
        m.wait(100);
        assert!(!m.read_bit());
        m.wait(350_000);
        assert!(m.read_bit(), "750 ms after the first one");
    }
    #[test]
    fn the_configuration_sets_the_resolution() {
        let mut m = Master::new(0x15f);
        m.command(&[0x4e, 1, 2, 0x1f]);
        assert_eq!(m.temperature(), 0x158, "9 bits: half degrees");
        m.command(&[0xb8]);
        assert_eq!(m.temperature(), 0x15f, "12 bits, recalled from the EEPROM");
    }
    #[test]
    fn copy_scratchpad_keeps_what_was_written() {
        let mut m = Master::new(0);
        m.command(&[0x4e, 1, 2, 0]);
        m.command(&[0x48]);
        m.command(&[0x4e, 3, 4, 0xff]);
        m.command(&[0xb8]);
        m.command(&[0xbe]);
        assert_eq!(m.read::<5>()[2..], [1, 2, 0x1f], "only R1 and R0 of the configuration were written");
    }
    #[test]
    fn read_rom_sends_the_rom_code() {
        let mut m = Master::new(0);
        assert!(m.reset());
        m.write(&[0x33]);
        assert_eq!(m.read(), m.slave.rom);
    }
    #[test]
    fn a_reset_drops_half_a_byte() {
        let mut m = Master::new(0);
        m.reset();
        for bit in [true, false, true] { m.write_bit(bit); }
        assert_eq!(m.temperature(), 0);
    }
    #[test]
    fn a_search_finds_the_rom_code_that_match_rom_selects() {
        let mut m = Master::new(400);
        assert!(m.reset());
        m.write(&[0xf0]);
        let mut rom = [0u8; 8];
        for bit in 0..64 {
            let (value, complement) = (m.read_bit(), m.read_bit());
            assert_ne!(value, complement, "one slave");
            m.write_bit(value);
            rom[bit / 8] |= u8::from(value) << (bit % 8);
        }
        assert_eq!((rom[0], crc8(&rom[..7])), (0x28, rom[7]));
        let mut selected = |rom: &[u8]| { m.reset(); m.write(&[0x55]); m.write(rom); m.write(&[0xbe]); m.read() != [0xff; 9] };
        assert!(selected(&rom));
        rom[3] ^= 1;
        assert!(!selected(&rom), "another slave's ROM code");
    }
    #[test]
    fn a_reset_ends_an_answer() {
        let mut m = Master::new(0);
        m.command(&[0xbe]);
        assert!(!m.read_bit());
        assert_eq!(m.temperature(), 0);
    }
    #[test]
    fn a_deselected_slave_is_silent() {
        let mut m = Master::new(0);
        m.write(&[0xcc, 0xbe]);
        assert_eq!(m.read(), [0xff; 2], "no reset came first");
        assert_eq!(m.slave.next_event(), None);
    }
}
