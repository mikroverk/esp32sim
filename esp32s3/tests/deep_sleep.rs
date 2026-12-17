//! Deep sleep and its RTC timer wake on the ESP32-S3: `RtcCntl` (SLEEP_EN with DG_WRAP_PD_EN,
//! SLP_TIMER0/1, WAKEUP_STATE, SLP_WAKEUP_CAUSE) and the bus's power-down.
//! Offsets: IDF v5.5.5 soc/esp32s3/register/soc/rtc_cntl_reg.h.
use emu_core::Bus as _;
use esp_soc::SocBus as _;

const RTC: u32 = 0x6000_8000;
const SLP_TIMER0: u32 = RTC + 0x04;
const SLP_TIMER1: u32 = RTC + 0x08;
const STATE0: u32 = RTC + 0x18;
const RESET_STATE: u32 = RTC + 0x38;
const WAKEUP_STATE: u32 = RTC + 0x3c;
const DIG_PWC: u32 = RTC + 0x90;
const STORE0: u32 = RTC + 0x50;
const WAKEUP_CAUSE: u32 = RTC + 0x130;
const RTC_TIMER_TRIG_EN: u32 = 1 << 3;
const RTC_SLOW_MEM: u32 = 0x5000_0000;
const LOOP: u32 = 0x4038_0000;

fn machine() -> esp32s3::Machine {
    let mut m = esp32s3::machine([0; 6]);
    m.bus.load_bytes(LOOP, &[0x06, 0xff, 0xff]).unwrap(); // j self
    m.cores[0].pc = LOOP;
    m.run(1000);
    m
}

/// What `rtc_cntl_ll_set_wakeup_timer`, `rtc_sleep_init` and `rtc_sleep_start` write, `ticks` RTC
/// slow ticks ahead; `deep` is DG_WRAP_PD_EN.
fn sleep(m: &mut esp32s3::Machine, ticks: u64, deep: bool) -> u64 {
    m.bus.flush_ticks();
    let target = m.bus.periph.rtc.slow_ticks + ticks;
    m.bus.write32(SLP_TIMER0, target as u32).unwrap();
    m.bus.write32(SLP_TIMER1, (target >> 32) as u32 | 1 << 16).unwrap(); // MAIN_TIMER_ALARM_EN
    m.bus.write32(WAKEUP_STATE, RTC_TIMER_TRIG_EN << 15).unwrap();
    m.bus.write32(DIG_PWC, u32::from(deep) << 31).unwrap();
    m.bus.write32(STATE0, 1 << 31).unwrap(); // SLEEP_EN
    target
}

fn run_to_reset(m: &mut esp32s3::Machine, max: u64) -> bool {
    let mut n = 0;
    while n < max {
        if matches!(m.run(10_000), esp32s3::Stop::SwReset) { return true; }
        n += 10_000;
    }
    false
}

#[test]
fn deep_sleep_parks_both_cores_until_the_rtc_timer_wakes_them_with_rtc_memory_kept() {
    let mut m = machine();
    m.bus.write32(RTC_SLOW_MEM, 0x1234_5678).unwrap();
    m.bus.write32(STORE0, 0xcafe).unwrap();
    for c in &mut m.cores { c.intenable = u32::MAX; c.interrupt = u32::MAX; }
    let target = sleep(&mut m, 50, true);
    assert!(m.bus.periph.rtc.deep_sleep);
    let counts: Vec<_> = m.cores.iter().map(|c| c.insn_count).collect();
    assert!(matches!(m.run(20_000), esp32s3::Stop::MaxInsns));
    for (i, c) in m.cores.iter().enumerate() {
        assert_eq!(c.insn_count, counts[i], "powered-down core {i} executed");
        assert_eq!(c.intenable, 0);
    }
    assert!(!m.bus.sw_reset(), "not before the alarm");
    assert!(run_to_reset(&mut m, 300_000), "the RTC timer never woke the chip");
    m.bus.flush_ticks();
    assert!(m.bus.periph.rtc.slow_ticks >= target);
    assert_eq!(m.bus.reset_cause(), 5, "DEEPSLEEP_RESET");
    m.reboot();
    assert!(!m.bus.periph.rtc.deep_sleep);
    assert_eq!(m.bus.read32(RESET_STATE).unwrap() & 0xfff, 5 | 5 << 6);
    assert_eq!(m.bus.read32(WAKEUP_CAUSE).unwrap(), RTC_TIMER_TRIG_EN, "esp_sleep_get_wakeup_cause reads the timer");
    assert_eq!(m.bus.read32(STATE0).unwrap() & (1 << 31), 0, "SLEEP_EN clears on wake");
    assert_eq!(m.bus.read32(RTC_SLOW_MEM).unwrap(), 0x1234_5678);
    assert_eq!(m.bus.read32(STORE0).unwrap(), 0xcafe);
}

#[test]
fn a_light_sleep_is_not_entered() {
    let mut m = machine();
    sleep(&mut m, 50, false);
    assert!(!m.bus.periph.rtc.deep_sleep);
    let count = m.cores[0].insn_count;
    m.run(1000);
    assert!(m.cores[0].insn_count > count);
}

#[test]
fn the_timer_wakes_nothing_unless_it_is_an_enabled_wake_source() {
    for (ena, alarm_en) in [(0, true), (RTC_TIMER_TRIG_EN, false)] {
        let mut m = machine();
        let target = sleep(&mut m, 10, true);
        m.bus.write32(WAKEUP_STATE, ena << 15).unwrap();
        m.bus.write32(SLP_TIMER1, (target >> 32) as u32 | u32::from(alarm_en) << 16).unwrap();
        assert!(!run_to_reset(&mut m, 100_000), "ena={ena:#x} alarm_en={alarm_en}");
        assert!(m.bus.periph.rtc.deep_sleep);
    }
}

#[test]
fn an_alarm_already_past_wakes_at_once() {
    let mut m = machine();
    sleep(&mut m, 0, true);
    assert!(m.bus.sw_reset());
    assert_eq!(m.bus.reset_cause(), 5);
}
