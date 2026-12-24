//! EX283: an idle C6 skips to its next device deadline in one step, and the guest cannot tell.
mod chip {
    use emu_core::Bus as _;
    pub use esp32c6::{bus::SocBus, machine, Machine, C6 as Chip};
    pub use esp32c6::periph::src::{GPIO as GPIO_SRC, LEDC as LEDC_SRC, SYSTIMER_T0, UART0, USB_SERIAL_JTAG as USB_SRC, WIFI_MAC as WIFI_SRC, ZB_MAC};
    pub const RAM: u32 = 0x4080_0000;
    pub const DATA: u32 = 0x4081_0000;
    pub const SYSTIMER: u32 = 0x6000_a000;
    pub const UART: u32 = 0x6000_0000;
    pub const GPIO: u32 = 0x6009_1000;
    pub const USB: u32 = 0x6000_f000;
    pub const LEDC: u32 = 0x6000_7000;
    /// UART_TOUT_CONF_SYNC: rx_tout_thrhd (bits 11:2) 20 bit times, rx_tout_en (bit 0).
    pub const UART_TOUT: &[(u32, u32)] = &[(0x64, 20 << 2 | 1)];
    /// The MAC's receive ring base and interrupt clear, as in esp32c6/tests/wifi.rs; an armed
    /// descriptor as the library writes it: owned by the hardware, 1700 bytes (14-bit size).
    pub const RX_BASE: u32 = 0x600a_4084;
    pub const MAC_INT_CLR: u32 = 0x600a_4c4c;
    pub const RX_ARMED: u32 = 1 << 31 | 1700 << 14 | 1700;

    pub fn route(b: &mut SocBus, source: usize, line: u32) { b.periph.intmtx.map[source] = line; }
    /// PCR_LEDC_CONF and LEDC_SCLK_CONF (80 MHz; pcr_reg.h), timer 0: 10 bits, divider 8.4.
    pub fn ledc(b: &mut SocBus) {
        b.write32(0x6009_6034, 1).unwrap();
        b.write32(0x6009_6038, 1 << 22 | 1 << 20).unwrap();
        b.write32(LEDC + 0xa0, 10 | 2150 << 5 | 1 << 26).unwrap();
    }
    struct Pins;
    impl esp_soc::BoardModel for Pins {
        fn name(&self) -> &'static str { "pins" }
        fn uses_uart_pins(&self) -> bool { true }
    }
    /// Starts a device on the bus.
    type Start = fn(&mut SocBus);
    pub const UNTIMED: &[(&str, Start)] = &[
        // PMU_HP_SLEEP_DIG_POWER 0x68 PD_TOP_PD_EN, LP_AON_STORE9's deep-sleep flag, SLP_WAKEUP_CNTL0
        // 0x120 SLEEP_REQ: pmu_reg.h, lp_aon_reg.h
        ("deep sleep", |b| for (at, v) in [(0x600b_0068, 1 << 31), (0x600b_1024, 1), (0x600b_0120, 1 << 31)] { b.write32(at, v).unwrap(); }),
        ("UART pins of a board without a deadline", |b| { b.board = Box::new(Pins); b.attach_board_devices(); }),
        // I2S_RX_CONF 0x20 RX_START bit 2: i2s_reg.h
        ("I2S RX", |b| b.write32(0x6000_c020, 1 << 2).unwrap()),
        // PCR_PWM_CONF and PCR_PWM_CLK_CONF (160 MHz): pcr_reg.h
        ("MCPWM clock", |b| { b.write32(0x6009_609c, 1).unwrap(); b.write32(0x6009_60a0, 1 << 22 | 1 << 20).unwrap(); }),
    ];

    /// The 802.15.4 radio's timer 0 (threshold 0xa8 in us, command 0x4c), 40 ms into the sleep.
    #[test]
    fn a_radio_timer_in_a_long_skip_comes_at_its_cycle() {
        let seen = super::same(&|m| {
            route(&mut m.bus, ZB_MAC, super::LINE);
            m.bus.write32(0x600a_3060, 0x1fff).unwrap();
            m.bus.write32(0x600a_30a8, 40_000).unwrap();
            m.bus.write32(0x600a_3000, 0x4c).unwrap();
            assert!(m.idle_chunk() > super::CHUNK);
        }, [(0x600a_3064, 0x1fff), super::NO_ACK], 16_000_000, 1);
        assert!((6_400_000..6_400_064).contains(&seen.woke[0]), "{}", seen.woke[0]);
    }
}
include!("../../tests/idle_skip_rv32.rs");
