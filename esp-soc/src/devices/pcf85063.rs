//! NXP PCF85063A real-time clock on I2C (0x51), from the product data sheet Rev. 7 (30 March 2018).
//! Sections and tables are cited as Rev. 7 numbers them. From Rev. 7.1 on, NXP numbers each one
//! lower (§8.2.1 is §7.2.1, Table 8 is Table 7). Its revision history shows that 7.1 to 7.3
//! (14 July 2026) change nothing this model uses.
//!
//! 18 registers behind a 5-bit address pointer that steps after every data byte and wraps from 11h
//! to 00h (§8.1, §9.5.2). Bits Table 5 marks as not implemented read 0.
//! - Control_1 00h (§8.2.1): STOP freezes the time and resets the divider, so that the first
//!   increment comes 0.507813 s after its release (§8.2.1.2, Table 7; the part takes up to 122 us
//!   longer). 58h is the software reset: every register goes to its Table 8 value, the time to
//!   2000-01-01 00:00:00, a Saturday, with OS set, and the pointer to 00h (§8.2.1.3). SR reads 0.
//!   12_24 selects how Hours is coded (Table 22). EXT_TEST, CIE and CAP_SEL are kept and do nothing.
//! - Control_2 01h (§8.2.2): AIE, MI, HMI and COF are kept. AF and TF can only be cleared (a write
//!   ANDs them), and nothing here sets them.
//! - Offset 02h and RAM_byte 03h are kept (§8.2.3, §8.2.4). The offset does not change the rate.
//! - Seconds to Years 04h–0Ah (§8.3) in BCD, with OS in bit 7 of Seconds: set at power-on, cleared
//!   or set by a write. February has 29 days in every year divisible by 4, 00 included (Table 23).
//!   Weekdays is a counter of its own, 0 to 6, that steps with the day (Table 25).
//! - The alarm registers 0Bh–0Fh and the timer registers 10h–11h (§8.5, §8.6) are kept.
//!
//! The counters are frozen during an access (§8.4): a read returns the registers of the moment of
//! its START. The time registers written in one access take effect together when it ends, at the
//! STOP or the next START. Only STOP resets the divider, so a write keeps the phase of the
//! seconds, and an increment due during the access comes right after it.
//!
//! Time is the board's cycle counter, never the host's clock: the same run reads the same time.
//! A host that wants a set clock, as a board that kept its battery has, calls `set_epoch`
//! (`--rtc-epoch` on the command line).
//!
//! Not modelled: the alarm, the countdown timer, the minute and half minute interrupts, INT,
//! CLKOUT, the offset correction, the external clock test mode and the time the oscillator takes
//! to start (§8.3.1.1): the time counts from power-on.
//!
//! Where the data sheet is silent, the model does this:
//! - A write of the time registers with a value that is not BCD or not a date changes nothing.
//! - A change of 12_24 keeps the hour and shows it in the new coding.
//! - After power-on and after a software reset the first increment is one second away.
//! - Addresses 12h–1Fh hold nothing: they read 0 and the pointer goes on from 1Fh to 00h.
//! - After 2099 the calendar starts over at 2000, and the weekday counts on.
use std::sync::{Arc, Mutex, atomic::Ordering::Relaxed};
use esp_periph::i2c::I2cDevice;
use super::imu_motion::ImuMotion;

/// The PCF85063A's only address (§9.5.1).
pub const PCF85063_ADDRESS: u8 = 0x51;
/// 2000-01-01T00:00:00Z as a Unix timestamp: where the calendar starts (Table 8).
const EPOCH: u64 = 946_684_800;
/// Seconds in 2000 through 2099, a century with 25 leap years.
const SPAN: u64 = 36_525 * 86_400;
/// The bits each register has (Table 5). SR, bit 4 of Control_1, reads 0.
const BITS: [u8; 18] = [0xa7, 0xff, 0xff, 0xff, 0xff, 0x7f, 0x3f, 0x3f, 0x07, 0x1f, 0xff, 0xff, 0xff, 0xbf, 0xbf, 0x87, 0xff, 0x1f];

fn bcd(n: u64) -> u8 { (n / 10 * 16 + n % 10) as u8 }
fn decimal(v: u8) -> Option<u64> { (v >> 4 < 10 && v & 15 < 10).then_some(u64::from(v >> 4) * 10 + u64::from(v & 15)) }
fn days_in(year: u64, month: u64) -> u64 { [31, if year.is_multiple_of(4) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month as usize - 1] }
/// (year, month, day) of a day of the century, year 0 being 2000.
fn date(days: u64) -> (u64, u64, u64) {
    // Four years are 1461 days, the leap year first.
    let (rest, mut month) = (days % 1461, 1);
    let (year, mut day) = if rest < 366 { (0, rest) } else { (1 + (rest - 366) / 365, (rest - 366) % 365) };
    let year = days / 1461 * 4 + year;
    while day >= days_in(year, month) { day -= days_in(year, month); month += 1; }
    (year, month, day + 1)
}
/// Seconds into the century of the registers 04h–0Ah, or None for a value that is not BCD or not
/// a time and date.
fn seconds_of(r: &[u8; 7], mode12: bool) -> Option<u64> {
    let (sec, min, day, month, year) = (decimal(r[0] & 0x7f)?, decimal(r[1])?, decimal(r[3])?, decimal(r[5])?, decimal(r[6])?);
    let hour = if mode12 { decimal(r[2] & 0x1f).filter(|h| (1..=12).contains(h))? % 12 + if r[2] & 0x20 != 0 { 12 } else { 0 } } else { decimal(r[2])? };
    if sec > 59 || min > 59 || hour > 23 || r[4] > 6 || !(1..=12).contains(&month) || day == 0 || day > days_in(year, month) { return None; }
    let days = year * 365 + year.div_ceil(4) + (1..month).map(|m| days_in(year, m)).sum::<u64>() + day - 1;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// What the chip holds while it has power. The board keeps it and hands a [`Pcf85063`] to the bus
/// at every attach, so the clock runs on through a reset of the SoC, as the part does.
pub struct Pcf85063State {
    /// The registers as written, without the time: 04h holds OS alone and 05h–0Ah nothing.
    regs: [u8; 18],
    /// Seconds into the century when the time was last set, stopped or reset.
    base: u64,
    /// Board cycle of the first increment after that.
    next_tick: u64,
    /// The weekday 2000-01-01 has as the weekday counter now stands.
    weekday0: u8,
    clock: Arc<ImuMotion>,
    hz: u64,
}
/// The chip as its board and its bus device share it.
pub type Pcf85063Shared = Arc<Mutex<Pcf85063State>>;

impl Pcf85063State {
    /// A chip powered on at the clock's current cycle. `clock.cycle` counts `hz` to a second.
    pub fn new(clock: Arc<ImuMotion>, hz: u64) -> Self {
        let mut chip = Self { regs: [0; 18], base: 0, next_tick: 0, weekday0: 6, clock, hz: hz.max(1) };
        chip.reset();
        chip
    }
    pub fn shared(clock: Arc<ImuMotion>, hz: u64) -> Pcf85063Shared { Arc::new(Mutex::new(Self::new(clock, hz))) }

    fn now(&self) -> u64 { self.clock.cycle.load(Relaxed) }
    fn stopped(&self) -> bool { self.regs[0] & 0x20 != 0 }
    /// Table 8. The first increment is a second away.
    fn reset(&mut self) {
        self.regs = [0; 18];
        self.regs[4] = 0x80;
        self.regs[0x0b..0x10].fill(0x80);
        self.regs[0x11] = 0x18;
        (self.base, self.weekday0, self.next_tick) = (0, 6, self.now().saturating_add(self.hz));
    }
    /// Seconds counted since 2000-01-01 at `cycle`. Not wrapped at the century: the weekday runs on.
    fn count(&self, cycle: u64) -> u128 {
        let ticks = if self.stopped() || cycle < self.next_tick { 0 } else { 1 + u128::from((cycle - self.next_tick) / self.hz) };
        u128::from(self.base) + ticks
    }
    fn weekday(&self, count: u128) -> u8 { ((count / 86_400 + u128::from(self.weekday0)) % 7) as u8 }
    /// Set the time, with the weekday its first day has.
    fn set(&mut self, seconds: u64, weekday: u64) {
        (self.base, self.weekday0) = (seconds, ((weekday + 7 - seconds / 86_400 % 7) % 7) as u8);
    }
    /// Set the clock to a UTC Unix timestamp in 2000 through 2099 and clear OS, as a chip that was
    /// set earlier and has kept its supply. The next increment is a second away. Returns false,
    /// changing nothing, outside that range.
    pub fn set_epoch(&mut self, seconds: u64) -> bool {
        if !(EPOCH..EPOCH + SPAN).contains(&seconds) { return false; }
        // 2000-01-01 was a Saturday, 6 in Table 25.
        (self.base, self.weekday0, self.next_tick) = (seconds - EPOCH, 6, self.now().saturating_add(self.hz));
        self.regs[4] = 0;
        true
    }
    /// All 18 registers as a read at `cycle` returns them.
    fn registers(&self, cycle: u64) -> [u8; 18] {
        let count = self.count(cycle);
        let seconds = (count % u128::from(SPAN)) as u64;
        let ((year, month, day), hour) = (date(seconds / 86_400), seconds / 3600 % 24);
        let hours = if self.regs[0] & 2 == 0 { bcd(hour) } else { bcd((hour + 11) % 12 + 1) | if hour >= 12 { 0x20 } else { 0 } };
        let mut regs = self.regs;
        regs[4..11].copy_from_slice(&[self.regs[4] | bcd(seconds % 60), bcd(seconds / 60 % 60), hours, bcd(day), self.weekday(count), bcd(month), bcd(year)]);
        regs
    }
    /// The registers 04h–0Ah of a write access that began at cycle `access`.
    fn set_time(&mut self, r: &[u8; 7], access: u64) {
        let Some(seconds) = seconds_of(r, self.regs[0] & 2 != 0) else { return };
        // The divider kept running: the next increment is the first one due after the access began.
        if !self.stopped() && access >= self.next_tick {
            self.next_tick = self.next_tick.saturating_add(((access - self.next_tick) / self.hz).saturating_add(1).saturating_mul(self.hz));
        }
        self.set(seconds, u64::from(r[4]));
        self.regs[4] = r[0] & 0x80;
    }
    /// A data byte for a register other than 04h–0Ah. Returns true for the software reset.
    fn write_register(&mut self, reg: usize, v: u8) -> bool {
        let cycle = self.now();
        match reg {
            0 if v == 0x58 => { self.reset(); return true; }
            0 => {
                match (self.stopped(), v & 0x20 != 0) {
                    (false, true) => {
                        let count = self.count(cycle);
                        self.set((count % u128::from(SPAN)) as u64, u64::from(self.weekday(count)));
                    }
                    // Table 7: F2 to F14 start from 0 and the increment is the rise of F14, 65/128 s on.
                    (true, false) => self.next_tick = cycle.saturating_add((u128::from(self.hz) * 65 / 128) as u64),
                    _ => (),
                }
                self.regs[0] = v & BITS[0];
            }
            1 => self.regs[1] = (v & 0xb7) | (self.regs[1] & v & 0x48),
            2 | 3 | 0x0b..=0x11 => self.regs[reg] = v & BITS[reg],
            _ => (),
        }
        false
    }
}

/// The chip on the bus: the address pointer and the access in progress.
pub struct Pcf85063 { chip: Pcf85063Shared, ptr: u8, first: bool, access: u64, time: Option<[u8; 7]>, out: [u8; 18] }
impl Pcf85063 {
    pub fn new(chip: Pcf85063Shared) -> Self { Self { chip, ptr: 0, first: true, access: 0, time: None, out: [0; 18] } }
    fn step(&mut self) { self.ptr = if self.ptr == 0x11 { 0 } else { (self.ptr + 1) & 0x1f }; }
    fn end_access(&mut self) {
        if let Some(time) = self.time.take() { self.chip.lock().expect("PCF85063A state mutex poisoned").set_time(&time, self.access); }
    }
}
impl I2cDevice for Pcf85063 {
    fn start(&mut self, read: bool) -> bool {
        self.end_access();
        let chip = self.chip.lock().expect("PCF85063A state mutex poisoned");
        self.access = chip.now();
        if read { self.out = chip.registers(self.access); } else { self.first = true; }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        if self.first { (self.ptr, self.first) = (b & 0x1f, false); return true; }
        let (reg, mut chip) = (usize::from(self.ptr), self.chip.lock().expect("PCF85063A state mutex poisoned"));
        if (4..=0x0a).contains(&reg) {
            let time = self.time.get_or_insert_with(|| chip.registers(self.access)[4..11].try_into().expect("seven time registers"));
            time[reg - 4] = b & BITS[reg];
        } else if chip.write_register(reg, b) {
            // §8.2.1.3: the reset takes the time with it. The pointer stays at 00h: the reset was
            // written there, and returning here skips the step.
            self.time = None;
            return true;
        }
        drop(chip);
        self.step();
        true
    }
    fn read(&mut self) -> u8 { let v = self.out.get(usize::from(self.ptr)).copied().unwrap_or(0); self.step(); v }
    fn stop(&mut self) { self.end_access(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Table 8.
    const RESET: [u8; 18] = [0, 0, 0, 0, 0x80, 0, 0, 1, 6, 1, 0, 0x80, 0x80, 0x80, 0x80, 0x80, 0, 0x18];

    fn chip(hz: u64) -> (Arc<ImuMotion>, Pcf85063Shared, Pcf85063) {
        let clock: Arc<ImuMotion> = Default::default();
        let chip = Pcf85063State::shared(clock.clone(), hz);
        (clock, chip.clone(), Pcf85063::new(chip))
    }
    fn write(d: &mut Pcf85063, reg: u8, values: &[u8]) {
        assert!(d.start(false)); assert!(d.write(reg));
        for &v in values { assert!(d.write(v)); }
        d.stop();
    }
    /// The register address in a write of its own, then the read, as the data sheet recommends (§8.4).
    fn read(d: &mut Pcf85063, reg: u8, n: usize) -> Vec<u8> {
        write(d, reg, &[]);
        assert!(d.start(true));
        let bytes = (0..n).map(|_| d.read()).collect();
        d.stop();
        bytes
    }
    /// Set the time at `clock` cycle `at`, step to `then` and read it.
    fn set_then_read(clock: &ImuMotion, d: &mut Pcf85063, at: u64, time: [u8; 7], then: u64) -> Vec<u8> {
        clock.cycle.store(at, Relaxed);
        write(d, 4, &time);
        assert_eq!(read(d, 4, 7), time, "the time as set");
        clock.cycle.store(then, Relaxed);
        read(d, 4, 7)
    }

    #[test]
    fn power_on_is_table_8_and_the_first_second_takes_a_second() {
        let (clock, _, mut d) = chip(1000);
        assert_eq!(read(&mut d, 0, 18), RESET);
        clock.cycle.store(999, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x80]);
        clock.cycle.store(1000, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x81], "OS stays set while the time counts");
        clock.cycle.store(86_400_000, Relaxed);
        assert_eq!(read(&mut d, 4, 7), [0x80, 0, 0, 2, 0, 1, 0], "Sunday 2000-01-02");
    }

    #[test]
    fn software_reset_restores_every_register_the_time_and_the_pointer() {
        let (clock, _, mut d) = chip(1000);
        write(&mut d, 0, &[0x07, 0xb7, 0x55, 0xa5, 0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(read(&mut d, 0, 18), [0x07, 0xb7, 0x55, 0xa5, 0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24, 1, 2, 3, 4, 5, 6, 7],
            "58h in Seconds is 58 seconds, not a reset");
        clock.cycle.store(5500, Relaxed);
        // After the reset the pointer is back at 00h: the next byte is for Control_1 (CAP_SEL).
        write(&mut d, 0, &[0x58, 0x01]);
        let mut after = RESET;
        after[0] = 0x01;
        assert_eq!(read(&mut d, 0, 18), after);
        clock.cycle.store(6499, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x80]);
        clock.cycle.store(6500, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x81], "the divider restarted at the reset");
        // Any other value with SR set is not a reset, and SR reads 0.
        write(&mut d, 3, &[0x77]);
        write(&mut d, 0, &[0x10]);
        assert_eq!(read(&mut d, 0, 4), [0, 0, 0, 0x77]);
    }

    #[test]
    fn the_calendar_carries_in_bcd_with_a_leap_day_every_fourth_year() {
        let (clock, _, mut d) = chip(1000);
        let mut at = 0;
        // (set, seconds later, read): Seconds, Minutes, Hours, Days, Weekdays, Months, Years.
        for (set, seconds, expect) in [
            ([0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24], 3, [0x01, 0x00, 0x00, 0x29, 4, 0x02, 0x24]),      // 2024 has a 29 February
            ([0x58, 0x59, 0x23, 0x28, 3, 0x02, 0x24], 86_403, [0x01, 0x00, 0x00, 0x01, 5, 0x03, 0x24]),
            ([0x59, 0x59, 0x23, 0x28, 2, 0x02, 0x23], 1, [0x00, 0x00, 0x00, 0x01, 3, 0x03, 0x23]),      // 2023 has none
            ([0x59, 0x59, 0x23, 0x28, 1, 0x02, 0x00], 1, [0x00, 0x00, 0x00, 0x29, 2, 0x02, 0x00]),      // year 00 has one
            ([0x08, 0x09, 0x09, 0x09, 6, 0x09, 0x09], 2, [0x10, 0x09, 0x09, 0x09, 6, 0x09, 0x09]),      // units carry at 10, not 16
            ([0x59, 0x09, 0x09, 0x09, 6, 0x09, 0x09], 1, [0x00, 0x10, 0x09, 0x09, 6, 0x09, 0x09]),
            ([0x59, 0x59, 0x09, 0x09, 6, 0x09, 0x09], 1, [0x00, 0x00, 0x10, 0x09, 6, 0x09, 0x09]),
            ([0x59, 0x59, 0x19, 0x09, 6, 0x09, 0x09], 1, [0x00, 0x00, 0x20, 0x09, 6, 0x09, 0x09]),
            ([0x59, 0x59, 0x23, 0x09, 6, 0x09, 0x09], 1, [0x00, 0x00, 0x00, 0x10, 0, 0x09, 0x09]),      // Saturday to Sunday
            ([0x59, 0x59, 0x23, 0x30, 2, 0x09, 0x09], 1, [0x00, 0x00, 0x00, 0x01, 3, 0x10, 0x09]),
            ([0x59, 0x59, 0x23, 0x31, 3, 0x12, 0x25], 1, [0x00, 0x00, 0x00, 0x01, 4, 0x01, 0x26]),
            ([0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99], 1, [0x00, 0x00, 0x00, 0x01, 5, 0x01, 0x00]),      // 2099 to 2000, the weekday runs on
            ([0x00, 0x00, 0x00, 0x01, 6, 0x01, 0x00], 36_525 * 86_400 - 1, [0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]),
        ] {
            assert_eq!(set_then_read(&clock, &mut d, at, set, at + seconds * 1000), expect, "{set:02x?} + {seconds} s");
            at += seconds * 1000;
        }
    }

    #[test]
    fn a_write_keeps_the_phase_of_the_seconds_and_an_increment_due_in_the_access_follows_it() {
        let (clock, _, mut d) = chip(1000);
        // Power-on at cycle 0: the seconds turn at every multiple of 1000.
        assert_eq!(set_then_read(&clock, &mut d, 2600, [0x10, 0, 0, 1, 6, 1, 0], 2999)[0], 0x10);
        clock.cycle.store(3000, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x11], "400 cycles after the write, where the divider was");
        // The second turns at 4000, during the write: the time written is counted on by it (§8.4).
        clock.cycle.store(3900, Relaxed);
        assert!(d.start(false));
        for b in [4, 0x30, 0x45] { assert!(d.write(b)); }
        clock.cycle.store(4100, Relaxed);
        d.stop();
        assert_eq!(read(&mut d, 4, 2), [0x31, 0x45]);
        // A read is of the moment of its START, also when the second turns before the last byte.
        clock.cycle.store(4999, Relaxed);
        write(&mut d, 4, &[]);
        assert!(d.start(true));
        clock.cycle.store(5000, Relaxed);
        assert_eq!([d.read(), d.read()], [0x31, 0x45]);
        d.stop();
        assert_eq!(read(&mut d, 4, 1), [0x32]);
        // Written fields take effect together at the end of the access, the others keep their value.
        write(&mut d, 7, &[0x29, 4, 0x02, 0x24]);
        assert_eq!(read(&mut d, 4, 7), [0x32, 0x45, 0, 0x29, 4, 0x02, 0x24]);
        // February has no 31st, but by the end of the access it is March.
        write(&mut d, 7, &[0x31, 0, 0x03]);
        assert_eq!(read(&mut d, 4, 7), [0x32, 0x45, 0, 0x31, 0, 0x03, 0x24]);
        // A repeated START ends a write access as a STOP does.
        assert!(d.start(false));
        for b in [5, 0x07] { assert!(d.write(b)); }
        assert!(d.start(true));
        assert_eq!(d.read(), 0x00, "the pointer is at Hours");
        d.stop();
        assert_eq!(read(&mut d, 5, 1), [0x07]);
    }

    #[test]
    fn stop_freezes_the_time_and_the_first_second_after_it_is_0_507813_s() {
        let (clock, _, mut d) = chip(1_000_000);
        // Wednesday 2024-02-28 12:00:00, then 13 hours.
        assert_eq!(set_then_read(&clock, &mut d, 0, [0, 0, 0x12, 0x28, 3, 0x02, 0x24], 13 * 3_600_000_000), [0, 0, 0x01, 0x29, 4, 0x02, 0x24]);
        write(&mut d, 0, &[0x20]);
        assert_eq!(read(&mut d, 0, 1), [0x20]);
        assert_eq!(read(&mut d, 4, 7), [0, 0, 0x01, 0x29, 4, 0x02, 0x24], "stopping moves neither the date nor the weekday");
        clock.cycle.store(20 * 3_600_000_000, Relaxed);
        assert_eq!(read(&mut d, 4, 7), [0, 0, 0x01, 0x29, 4, 0x02, 0x24], "stopped for 7 hours");
        // The time is set while stopped and starts from there.
        write(&mut d, 4, &[0x00, 0x00, 0x08, 0x01, 5, 0x03, 0x24]);
        clock.cycle.store(21 * 3_600_000_000, Relaxed);
        assert_eq!(read(&mut d, 4, 7), [0, 0, 0x08, 0x01, 5, 0x03, 0x24]);
        clock.cycle.store(21 * 3_600_000_000 + 250_000, Relaxed);
        write(&mut d, 0, &[0x00]);
        let released = 21 * 3_600_000_000 + 250_000;
        for (after, seconds) in [(0, 0x00), (507_811, 0x00), (507_812, 0x01), (1_507_811, 0x01), (1_507_812, 0x02)] {
            clock.cycle.store(released + after, Relaxed);
            assert_eq!(read(&mut d, 4, 3), [seconds, 0, 0x08], "{after} us after STOP was released");
        }
        // Writing STOP again while stopped, or 0 while running, restarts nothing.
        write(&mut d, 0, &[0x00]);
        assert_eq!(read(&mut d, 4, 1), [0x02]);
        clock.cycle.store(released + 2_507_812, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x03]);
    }

    #[test]
    fn hours_are_coded_as_12_24_selects() {
        let (_, _, mut d) = chip(1000);
        // (Hours in 24-hour mode, Hours in 12-hour mode with AMPM in bit 5)
        for (h24, h12) in [(0x00, 0x12), (0x01, 0x01), (0x11, 0x11), (0x12, 0x32), (0x13, 0x21), (0x19, 0x27), (0x23, 0x31)] {
            write(&mut d, 0, &[0x00]);
            write(&mut d, 6, &[h24]);
            write(&mut d, 0, &[0x02]);
            assert_eq!(read(&mut d, 6, 1), [h12], "{h24:02x} h in 12-hour mode");
            write(&mut d, 6, &[0x12]);  // 12 AM
            write(&mut d, 6, &[h12]);
            write(&mut d, 0, &[0x00]);
            assert_eq!(read(&mut d, 6, 1), [h24], "{h12:02x} written in 12-hour mode");
        }
        // 0 and 13 are not hours of a 12-hour clock.
        write(&mut d, 0, &[0x02]);
        for hours in [0x00, 0x13, 0x20, 0x33] {
            write(&mut d, 6, &[hours]);
            assert_eq!(read(&mut d, 6, 1), [0x31], "{hours:02x} is refused");
        }
    }

    #[test]
    fn a_time_that_is_not_bcd_or_not_a_date_changes_nothing() {
        let (_, _, mut d) = chip(1000);
        let good = [0x30, 0x15, 0x08, 0x29, 4, 0x02, 0x24];
        write(&mut d, 4, &good);
        // The last one, 23 in Years, would make it 29 February 2023.
        for (reg, value) in [(4, 0x60), (4, 0x0a), (5, 0x60), (5, 0x1f), (6, 0x24), (6, 0x1a), (7, 0x00), (7, 0x30), (7, 0x2a), (8, 7), (9, 0x00), (9, 0x13), (9, 0x0a), (10, 0xa0), (10, 0x0f), (10, 0x23)] {
            write(&mut d, reg, &[value]);
            assert_eq!(read(&mut d, 4, 7), good, "{value:#04x} in register {reg:#04x}");
        }
        // With the 28th in the same access, 2023 is taken.
        write(&mut d, 7, &[0x28, 2, 0x02, 0x23]);
        assert_eq!(read(&mut d, 4, 7), [0x30, 0x15, 0x08, 0x28, 2, 0x02, 0x23]);
        // The bits Table 5 does not implement are not part of the value.
        write(&mut d, 4, &[0x31, 0x96, 0xc9, 0xc1, 0xfd, 0xe3, 0x25]);
        assert_eq!(read(&mut d, 4, 7), [0x31, 0x16, 0x09, 0x01, 5, 0x03, 0x25]);
    }

    #[test]
    fn os_is_set_until_a_write_clears_it() {
        let (clock, _, mut d) = chip(1000);
        clock.cycle.store(5000, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x85]);
        // SensorLib's setDateTime writes Seconds with bit 7 clear.
        write(&mut d, 4, &[0x41, 0x09, 0x11, 0x24, 2, 0x09, 0x24]);
        assert_eq!(read(&mut d, 4, 1), [0x41]);
        write(&mut d, 4, &[0xc1]);
        assert_eq!(read(&mut d, 4, 1), [0xc1], "a written 1 is kept");
        // A refused time leaves the flag as well.
        write(&mut d, 4, &[0x41, 0x60]);
        assert_eq!(read(&mut d, 4, 2), [0xc1, 0x09]);
    }

    #[test]
    fn control_alarm_and_timer_registers_keep_the_bits_they_have() {
        let (_, _, mut d) = chip(1000);
        write(&mut d, 0, &[0x87, 0xff, 0xff, 0xff]);    // without STOP, and not 58h
        write(&mut d, 0x0b, &[0xff; 7]);
        assert_eq!(read(&mut d, 0, 4), [0x87, 0xb7, 0xff, 0xff], "SR and bits 6 and 3 of Control_1 read 0; AF and TF cannot be set");
        assert_eq!(read(&mut d, 0x0b, 7), [0xff, 0xff, 0xbf, 0xbf, 0x87, 0xff, 0x1f]);
        // SensorLib's setAlarm(hour 7, minute 30) and enableAlarm: the values read back.
        write(&mut d, 0x0b, &[0x80, 0x30, 0x07, 0x80]);
        write(&mut d, 1, &[0x80]);
        assert_eq!(read(&mut d, 0x0b, 5), [0x80, 0x30, 0x07, 0x80, 0x87]);
        assert_eq!(read(&mut d, 1, 1), [0x80]);
    }

    #[test]
    fn the_pointer_is_5_bits_and_wraps_from_11h_to_00h() {
        let (_, _, mut d) = chip(1000);
        write(&mut d, 0x10, &[0x42, 0x07, 0x01, 0x05]);
        assert_eq!(read(&mut d, 0x10, 4), [0x42, 0x07, 0x01, 0x05], "Timer_value, Timer_mode, Control_1, Control_2");
        write(&mut d, 0xe3, &[0xa5]);
        assert_eq!(read(&mut d, 0x03, 1), [0xa5], "the upper 3 bits of the register address are not used");
        assert_eq!(read(&mut d, 0x12, 3), [0, 0, 0], "nothing at 12h to 14h");
        write(&mut d, 0x12, &[0xff, 0xff]);
        assert_eq!(read(&mut d, 0x1e, 3), [0, 0, 0x01], "1Eh, 1Fh, then Control_1");
        // A read without a register address goes on where the pointer is.
        assert!(d.start(true));
        assert_eq!([d.read(), d.read()], [0x05, 0x00], "Control_2, Offset");
        d.stop();
    }

    #[test]
    fn the_state_outlives_the_bus_device_and_a_host_can_set_the_clock() {
        let (clock, state, mut d) = chip(1000);
        write(&mut d, 3, &[0x5a, 0x00, 0x30, 0x10, 0x24, 2, 0x09, 0x24]);
        clock.cycle.store(5000, Relaxed);
        // The SoC was reset: the board attaches a new device to the chip that kept running.
        let mut d = Pcf85063::new(state.clone());
        assert_eq!(read(&mut d, 3, 8), [0x5a, 0x05, 0x30, 0x10, 0x24, 2, 0x09, 0x24]);
        // Monday 2024-01-01 00:00:00 UTC. The next second is a second after the call.
        clock.cycle.store(5400, Relaxed);
        assert!(state.lock().unwrap().set_epoch(1_704_067_200));
        assert_eq!(read(&mut d, 3, 8), [0x5a, 0, 0, 0, 1, 1, 1, 0x24]);
        clock.cycle.store(6399, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x00]);
        clock.cycle.store(6400, Relaxed);
        assert_eq!(read(&mut d, 4, 1), [0x01]);
        // Outside 2000 to 2099 nothing changes; the last second of 2099 is a Thursday.
        for seconds in [0, EPOCH - 1, EPOCH + SPAN, u64::MAX] { assert!(!state.lock().unwrap().set_epoch(seconds)); }
        assert_eq!(read(&mut d, 4, 7), [0x01, 0, 0, 1, 1, 1, 0x24]);
        assert!(state.lock().unwrap().set_epoch(EPOCH + SPAN - 1));
        assert_eq!(read(&mut d, 4, 7), [0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]);
        // OS set again by the guest is cleared by the host's set.
        write(&mut d, 4, &[0x80]);
        assert!(state.lock().unwrap().set_epoch(EPOCH));
        assert_eq!(read(&mut d, 4, 7), [0, 0, 0, 1, 6, 1, 0]);
    }

    #[test]
    fn no_clock_rate_or_jump_overflows() {
        for hz in [0, 1, 1000, 240_000_000, u64::MAX] {
            let (clock, state, mut d) = chip(hz);
            for cycle in [0, 1, u64::MAX / 2, u64::MAX, 0, u64::MAX - 1, u64::MAX] {
                clock.cycle.store(cycle, Relaxed);
                assert_eq!(read(&mut d, 0, 18).len(), 18);
                write(&mut d, 4, &[0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]);
                write(&mut d, 0, &[0x20]);
                write(&mut d, 4, &[0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]);
                write(&mut d, 0, &[0x00]);
                assert!(state.lock().unwrap().set_epoch(EPOCH + SPAN - 1));
                write(&mut d, 0, &[0x58]);
                assert_eq!(read(&mut d, 0, 18).len(), 18);
            }
        }
    }
}
