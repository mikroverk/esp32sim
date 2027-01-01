//! The calendar of NXP's BCD real-time clocks: the seven time registers, Seconds to Years, as the
//! PCF8523 (data sheet Rev. 7, 28 April 2015, §8.6, Tables 12 to 21) and the PCF85063A (Rev. 7,
//! 30 March 2018, §8.3, Tables 19 to 28) code them, for 2000 through 2099. In both, every field
//! is BCD, February has 29 days in every year divisible by 4, 00 included, Hours is 0 to 23 or 1
//! to 12 with AMPM in bit 5, and Weekdays is a counter of its own, 0 to 6, Sunday to Saturday
//! unless the firmware assigns them otherwise (both data sheets allow it).
//!
//! Each chip's model keeps what differs: where the registers are and their masks, the wrap of the
//! address pointer, the oscillator-stop flag, STOP and the software reset.
//!
//! Where both data sheets are silent, both models do this:
//! - A time that is not BCD, or not a time and date, is refused whole.
//! - A weekday of 7, which the three bits hold and neither data sheet gives a meaning, is 0. A
//!   firmware that counts weekdays from 1, Monday, to 7, Sunday, gets Sunday.

/// 2000-01-01T00:00:00Z as a Unix timestamp: where the calendar starts.
pub const EPOCH: u64 = 946_684_800;
/// Seconds in 2000 through 2099, a century with 25 leap years.
pub const SPAN: u64 = 36_525 * 86_400;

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

/// The weekday of a second of the century: 2000-01-01 was a Saturday, 6.
pub fn weekday(seconds: u64) -> u8 { ((seconds / 86_400 + 6) % 7) as u8 }

/// Seconds to Years at `seconds` into the century, with the weekday the chip's counter holds and
/// Hours in 12-hour coding if `mode12`. Bit 7 of Seconds, the chip's oscillator-stop flag, is 0.
pub fn registers(seconds: u64, weekday: u8, mode12: bool) -> [u8; 7] {
    let ((year, month, day), hour) = (date(seconds / 86_400), seconds / 3600 % 24);
    let hours = if mode12 { bcd((hour + 11) % 12 + 1) | if hour >= 12 { 0x20 } else { 0 } } else { bcd(hour) };
    [bcd(seconds % 60), bcd(seconds / 60 % 60), hours, bcd(day), weekday, bcd(month), bcd(year)]
}

/// Seconds into the century and the weekday of Seconds to Years, with the bits the chip's masks
/// leave, or None for a value that is not BCD or not a time and date. Bit 7 of Seconds is not part
/// of the time. A weekday of 7 is 0.
pub fn time_of(r: &[u8; 7], mode12: bool) -> Option<(u64, u8)> {
    let (sec, min, day, month, year) = (decimal(r[0] & 0x7f)?, decimal(r[1])?, decimal(r[3])?, decimal(r[5])?, decimal(r[6])?);
    let hour = if mode12 { decimal(r[2] & 0x1f).filter(|h| (1..=12).contains(h))? % 12 + if r[2] & 0x20 != 0 { 12 } else { 0 } } else { decimal(r[2])? };
    if sec > 59 || min > 59 || hour > 23 || !(1..=12).contains(&month) || day == 0 || day > days_in(year, month) { return None; }
    let days = year * 365 + year.div_ceil(4) + (1..month).map(|m| days_in(year, m)).sum::<u64>() + day - 1;
    Some((days * 86_400 + hour * 3600 + min * 60 + sec, r[4] % 7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_day_of_the_century_reads_back_as_it_was_written_in_both_codings() {
        let (mut leap_days, mut firsts) = (0, 0);
        for day in 0..SPAN / 86_400 {
            for (seconds, mode12) in [(day * 86_400, false), (day * 86_400 + 12 * 3600 + 34 * 60 + 56, true), (day * 86_400 + 86_399, true)] {
                let r = registers(seconds, weekday(seconds), mode12);
                assert_eq!(time_of(&r, mode12), Some((seconds, weekday(seconds))), "{r:02x?}");
            }
            let r = registers(day * 86_400, 0, false);
            leap_days += usize::from(r[3] == 0x29 && r[5] == 0x02);
            firsts += usize::from(r[3] == 0x01);
        }
        assert_eq!((leap_days, firsts), (25, 1200), "a 29 February in 00, 04 .. 96, and 1200 months");
        // SensorLib's example time: Tuesday 2024-09-24 11:09:41 UTC is Unix 1727176181.
        let (seconds, _) = time_of(&[0x41, 0x09, 0x11, 0x24, 2, 0x09, 0x24], false).expect("a date");
        assert_eq!((EPOCH + seconds, weekday(seconds)), (1_727_176_181, 2));
        // 2000-01-01 was a Saturday and 2099-12-31 is a Thursday.
        assert_eq!((weekday(0), weekday(SPAN - 1)), (6, 4));
        assert_eq!(registers(SPAN - 1, 4, false), [0x59, 0x59, 0x23, 0x31, 4, 0x12, 0x99]);
    }

    #[test]
    fn hours_are_0_to_23_or_1_to_12_with_ampm_in_bit_5() {
        for (hour, h24, h12) in [(0, 0x00, 0x12), (1, 0x01, 0x01), (11, 0x11, 0x11), (12, 0x12, 0x32), (13, 0x13, 0x21), (23, 0x23, 0x31)] {
            assert_eq!([registers(hour * 3600, 6, false)[2], registers(hour * 3600, 6, true)[2]], [h24, h12], "{hour} h");
        }
        // 0 and 13 are not hours of a 12-hour clock, and 24 is none of a 24-hour one.
        for (hours, mode12) in [(0x00, true), (0x13, true), (0x20, true), (0x33, true), (0x24, false)] {
            assert_eq!(time_of(&[0, 0, hours, 1, 6, 1, 0], mode12), None, "{hours:02x}");
        }
    }

    #[test]
    fn a_time_that_is_not_bcd_or_not_a_date_is_refused_and_bit_7_of_seconds_is_not_part_of_it() {
        let good = [0x30, 0x15, 0x08, 0x29, 4, 0x02, 0x24];
        let seconds = time_of(&good, false).expect("Thursday 2024-02-29 08:15:30").0;
        assert_eq!(time_of(&[0xb0, 0x15, 0x08, 0x29, 4, 0x02, 0x24], false), Some((seconds, 4)));
        // The last one, 23 in Years, would make it 29 February 2023.
        for (field, value) in [(0, 0x60), (0, 0x0a), (1, 0x60), (1, 0x1f), (2, 0x1a), (3, 0x00), (3, 0x30), (3, 0x2a), (5, 0x00), (5, 0x13), (5, 0x0a), (6, 0xa0), (6, 0x0f), (6, 0x23)] {
            let mut r = good;
            r[field] = value;
            assert_eq!(time_of(&r, false), None, "{value:#04x} in field {field}");
        }
    }

    #[test]
    fn a_weekday_of_7_is_0_and_the_date_does_not_set_the_weekday() {
        // Sunday 2024-09-29, as a firmware that counts 1, Monday, to 7, Sunday, writes it.
        let (seconds, sunday) = time_of(&[0, 0, 0, 0x29, 7, 0x09, 0x24], false).expect("a date");
        assert_eq!((sunday, weekday(seconds)), (0, 0), "Sunday is 0 in both data sheets");
        // 0 to 6 are kept as written: the counter is the firmware's, and the date does not set it.
        for written in 0..7 { assert_eq!(time_of(&[0, 0, 0, 0x29, written, 0x09, 0x24], false), Some((seconds, written))); }
    }
}
