//! Timer group: two 54-bit timers on APB with prescaler and alarm, plus the RTC calibration register.
use crate::device::{Device, WriteEffect};
use crate::regram::RegRam;
use crate::{APB_HZ, RTC_SLOW_HZ, XTAL_HZ};
use emu_core::ClockDomain;

// ------------------------------------------------------------------ Timer group (T0/T1 + WDT + RTC calibration)
pub struct TimerGroup {
    ram: RegRam,
    pub t: [Timer; 2],
    pub int_raw: u32, pub int_ena: u32,
    /// The crystal the RTC calibration counts in (RTCCALICFG1): 40 MHz except on the C5 (48 MHz).
    pub xtal_hz: u64,
}
/// A timer's source clock against the APB ticks `Timer::step` is given: `num` source ticks every `den` APB ticks, in lowest
/// terms, on the model's fixed 80 MHz APB_CLK. Zero source ticks is a gated clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClockRatio { num: u32, den: u32 }
impl ClockRatio {
    /// APB_CLK itself, which every timer counted before its chip's clock select was modelled.
    pub const APB: Self = Self::of_hz(APB_HZ);
    pub const XTAL: Self = Self::of_hz(XTAL_HZ);
    pub const OFF: Self = Self::of_hz(0);
    /// A source clock of `hz`.
    pub const fn of_hz(hz: u64) -> Self {
        let (mut a, mut b) = (hz, APB_HZ);
        while b != 0 { (a, b) = (b, a % b); }
        Self { num: (hz / a) as u32, den: (APB_HZ / a) as u32 }
    }
}
impl Default for ClockRatio { fn default() -> Self { Self::APB } }

#[derive(Default, Clone, Copy)]
pub struct Timer {
    pub config: u32, pub count: u64, pub latch: u64, pub alarm: u64, pub load: u64,
    /// Source-clock time towards the next prescaler step, in 1/`num` APB ticks (`ClockRatio`).
    pub prescale_acc: u64,
    /// TnCONFIG.USE_XTAL (bit 9) picks the counter's clock: "1: Use XTAL_CLK as the source clock of timer group. 0: Use
    /// APB_CLK" (IDF v5.5.1 components/soc/esp32s3/register/soc/timer_group_reg.h; esp32c3's is the same). Set on the
    /// chips where the bit selects the clock; the C6 and later select it in PCR, the classic ESP32 has no such bit.
    use_xtal_bit: bool,
    /// The clock the counter runs on: APB_CLK, XTAL_CLK where `use_xtal_bit` picks it (TnCONFIG written through `write`
    /// keeps it current), or what the chip's clock select names (the C6's PCR, through `TimerGroup::set_clock`).
    source: ClockRatio,
}
impl Timer {
    pub fn read(&self, o: u32) -> u32 {
        match o { 0x0 => self.config, 0x4 => self.latch as u32, 0x8 => (self.latch >> 32) as u32, 0x10 => self.alarm as u32, 0x14 => (self.alarm >> 32) as u32, 0x18 => self.load as u32, 0x1c => (self.load >> 32) as u32, _ => 0 }
    }
    pub fn write(&mut self, o: u32, v: u32, width_mask: u64) {
        match o {
            0x0 => { self.config = v; self.refresh_source(); }
            0xc => self.latch = self.count,
            0x10 => self.alarm = (self.alarm & !0xffff_ffff) | v as u64, 0x14 => self.alarm = (self.alarm & 0xffff_ffff) | ((v as u64 & (width_mask >> 32)) << 32),
            0x18 => self.load = (self.load & !0xffff_ffff) | v as u64, 0x1c => self.load = (self.load & 0xffff_ffff) | ((v as u64 & (width_mask >> 32)) << 32),
            0x20 => self.count = self.load,
            _ => {}
        }
    }
    /// Advances by `apb_ticks` of APB_CLK, calling `on_alarm` when the alarm fires: for a timer that has no clock select
    /// (the classic ESP32's), or whose caller hands it ticks of the selected clock (the S31's).
    #[inline(always)]
    pub fn step(&mut self, apb_ticks: u64, width_mask: u64, on_alarm: impl FnMut()) { self.step_on::<false>(apb_ticks, width_mask, on_alarm) }
    /// `step`, on the timer's own clock (`source`) when `SELECTS_CLOCK`. Inlined so each caller keeps its own constant
    /// `width_mask` (54 bits on S3/C3/C6, 64 on the classic ESP32) and, without a clock select, none of the scaling.
    #[inline(always)]
    pub fn step_on<const SELECTS_CLOCK: bool>(&mut self, apb_ticks: u64, width_mask: u64, mut on_alarm: impl FnMut()) {
        let t = self;
        if t.config & (1 << 31) == 0 { return; }   // TIMG_T0_EN
        // APB_CLK, the common case, needs no scaling; a gated clock counts and compares nothing.
        let (div, units) = match t.source {
            _ if !SELECTS_CLOCK => (Self::divisor(t.config), apb_ticks),
            ClockRatio::APB => (Self::divisor(t.config), apb_ticks),
            ClockRatio { num: 0, .. } => return,
            ClockRatio { num, den } => (Self::divisor(t.config) * u64::from(den), apb_ticks * u64::from(num)),
        };
        t.prescale_acc += units;
        let inc = t.config & (1 << 30) != 0;   // TIMG_T0_INCREASE
        let alarm = t.alarm;
        // A one-shot alarm armed at or behind the counter fires at once ("If the current count
        // value has exceeded the alarm value, the alarm event will be triggered immediately",
        // IDF v5.5.1 docs/en/api-reference/peripherals/gptimer.rst). esp-rtos arms 0 ticks, on a
        // counter it has just reset to 0, for a wakeup that is already due.
        // One-shot only, on purpose: an auto-reload alarm armed at or behind the counter still
        // waits for the wrap, because firing it at once would also mean modelling the reload that
        // follows. Nothing arms one there: esp-hal 1.2.2's `PeriodicTimer::start` resets the
        // counter to 0 and arms one period ahead, and IDF's gptimer arms ahead too.
        let reached = if inc { t.count >= alarm } else { t.count <= alarm };
        if t.config & (1 << 10) != 0 && t.config & (1 << 29) == 0 && reached {   // ALARM_EN, no autoreload
            on_alarm();
            t.config &= !(1 << 10);
        }
        // Below the divisor no counter step is due: keep the residual and skip the division,
        // which a tick shorter than the divisor would otherwise pay for a zero quotient.
        if t.prescale_acc < div { return; }
        let mut steps = t.prescale_acc / div;
        t.prescale_acc %= div;
        // Steps to the alarm from `c`, if counting reaches it (not already at or past it).
        let gap = |c: u64| if inc { alarm.checked_sub(c) } else { c.checked_sub(alarm) }.filter(|&d| d > 0);
        if t.config & (1 << 10) != 0 {   // TIMG_T0_ALARM_EN
            if let Some(d) = gap(t.count).filter(|&d| d <= steps) {
                on_alarm();
                steps -= d;
                if t.config & (1 << 29) != 0 {   // autoreload
                    // q256: a tick can be longer than the reload period, so the steps after the
                    // alarm count from `load` and cross again every `gap(load)` steps.
                    t.count = t.load;
                    if let Some(p) = gap(t.load) { steps %= p; }
                } else { t.count = t.alarm; t.config &= !(1 << 10); }
            }
        }
        t.count = if inc { t.count.wrapping_add(steps) & width_mask } else { t.count.wrapping_sub(steps) & width_mask };
    }
    /// TIMG_T0_EN and TIMG_T0_ALARM_EN: the timer counts towards an alarm.
    #[inline(always)]
    fn armed(&self) -> bool { self.config & (1 << 31 | 1 << 10) == 1 << 31 | 1 << 10 }
    /// Counter steps to an armed alarm that counting will reach, and the length of a step in `prescale_acc`'s units.
    #[inline(always)]
    fn alarm_gap<const SELECTS_CLOCK: bool>(&self) -> Option<(u64, u64)> {
        if self.config & (1 << 31) == 0 || self.config & (1 << 10) == 0 { return None; }   // TIMG_T0_EN, ALARM_EN
        let div = match self.source {
            _ if !SELECTS_CLOCK => Self::divisor(self.config),
            ClockRatio { num: 0, .. } => return None,
            ClockRatio { den, .. } => Self::divisor(self.config) * u64::from(den),
        };
        let one_shot = self.config & (1 << 29) == 0;
        let steps = if self.config & (1 << 30) != 0 {
            if self.count >= self.alarm { return one_shot.then_some((0, div)) } else { self.alarm - self.count }
        } else if self.count <= self.alarm { return one_shot.then_some((0, div)) } else { self.count - self.alarm };
        Some((steps, div))
    }
    /// The prescaler's divisor from TnCONFIG.DIVIDER: "when TIMGn_Tx_DIVIDER is either 1 or 2, the
    /// clock divisor is 2; when TIMGn_Tx_DIVIDER is 0, the clock divisor is 65536" (the ESP32 TRM,
    /// 11.2.1, as esp-hal 1.2.2 `src/timer/timg.rs` quotes it and computes its ticks). IDF writes 0
    /// for 65536 and never 1 (IDF v5.5.1 components/hal/esp32s3/include/hal/timer_ll.h).
    #[inline(always)]
    fn divisor(config: u32) -> u64 {
        match (config >> 13) & 0xffff { 0 => 65536, 1 => 2, d => u64::from(d) }
    }
    /// The clock the counter runs on now.
    pub fn source(&self) -> ClockRatio { self.source }
    fn refresh_source(&mut self) {
        if self.use_xtal_bit { self.select(if self.config & (1 << 9) != 0 { ClockRatio::XTAL } else { ClockRatio::APB }); }   // TIMG_T0_USE_XTAL
    }
    /// Counts `clock` from now on. The prescaler's progress carries over in source ticks (one is `den` units of
    /// `prescale_acc`), so a change of clock moves the counter by at most one step.
    fn select(&mut self, clock: ClockRatio) {
        if clock == self.source { return; }
        self.prescale_acc = self.prescale_acc.saturating_mul(u64::from(clock.den)) / u64::from(self.source.den);
        self.source = clock;
    }
    /// APB ticks to the alarm, saturating: 64-bit counters (classic ESP32) can be further away
    /// than `u64::MAX` APB ticks. For the timers `step` advances.
    #[inline(always)]
    pub fn deadline(&self) -> Option<u64> { self.deadline_on::<false>() }
    /// `deadline`, for the timers `step_on` advances, rounded up to a whole APB tick.
    #[inline(always)]
    pub fn deadline_on<const SELECTS_CLOCK: bool>(&self) -> Option<u64> {
        let (steps, div) = self.alarm_gap::<SELECTS_CLOCK>()?;
        let units = steps.saturating_mul(div).saturating_sub(self.prescale_acc);
        // APB_CLK and XTAL_CLK, the usual sources, take one APB tick per unit.
        Some(match self.source.num { _ if !SELECTS_CLOCK => units, 1 => units, num => units.div_ceil(u64::from(num)) })
    }
}
impl TimerGroup {
    /// TnCONFIG resets to 0x6000_2000: counting up, auto-reload, divider 1 (IDF v5.5.4
    /// components/soc/esp32s3/register/soc/timer_group_reg.h; the C3's and C6's are the same).
    /// esp-hal keeps the divider it finds, so a zero here (divisor 65536) made every alarm shorter
    /// than 1.6 ms round to zero ticks and never fire.
    pub fn new() -> Self {
        let t = Timer { config: 0x6000_2000, ..Timer::default() };
        TimerGroup { ram: RegRam::new(), t: [t; 2], int_raw: 0, int_ena: 0, xtal_hz: XTAL_HZ }
    }
    /// The S3's and C3's group, whose TnCONFIG.USE_XTAL selects XTAL_CLK. esp-hal 1.2.3 sets it on `TimerGroup::new`
    /// (`TimgFunctionClockConfig` defaults to `XtalClk`, src/soc/esp32s3/clocks.rs `configure_function_clock_impl`); IDF's
    /// gptimer keeps APB_CLK, its default source (`GPTIMER_CLK_SRC_DEFAULT`, components/soc/esp32s3/include/soc/clk_tree_defs.h).
    pub fn with_use_xtal() -> Self {
        let mut g = Self::new();
        for t in &mut g.t { t.use_xtal_bit = true; t.refresh_source(); }
        g
    }
    /// A group whose timers count `clock` (the C6's: PCR selects it, XTAL_CLK at reset).
    pub fn with_clock(clock: ClockRatio) -> Self {
        let mut g = Self::new();
        g.set_clock(clock);
        g
    }
    /// The source clock the chip's clock select names for both timers.
    pub fn set_clock(&mut self, clock: ClockRatio) {
        for t in &mut self.t { t.select(clock); }
    }
    pub fn tick(&mut self, apb_ticks: u64) {
        for i in 0..2 {
            self.t[i].step_on::<true>(apb_ticks, (1 << 54) - 1, || self.int_raw |= 1 << i);
        }
    }
    pub fn read(&mut self, off: u32) -> u32 {
        let (i, o) = if off < 0x24 { (0usize, off) } else if off < 0x48 { (1usize, off - 0x24) } else { (2, off) };
        if i < 2 {
            return self.t[i].read(o);
        }
        match off {
            0x68 => (self.ram.read(off) & !(1 << 15)) | (1 << 15),                       // RTCCALICFG: always RDY
            0x6c => { let n = (self.ram.read(0x68) >> 16) & 0x7fff; ((n as u64 * self.xtal_hz / RTC_SLOW_HZ) as u32) << 7 }   // RTCCALICFG1 value
            0x70 => self.int_ena, 0x74 => self.int_raw, 0x78 => self.int_raw & self.int_ena,
            0xf8 => 0x2006191,
            _ => self.ram.read(off),
        }
    }
    pub fn write(&mut self, off: u32, v: u32) {
        let (i, o) = if off < 0x24 { (0usize, off) } else if off < 0x48 { (1usize, off - 0x24) } else { (2, off) };
        if i < 2 {
            self.t[i].write(o, v, (1 << 54) - 1);
            return;
        }
        match off {
            0x70 => self.int_ena = v, 0x7c => self.int_raw &= !v,
            _ => self.ram.write(off, v),
        }
    }
}
impl Default for TimerGroup { fn default() -> Self { Self::new() } }

impl Device for TimerGroup {
    fn read(&mut self, off: u32) -> u32 { TimerGroup::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { TimerGroup::write(self, off, v); WriteEffect::NONE }
    fn irq_sources(&self) -> u64 { (self.int_raw & self.int_ena & 3) as u64 }
    fn clock(&self) -> Option<ClockDomain> { Some(ClockDomain::Apb) }
    fn tick(&mut self, apb_ticks: u64) { TimerGroup::tick(self, apb_ticks) }
    /// APB ticks until the earliest armed alarm.
    fn has_deadline(&self) -> bool { true }
    /// Only the test for an armed alarm is inlined into the machine's deadline query. Firmware mostly leaves both timers
    /// off, and with the arithmetic out of the query the idle C3 and C6 hello demos retire 3 to 6 % fewer host instructions.
    fn next_deadline(&self) -> Option<u64> {
        #[inline(never)]
        fn cold_deadline(t: &Timer) -> Option<u64> { t.deadline_on::<true>() }
        self.t.iter().filter(|t| t.armed()).filter_map(cold_deadline).min()
    }
}

#[cfg(test)]
mod prescaler_tests {
    use super::{ClockRatio, Timer};

    /// `Timer::step` as it was before the sub-divisor early return: it always divides.
    fn reference(t: &mut Timer, apb_ticks: u64, width_mask: u64, alarms: &mut u32) {
        if t.config & (1 << 31) == 0 { return; }
        let div = Timer::divisor(t.config);
        t.prescale_acc += apb_ticks;
        let mut steps = t.prescale_acc / div;
        t.prescale_acc %= div;
        let inc = t.config & (1 << 30) != 0;
        let alarm = t.alarm;
        let reached = if inc { t.count >= alarm } else { t.count <= alarm };
        if t.config & (1 << 10) != 0 && t.config & (1 << 29) == 0 && reached {
            *alarms += 1;
            t.config &= !(1 << 10);
        }
        if steps == 0 { return; }
        let gap = |c: u64| if inc { alarm.checked_sub(c) } else { c.checked_sub(alarm) }.filter(|&d| d > 0);
        if t.config & (1 << 10) != 0 {
            if let Some(d) = gap(t.count).filter(|&d| d <= steps) {
                *alarms += 1;
                steps -= d;
                if t.config & (1 << 29) != 0 {
                    t.count = t.load;
                    if let Some(p) = gap(t.load) { steps %= p; }
                } else { t.count = t.alarm; t.config &= !(1 << 10); }
            }
        }
        t.count = if inc { t.count.wrapping_add(steps) & width_mask } else { t.count.wrapping_sub(steps) & width_mask };
    }

    fn state(t: &Timer, alarms: u32) -> (u32, [u64; 5], u32) {
        (t.config, [t.count, t.latch, t.alarm, t.load, t.prescale_acc], alarms)
    }

    #[test]
    fn short_prescaler_advances_match_division_reference() {
        // Divider fields 0 and 1 encode 65536 and 2. A rewritten divider can leave a residual at
        // or above the new divisor; a zero-tick step must still consume it.
        for field in [0u32, 1, 2, 3, 40, 80, 65535] {
            let div = Timer::divisor(field << 13);
            for mask in [(1u64 << 54) - 1, u64::MAX] {
                for flags in 0..16u32 {
                    for residual in [0, div - 1, div, 2 * div + 1] {
                        for alarm in [97, 100, 103] {
                            let config = (field << 13) | ((flags & 1) << 31) | (((flags >> 1) & 1) << 30) | (((flags >> 2) & 1) << 29) | (((flags >> 3) & 1) << 10);
                            let mut a = Timer { config, count: 100, latch: 123, alarm, load: 100, prescale_acc: residual, ..Timer::default() };
                            let mut b = a;
                            let (mut got, mut want) = (0, 0);
                            for ticks in [0, 1, div - 1, 1, div, 3 * div, u32::MAX as u64] {
                                a.step(ticks, mask, || got += 1);
                                reference(&mut b, ticks, mask, &mut want);
                                assert_eq!(state(&a, got), state(&b, want), "field={field} flags={flags} residual={residual} alarm={alarm} ticks={ticks}");
                            }
                        }
                    }
                }
            }
        }
        let mut seed = 0x1234_5678_9abc_def0u64;
        for i in 0..100_000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut a = Timer { config: seed as u32, count: seed.rotate_left(7), latch: seed, alarm: seed.rotate_left(23), load: seed.rotate_left(41), prescale_acc: (seed >> 32) & 0x1ffff, ..Timer::default() };
            let mut b = a;
            let (mut got, mut want) = (0, 0);
            let mask = if i & 1 == 0 { u64::MAX } else { (1u64 << 54) - 1 };
            let ticks = (seed >> 13) & 0x3ffff;
            a.step(ticks, mask, || got += 1);
            reference(&mut b, ticks, mask, &mut want);
            assert_eq!(state(&a, got), state(&b, want), "case={i}");
        }
    }

    #[test]
    fn use_xtal_halves_the_count_rate_on_the_s3_and_c3_only() {
        use super::TimerGroup;
        use crate::{APB_HZ, XTAL_HZ};
        // Enabled, up, one-shot alarm, divider 2, alarm 10: 20 APB ticks on APB_CLK, 40 on XTAL_CLK.
        let cfg = (1 << 31) | (1 << 30) | (1 << 10) | (2 << 13);
        let fires_after = |mut g: TimerGroup, config: u32| {
            g.write(0x0, config); g.write(0x10, 10); g.write(0x70, 1);
            let deadline = g.t[0].deadline_on::<true>();
            let ticks = (1..=100).find(|_| { g.tick(1); g.int_raw & 1 != 0 });
            assert_eq!(ticks, deadline, "the deadline matches when the alarm fires");
            (ticks, g.t[0].count)
        };
        assert_eq!(fires_after(TimerGroup::with_use_xtal(), cfg | (1 << 9)), (Some(40), 10), "XTAL_CLK: half the APB rate");
        assert_eq!(fires_after(TimerGroup::with_use_xtal(), cfg), (Some(20), 10), "APB_CLK");
        assert_eq!(fires_after(TimerGroup::new(), cfg | (1 << 9)), (Some(20), 10), "no USE_XTAL on this chip: bit 9 is ignored");
        assert_eq!(APB_HZ / XTAL_HZ, 2);
        // A 500 ms period as esp-hal programs it (divider 2, XTAL_CLK: 20 MHz) takes 500 ms of APB ticks.
        let mut g = TimerGroup::with_use_xtal();
        g.write(0x0, cfg | (1 << 9)); g.write(0x10, 10_000_000); g.write(0x70, 1);
        g.tick(APB_HZ / 2 - 1); assert_eq!(g.int_raw & 1, 0, "not before 500 ms");
        g.tick(1); assert_eq!(g.int_raw & 1, 1, "at 500 ms");
    }

    #[test]
    fn a_group_counts_the_clock_its_chip_selects() {
        use super::TimerGroup;
        use crate::{APB_HZ, Device};
        assert_eq!((ClockRatio::XTAL, ClockRatio::APB), (ClockRatio::of_hz(40_000_000), ClockRatio::of_hz(80_000_000)));
        assert_eq!(ClockRatio::of_hz(17_500_000), ClockRatio { num: 7, den: 32 }, "RC_FAST, in lowest terms");
        // Enabled, up, one-shot alarm, divider 2.
        let cfg = (1 << 31) | (1 << 30) | (1 << 10) | (2 << 13);
        // APB ticks until the alarm `steps` ahead fires, and the deadline the group named before the first tick.
        let fires_after = |clock: ClockRatio, steps: u32| {
            let mut g = TimerGroup::with_clock(clock);
            g.write(0x0, cfg); g.write(0x10, steps); g.write(0x70, 1);
            let deadline = Device::next_deadline(&g);
            let mut ticks = 0;
            while g.int_raw & 1 == 0 && ticks < 1_000 { g.tick(1); ticks += 1; }
            (ticks, deadline)
        };
        assert_eq!(fires_after(ClockRatio::APB, 10), (20, Some(20)));
        assert_eq!(fires_after(ClockRatio::XTAL, 10), (40, Some(40)));
        // 7 source ticks every 32 APB ticks: 10 steps of 2 are 20 source ticks, 91.4 APB ticks, so the 92nd fires it.
        assert_eq!(fires_after(ClockRatio::of_hz(17_500_000), 10), (92, Some(92)));
        assert_eq!(fires_after(ClockRatio::OFF, 10), (1_000, None), "a gated clock neither counts nor fires");
        // At that rate a long run keeps time: one second of APB ticks in uneven slices is 8_750_000 steps of 2.
        let mut g = TimerGroup::with_clock(ClockRatio::of_hz(17_500_000));
        g.write(0x0, (1 << 31) | (1 << 30) | (2 << 13));
        let mut left = APB_HZ;
        for slice in [1, 3, 997, 12_345].into_iter().cycle() { let n = left.min(slice); g.tick(n); left -= n; if left == 0 { break; } }
        assert_eq!(g.t[0].count, 8_750_000);
        // Switching the select moves both timers; USE_XTAL still wins on the S3's and C3's groups.
        g.set_clock(ClockRatio::APB);
        assert_eq!(g.t.map(|t| t.source()), [ClockRatio::APB; 2]);
        let mut s3 = TimerGroup::with_use_xtal();
        s3.write(0x0, cfg | (1 << 9)); s3.write(0x10, 10);
        assert_eq!(Device::next_deadline(&s3), Some(40));
    }

    #[test]
    fn use_xtal_selects_the_second_timers_clock_too() {
        use super::TimerGroup;
        use crate::Device;
        // T1 (TnCONFIG at 0x24, alarm at 0x34) as esp-hal 1.2.3 arms it: enabled, up, one-shot alarm, divider 2, USE_XTAL.
        let cfg = (1 << 31) | (1 << 30) | (1 << 10) | (2 << 13);
        let mut g = TimerGroup::with_use_xtal();
        g.write(0x24, cfg | (1 << 9)); g.write(0x34, 10); g.write(0x70, 2);
        assert_eq!(g.t.map(|t| t.source()), [ClockRatio::APB, ClockRatio::XTAL]);
        assert_eq!(Device::next_deadline(&g), Some(40));
        let ticks = (1..=100).find(|_| { g.tick(1); g.int_raw & 2 != 0 });
        assert_eq!((ticks, g.t[1].count), (Some(40), 10));
    }

    #[test]
    fn the_groups_deadline_is_its_earlier_alarm() {
        use super::TimerGroup;
        use crate::Device;
        // Enabled, up, one-shot alarm, divider 2: 2 APB ticks a step on APB_CLK.
        let cfg = (1 << 31) | (1 << 30) | (1 << 10) | (2 << 13);
        for (t0_alarm, t1_alarm, want) in [(30, 10, 20), (10, 30, 20)] {
            let mut g = TimerGroup::with_use_xtal();
            g.write(0x0, cfg); g.write(0x10, t0_alarm);
            g.write(0x24, cfg); g.write(0x34, t1_alarm);
            assert_eq!(Device::next_deadline(&g), Some(want), "T0 at {t0_alarm} steps, T1 at {t1_alarm}");
        }
    }

    #[test]
    fn a_clock_change_moves_the_count_by_at_most_one_step() {
        use super::TimerGroup;
        // Enabled, up, divider 2, no alarm.
        let cfg = (1 << 31) | (1 << 30) | (2 << 13);
        // RC_FAST: 9 APB ticks are 63/32 source ticks, just short of a step. On APB_CLK, the next tick completes it.
        let mut g = TimerGroup::with_clock(ClockRatio::of_hz(17_500_000));
        g.write(0x0, cfg); g.tick(9);
        assert_eq!(g.t[0].count, 0);
        g.set_clock(ClockRatio::APB); g.tick(1);
        assert_eq!(g.t[0].count, 1, "one step, not the 32 that RC_FAST's units would make on APB_CLK");
        // The same through USE_XTAL: 3 APB ticks are 1.5 XTAL ticks; cleared, the bit hands the rest to APB_CLK.
        let mut s3 = TimerGroup::with_use_xtal();
        s3.write(0x0, cfg | (1 << 9)); s3.tick(3);
        assert_eq!(s3.t[0].count, 0);
        s3.write(0x0, cfg); s3.tick(1);
        assert_eq!(s3.t[0].count, 1);
        // Selecting the clock a timer already counts changes nothing.
        let before = s3.t[0].prescale_acc;
        s3.write(0x0, cfg); s3.set_clock(ClockRatio::APB);
        assert_eq!(s3.t[0].prescale_acc, before);
    }
}
