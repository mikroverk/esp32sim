//! EX283: an idle C3 skips to its next device deadline in one step, and the guest cannot tell.
mod chip {
    use emu_core::Bus as _;
    pub use esp32c3::{bus::SocBus, machine, Machine, C3 as Chip};
    pub use esp32c3::periph::src::{GPIO as GPIO_SRC, LEDC as LEDC_SRC, SYSTIMER_T0, UART0, USB_SERIAL_JTAG as USB_SRC};
    pub const WIFI_SRC: usize = 0;
    pub const RAM: u32 = 0x4038_0000;
    pub const DATA: u32 = 0x3fc9_0000;
    pub const SYSTIMER: u32 = 0x6002_3000;
    pub const UART: u32 = 0x6000_0000;
    pub const GPIO: u32 = 0x6000_4000;
    pub const USB: u32 = 0x6004_3000;
    pub const LEDC: u32 = 0x6001_9000;
    const RTC: u32 = 0x6000_8000;
    /// UART_MEM_CONF rx_tout_thrhd (bits 25:16) 20 bit times, UART_CONF1 rx_tout_en (bit 21).
    pub const UART_TOUT: &[(u32, u32)] = &[(0x60, 20 << 16), (0x24, 1 << 21 | 96)];
    /// The MAC's receive ring base and interrupt clear, as in esp-soc/src/wifi/mac.rs; an armed
    /// descriptor: owned by the hardware, 1700 bytes (12-bit size).
    pub const RX_BASE: u32 = 0x6003_3088;
    pub const MAC_INT_CLR: u32 = 0x6003_3c40;
    pub const RX_ARMED: u32 = 1 << 31 | 1700;

    pub fn route(b: &mut SocBus, source: usize, line: u32) { b.periph.intc.map[source] = line; }
    /// SYSTEM_PERIP_CLK_EN0 bit 11 (system_reg.h), LEDC_CONF APB clock, timer 0: 10 bits, divider 8.4.
    pub fn ledc(b: &mut SocBus) {
        let en = b.read32(0x600c_0010).unwrap();
        b.write32(0x600c_0010, en | 1 << 11).unwrap();
        b.write32(0x600c_0018, 0).unwrap();
        b.write32(LEDC + 0xd0, 1).unwrap();
        b.write32(LEDC + 0xa0, 10 | 2150 << 4 | 1 << 25).unwrap();
    }
    fn arm_rtc_wdt(b: &mut SocBus, ticks: u32) {
        // WDTWPROTECT 0xa8, WDTCONFIG1 0x94, WDTCONFIG0 0x90 (WDT_EN bit 31, stage 0 RESET_SYS): rtc_cntl_reg.h
        for (off, v) in [(0xa8, 0x50d8_3aa1), (0x94, ticks), (0x90, 1 << 31 | 3 << 28)] { b.write32(RTC + off, v).unwrap(); }
    }
    /// UART pins without GPIO edges: the bus does not ask for the deadline.
    struct Pins;
    impl esp_soc::BoardModel for Pins {
        fn name(&self) -> &'static str { "pins" }
        fn uses_uart_pins(&self) -> bool { true }
        fn next_deadline(&self) -> Option<u64> { Some(1 << 30) }
        fn uses_gpio_edges(&self) -> bool { false }
    }
    /// UART pins, GPIO edges by default, no deadline.
    struct EdgePins;
    impl esp_soc::BoardModel for EdgePins {
        fn name(&self) -> &'static str { "edge pins" }
        fn uses_uart_pins(&self) -> bool { true }
    }
    /// Starts a device on the bus.
    type Start = fn(&mut SocBus);
    pub const UNTIMED: &[(&str, Start)] = &[
        ("RTC watchdog", |b| arm_rtc_wdt(b, 1000)),
        // RTC_CNTL_DIG_PWC 0x88 DG_WRAP_PD_EN, then STATE0 0x18 SLEEP_EN: rtc_cntl_reg.h
        ("deep sleep", |b| { b.write32(RTC + 0x88, 1 << 31).unwrap(); b.write32(RTC + 0x18, 1 << 31).unwrap(); }),
        // I2S_RX_CONF 0x20 RX_START bit 2: i2s_reg.h
        ("I2S RX", |b| b.write32(0x6002_d020, 1 << 2).unwrap()),
        ("UART pins of a board without edges", |b| { b.board = Box::new(Pins); b.attach_board_devices(); }),
        ("UART pins of a board without a deadline", |b| { b.board = Box::new(EdgePins); b.attach_board_devices(); }),
        // the link controller out of reset, then its event request, 0x100 bit 31 (r_sch_prog_ble_push_hack)
        ("queued BLE event", |b| { b.periph.enable_ble_full(false); b.write32(0x6002_6014, 0xffff_ffdf).unwrap(); b.write32(0x6003_1100, 1 << 31).unwrap(); }),
    ];

    /// The RTC watchdog has no deadline: an idle machine reaches its reset within a chunk of the
    /// timeout, not at the end of a long skip.
    #[test]
    fn an_idle_machine_still_resets_at_the_rtc_watchdog_timeout() {
        use esp_soc::SocBus as _;
        let mut m = machine([0; 6], 4 << 20);
        m.bus.load_bytes(RAM, &[0x73, 0x00, 0x50, 0x10, 0x6f, 0xf0, 0xdf, 0xff]).unwrap(); // wfi; j .-4
        m.cores[0].pc = RAM;
        m.run(1 << 20);
        let start = m.bus.periph.rtc.slow_ticks;
        arm_rtc_wdt(&mut m.bus, 1000);
        assert!(matches!(m.run(1 << 30), esp32c3::Stop::SwReset));
        assert_eq!(m.bus.periph.rtc.slow_ticks - start, 1000);
        assert_eq!(m.bus.reset_cause(), 9, "RTCWDT_SYS_RESET");
    }

    /// The link controller's timer (coarse 312.5 us slots at 0xec, fine half microseconds at 0xf0,
    /// `r_rwip_timer_hus_set`): 40 ms into the sleep, on source 8, INTCNTL bit 11.
    #[test]
    fn a_ble_timer_in_a_long_skip_comes_at_its_cycle() {
        let seen = super::same(&|m| {
            m.bus.periph.enable_ble_full(false);
            route(&mut m.bus, 8, super::LINE);
            for (at, v) in [(0x6002_6014, 0xffff_ffdf), (0x6003_100c, 1 << 11), (0x6003_10ec, 128), (0x6003_10f0, 600)] { m.bus.write32(at, v).unwrap(); }
            assert!(m.idle_chunk() > super::CHUNK);
        }, [(0x6003_1018, 1 << 11), (0x6003_12d8, 1)], 16_000_000, 1);
        let due = (128 * 625 + 24) * 80;
        assert!((due..due + 64).contains(&seen.woke[0]), "{} for {due}", seen.woke[0]);
    }
}
include!("../../tests/idle_skip_rv32.rs");
