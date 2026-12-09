//! Deep sleep and its LP timer wake on the ESP32-C6: PMU SLEEP_REQ with PD_TOP_PD_EN, the LP timer's
//! alarm 0 and PMU_SLP_WAKEUP_STATUS0. Offsets: IDF v5.5.5 soc/esp32c6/register/soc/pmu_reg.h,
//! lp_timer_reg.h and lp_clkrst_reg.h.
use emu_core::Bus as _;
use esp_soc::SocBus as _;

const PMU: u32 = 0x600b_0000;
const HP_SLEEP_DIG_POWER: u32 = PMU + 0x68;
const SLP_WAKEUP_CNTL0: u32 = PMU + 0x120;
const SLP_WAKEUP_CNTL2: u32 = PMU + 0x128;
const SLP_WAKEUP_STATUS0: u32 = PMU + 0x140;
const LP_TIMER_TAR0_LOW: u32 = 0x600b_0c00;
const LP_TIMER_TAR0_HIGH: u32 = 0x600b_0c04;
const LP_CLKRST_RESET_CAUSE: u32 = 0x600b_0410;
const LP_AON_STORE0: u32 = 0x600b_1000;
const LP_AON_STORE9: u32 = 0x600b_1024; // RTC_SLEEP_MODE_REG: bit 0 set for a deep sleep
const LP_TIMER_WAKEUP_EN: u32 = 1 << 4;
const LP_SRAM: u32 = 0x5000_0000;
const LOOP: u32 = 0x4080_0000;

fn machine() -> esp32c6::Machine {
    let mut m = esp32c6::machine([0; 6], 4 << 20);
    m.bus.load_bytes(LOOP, &0x0000_006fu32.to_le_bytes()).unwrap(); // j .
    m.cores[0].pc = LOOP;
    m.run(1000);
    m
}

/// What `pmu_sleep_init`, `lp_timer_hal_set_alarm_target` and `pmu_sleep_start` write, `ticks` LP
/// slow ticks ahead: `pd_top` is PD_TOP_PD_EN, `deep` the deep-sleep flag in LP_AON_STORE9.
fn sleep_with(m: &mut esp32c6::Machine, ticks: u64, pd_top: bool, deep: bool) -> u64 {
    let target = m.bus.periph.lpsys.slow_ticks + ticks;
    m.bus.write32(LP_TIMER_TAR0_LOW, target as u32).unwrap();
    m.bus.write32(LP_TIMER_TAR0_HIGH, (target >> 32) as u32 | 1 << 31).unwrap(); // MAIN_TIMER_TAR_EN0
    m.bus.write32(HP_SLEEP_DIG_POWER, u32::from(pd_top) << 31).unwrap();
    m.bus.write32(LP_AON_STORE9, u32::from(deep)).unwrap(); // lp_aon_hal_inform_wakeup_type
    m.bus.write32(SLP_WAKEUP_CNTL2, LP_TIMER_WAKEUP_EN).unwrap();
    m.bus.write32(SLP_WAKEUP_CNTL0, 1 << 31).unwrap(); // SLEEP_REQ
    target
}

fn sleep(m: &mut esp32c6::Machine, ticks: u64, deep: bool) -> u64 { sleep_with(m, ticks, deep, deep) }

fn run_to_reset(m: &mut esp32c6::Machine, max: u64) -> bool {
    let mut n = 0;
    while n < max {
        if matches!(m.run(10_000), esp32c6::Stop::SwReset) { return true; }
        n += 10_000;
    }
    false
}

#[test]
fn deep_sleep_parks_the_core_until_the_lp_timer_wakes_it_with_the_lp_domain_kept() {
    let mut m = machine();
    m.bus.write32(LP_SRAM, 0x1234_5678).unwrap();
    m.bus.write32(LP_AON_STORE0, 0xcafe).unwrap();
    let target = sleep(&mut m, 50, true);
    assert!(m.bus.periph.lpsys.deep_sleep);
    let retired = m.cores[0].retired_count;
    assert!(matches!(m.run(20_000), esp32c6::Stop::MaxInsns));
    assert_eq!(m.cores[0].retired_count, retired, "a powered-down core executed");
    assert!(!m.bus.sw_reset(), "not before the alarm");
    assert!(run_to_reset(&mut m, 300_000), "the LP timer never woke the chip");
    assert!(m.bus.periph.lpsys.slow_ticks >= target);
    assert_eq!(m.bus.reset_cause(), 5, "DEEPSLEEP_RESET");
    m.reboot();
    assert!(!m.bus.periph.lpsys.deep_sleep);
    assert_eq!(m.bus.read32(LP_CLKRST_RESET_CAUSE).unwrap() & 0x1f, 5);
    assert_eq!(m.bus.read32(SLP_WAKEUP_STATUS0).unwrap(), LP_TIMER_WAKEUP_EN, "esp_sleep_get_wakeup_cause reads the timer");
    assert_eq!(m.bus.read32(LP_SRAM).unwrap(), 0x1234_5678);
    assert_eq!(m.bus.read32(LP_AON_STORE0).unwrap(), 0xcafe);
    assert!(m.bus.periph.lpsys.slow_ticks >= target, "the LP timer keeps counting across the reset");
}

#[test]
fn a_light_sleep_is_not_entered() {
    let mut m = machine();
    sleep(&mut m, 50, false);
    assert!(!m.bus.periph.lpsys.deep_sleep);
    let retired = m.cores[0].retired_count;
    m.run(1000);
    assert!(m.cores[0].retired_count > retired);
}

/// A light sleep may power the top domain down too (with peripheral retention): only the ROM's
/// deep-sleep flag in LP_AON_STORE9 makes it a deep sleep.
#[test]
fn a_light_sleep_with_the_top_domain_down_is_not_entered() {
    let mut m = machine();
    sleep_with(&mut m, 50, true, false);
    assert!(!m.bus.periph.lpsys.deep_sleep);
    assert!(!run_to_reset(&mut m, 100_000));
}

#[test]
fn the_timer_wakes_nothing_unless_it_is_an_enabled_wake_source() {
    for (ena, tar_en) in [(0, true), (LP_TIMER_WAKEUP_EN, false)] {
        let mut m = machine();
        let target = m.bus.periph.lpsys.slow_ticks + 10;
        m.bus.write32(LP_TIMER_TAR0_LOW, target as u32).unwrap();
        m.bus.write32(LP_TIMER_TAR0_HIGH, (target >> 32) as u32 | u32::from(tar_en) << 31).unwrap();
        m.bus.write32(HP_SLEEP_DIG_POWER, 1 << 31).unwrap();
        m.bus.write32(LP_AON_STORE9, 1).unwrap();
        m.bus.write32(SLP_WAKEUP_CNTL2, ena).unwrap();
        m.bus.write32(SLP_WAKEUP_CNTL0, 1 << 31).unwrap();
        assert!(m.bus.periph.lpsys.deep_sleep);
        assert!(!run_to_reset(&mut m, 100_000), "ena={ena:#x} tar_en={tar_en}");
    }
}

#[test]
fn an_alarm_already_past_wakes_at_once() {
    let mut m = machine();
    sleep(&mut m, 0, true);
    assert!(m.bus.sw_reset());
    assert_eq!(m.bus.reset_cause(), 5);
}

