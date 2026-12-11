//! EX274: an idle classic machine skips to its next device deadline in one step, rather than in
//! `IDLE_CHUNK` steps, only while every device that advances with time reports one.
use emu_core::Bus as _;
use emu_core::Core as _;
use esp_soc::{Soc, SocBus as _};

const CHUNK: u64 = <esp32::Esp32 as Soc>::IDLE_CHUNK;
const RTC: u32 = 0x3ff4_8000;
const DPORT_PERIP_CLK_EN: u32 = 0x3ff0_00c0;

/// Starts something on a bus.
type Start = fn(&mut esp32::bus::SocBus);

fn bus() -> esp32::bus::SocBus { esp32::bus::SocBus::new(4 << 20, [0; 6]) }

/// RTC_CNTL_WDTCONFIG0 0x8c (WDT_EN bit 31, stage 0's action at 30:28), WDTCONFIG1 0x90 (stage 0's
/// timeout in slow ticks), WDTWPROTECT 0xa4: IDF v5.5.5 soc/esp32/register/soc/rtc_cntl_reg.h:1615-1628,
/// 1706, 1746.
fn arm_rtc_wdt(b: &mut esp32::bus::SocBus, ticks: u32) {
    b.write32(RTC + 0xa4, 0x50d8_3aa1).unwrap();
    b.write32(RTC + 0x90, ticks).unwrap();
    b.write32(RTC + 0x8c, 1 << 31 | 3 << 28).unwrap(); // RESET_SYS
}

/// DPORT_WIFI_CLK_EN_REG 0xcc: the MAC's clock bits 0x406 (IDF v5.5.5 dport_reg.h:1031, 1039-1043).
fn wifi_clock(b: &mut esp32::bus::SocBus) { b.write32(0x3ff0_00cc, 0x406).unwrap(); }

#[test]
fn a_quiet_bus_lets_an_idle_machine_skip_past_the_chunk() {
    assert!(bus().idle_skip_limit() > CHUNK);
}

#[test]
fn a_device_without_a_deadline_keeps_the_chunk() {
    let cases: [(&str, Start); 6] = [
        ("RTC watchdog", |b| arm_rtc_wdt(b, 1000)),
        // I2S0 clock (DPORT_PERIP_CLK_EN bit 4) and IN_LINK.INLINK_START (0x34 bit 29): IDF v5.5.5
        // soc/esp32/register/soc/dport_reg.h:934,965 and i2s_reg.h:738,753.
        ("I2S DMA", |b| { b.write32(DPORT_PERIP_CLK_EN, 1 << 4).unwrap(); b.write32(0x3ff4_f034, 1 << 29).unwrap(); }),
        // DPORT_PWM0_CLK_EN bit 17: dport_reg.h:952.
        ("MCPWM clock", |b| b.write32(DPORT_PERIP_CLK_EN, 1 << 17).unwrap()),
        ("Wi-Fi with an access point", |b| { wifi_clock(b); b.attach_wifi(esp_soc::wifi::ApConfig::parse("").unwrap(), None).unwrap(); }),
        ("Wi-Fi with a virtual station", |b| {
            wifi_clock(b);
            b.attach_wifi_station(esp_soc::wifi::sta::StaConfig::parse("ssid=guest").unwrap()).unwrap();
        }),
        // RTC_CNTL_DIG_PWC 0x84 DG_WRAP_PD_EN, then STATE0 0x18 SLEEP_EN: rtc_cntl_reg.h:246-252, 1281-1287.
        ("deep sleep", |b| { b.write32(RTC + 0x84, 1 << 31).unwrap(); b.write32(RTC + 0x18, 1 << 31).unwrap(); }),
    ];
    for (name, start) in cases {
        let mut b = bus();
        start(&mut b);
        assert_eq!(b.idle_skip_limit(), 0, "{name}");
    }
    let mut b = bus();
    wifi_clock(&mut b);
    assert!(b.idle_skip_limit() > CHUNK, "Wi-Fi with nothing on the air side receives nothing");
    let mut b = bus();
    b.write32(DPORT_PERIP_CLK_EN, 1 << 4).unwrap();
    assert!(b.idle_skip_limit() > CHUNK, "an I2S clock alone moves no data");
    let mut b = bus();
    b.write32(0x3ff4_f034, 1 << 29).unwrap();
    assert!(b.idle_skip_limit() > CHUNK, "nor does a started I2S DMA without its clock");
}

/// The RTC watchdog has no deadline: an idle machine reaches its reset within a chunk of the
/// timeout, not at the end of a long skip.
#[test]
fn an_idle_machine_still_resets_at_the_rtc_watchdog_timeout() {
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.bus.load_bytes(0x4008_0000, &[0x00, 0x70, 0x00, 0x06, 0xff, 0xff]).unwrap(); // waiti 0; j .
    m.cores[0].pc = 0x4008_0000;
    m.cores[0].ps = 0;
    m.run(16);
    assert!(m.cores[0].waiting());
    let ticks = 1000;
    arm_rtc_wdt(&mut m.bus, ticks);
    let start = m.bus.periph.rtc.0.slow_ticks;
    assert!(matches!(m.run(1 << 30), esp32::Stop::SwReset));
    let late = m.bus.periph.rtc.0.slow_ticks - start - u64::from(ticks);
    // A chunk of 512 CPU cycles is at most 3072 bus cycles (40 MHz XTAL), under two slow ticks of 1600.
    assert!(late <= 4, "{late} slow ticks late");
    assert_eq!(m.bus.reset_cause(), 9, "RTCWDT_SYS_RESET");
}

/// A timer group alarm further away than the classic deadline can say (`cycles_until_timer`
/// saturates at `u32::MAX` bus cycles, 17.9 s): the skip stops short of it, so the alarm still
/// wakes the core within two chunks of its cycle. TIMG0 T0 at 40 MHz XTAL (APB = CPU), divider 2,
/// alarm 20 s ahead; its level line routed to CPU line 1. IDF v5.5.5: DPORT_PRO_TG_T0_LEVEL_INT_MAP_REG
/// 0x13c (soc/esp32/register/soc/dport_reg.h:1336; source 14, soc/esp32/include/soc/interrupts.h:32),
/// TIMG_T0CONFIG EN 31, INCREASE 30, DIVIDER 13, LEVEL_INT_EN 11, ALARM_EN 10 and T0ALARMLO 0x10
/// (register/soc/timer_group_reg.h:16-59, 86).
#[test]
fn a_far_timer_alarm_wakes_an_idle_core_within_two_chunks() {
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.bus.load_bytes(0x4008_0000, &[0x00, 0x70, 0x00, 0x06, 0xff, 0xff]).unwrap(); // waiti 0; j .
    for vector in [0x300, 0x340] { // rsr a2, ccount; waiti 15
        m.bus.load_bytes(0x4008_1000 + vector, &[0x20, 0xea, 0x03, 0x00, 0x7f, 0x00]).unwrap();
    }
    let c = &mut m.cores[0];
    (c.pc, c.ps, c.vecbase, c.intenable) = (0x4008_0000, 0, 0x4008_1000, 1 << 1);
    m.bus.write32(0x3ff0_0104 + 4 * 14, 1).unwrap();
    m.run(16);
    let alarm = 400_000_000u32;
    m.bus.write32(0x3ff5_f010, alarm).unwrap();
    m.bus.write32(0x3ff5_f000, 1 << 31 | 1 << 30 | 2 << 13 | 1 << 11 | 1 << 10).unwrap();
    let start = m.cores[0].ccount;
    assert!(m.bus.idle_skip_limit() > CHUNK);
    m.run(3 << 30);
    assert_eq!(m.cores[0].windowbase, 0);
    let woke = u64::from(m.cores[0].ar[2].wrapping_sub(start));
    let due = 2 * u64::from(alarm);
    assert!((due - 8..=due + 2 * CHUNK).contains(&woke), "woke {woke} cycles after the start, alarm at {due}");
}

/// Counts the scheduling rounds it sees.
struct Rounds(std::rc::Rc<std::cell::Cell<u64>>);
impl esp_soc::Observer<esp32::Esp32> for Rounds {
    fn name(&self) -> &'static str { "rounds" }
    fn wants(&self) -> esp_soc::Wants { esp_soc::Wants::ROUND }
    fn on_round(&mut self, _cx: &esp_soc::Ctx) { self.0.set(self.0.get() + 1); }
}

/// Something that acts between rounds keeps the chunk: an observer, real-time pacing, the web UI.
#[test]
fn a_host_that_watches_the_rounds_keeps_the_chunk() {
    let mut m = esp32::machine([0; 6], 4 << 20);
    assert!(m.idle_chunk() > CHUNK);
    m.rt.enabled = true;
    assert_eq!(m.idle_chunk(), CHUNK, "real-time pacing");
    m.rt.enabled = false;
    m.web = Some(esp_soc::web::WebServer::queued()); // as the browser build sets it
    assert_eq!(m.idle_chunk(), CHUNK, "web UI");
    m.web = None;

    // An observer sees every chunk of an idle run.
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.bus.load_bytes(0x4008_0000, &[0x00, 0x70, 0x00, 0x06, 0xff, 0xff]).unwrap(); // waiti 0; j .
    m.cores[0].pc = 0x4008_0000;
    m.cores[0].ps = 0;
    m.run(16);
    let rounds = std::rc::Rc::new(std::cell::Cell::new(0));
    m.add_observer(Box::new(Rounds(rounds.clone())));
    assert_eq!(m.idle_chunk(), CHUNK, "observer");
    let idle = 100 * CHUNK;
    m.run(idle);
    assert!(rounds.get() >= 100, "{} rounds over {idle} idle cycles", rounds.get());
}
