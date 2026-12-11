//! The Waveshare ESP32-C5-MINI-KIT on the C5 model: a WS2812 frame sent by RMT channel 0 through the
//! GPIO matrix to GPIO27 reaches LED1, and the BOOT button is GPIO28 (`esp32c5::board`). Register
//! offsets: IDF v5.5.4 components/soc/esp32c5/register/soc/rmt_reg.h (the C6's), io_mux_reg.h:274-276
//! (pad 27 at 0x6C, FUNC_GPIO27_GPIO27 1), gpio_reg.h (FUNC27_OUT_SEL_CFG at 0xad4 + 4 * 27, ENABLE_W1TS
//! 0x38); RMT_SIG_OUT0_IDX 64 (include/soc/gpio_sig_map.h:117).
use emu_core::Bus;
use esp_soc::SocBus as _;

const RMT: u32 = 0x6000_6000;
const GPIO: u32 = 0x6009_1000;

fn machine() -> esp32c5::Machine {
    let mut m = esp32c5::machine([0; 6], 4 << 20);
    m.bus.board = esp32c5::board::make_board("waveshare-c5-mini").unwrap();
    m.bus.attach_board_devices();
    m.bus.load_bytes(0x4080_0000, &0x0000_006fu32.to_le_bytes()).unwrap(); // j .
    m.cores[0].pc = 0x4080_0000;
    m
}

/// One WS2812 bit at 10 MHz RMT resolution (divider 8 from the 80 MHz APB clock): 0.9 µs high for a 1.
fn symbol(one: bool) -> u32 { let (h, l) = if one { (9, 3) } else { (3, 9) }; 1 << 15 | h | l << 16 }

#[test]
fn an_rmt_frame_on_gpio27_lights_led1() {
    let mut m = machine();
    let b = &mut m.bus;
    b.write32(0x6009_0000 + 27 * 4, 1 << 12).unwrap();           // IO_MUX pad 27: MCU_SEL 1, the GPIO matrix
    b.write32(GPIO + 0xad4 + 27 * 4, 64).unwrap();                // FUNC27_OUT_SEL = RMT channel 0
    b.write32(GPIO + 0x38, 1 << 27).unwrap();                     // ENABLE_W1TS
    // GRB 0x10 0x20 0x30, then the end marker
    let grb = 0x10_20_30u32;
    for i in 0..24 { b.write32(RMT + 0x400 + i * 4, symbol(grb >> (23 - i) & 1 != 0)).unwrap(); }
    b.write32(RMT + 0x400 + 24 * 4, 0).unwrap();
    b.write32(RMT + 0x40, 1).unwrap();                            // INT_ENA: CH0_TX_END (rmt_reg.h:1067-1074)
    b.write32(0x6001_0000 + 55 * 4, 20).unwrap();                 // matrix: source 55 (RMT, interrupts.h) -> CLIC ID 20
    b.write32(RMT + 0x10, 1 << 16 | 8 << 8 | 1).unwrap();         // CH0CONF0: one memory block, divider 8, TX_START
    m.run(200_000);
    let leds = m.bus.board_ref().leds().unwrap();
    assert_eq!((leds.0[0], leds.1), ([0x20, 0x10, 0x30], 1), "LED1 shows the frame, GRB on the wire");
    assert!(m.bus.periph.rmt.rmt.tx_count >= 1);
    // the transmit-done interrupt the led_strip driver waits for: INT_RAW bit 0, matrix source 55, CLIC ID 20
    assert_eq!(m.bus.read32(RMT + 0x38).unwrap() & 1, 1, "CH0_TX_END raw");
    assert_eq!(m.bus.read32(0x6001_0154).unwrap() >> (55 - 32) & 1, 1, "INT_STATUS_1 has source 55");
    assert!(m.bus.periph.clic.core.input & 1 << 20 != 0, "the CLIC sees ID 20");
}

#[test]
fn the_boot_button_is_gpio28_and_reads_high_when_released() {
    let mut m = machine();
    assert_eq!(m.bus.board_ref().named_pin("boot"), Some(28));
    assert_eq!(m.bus.read32(GPIO + 0x64).unwrap() >> 28 & 1, 1, "GPIO_IN: released");
    m.bus.gpio_set_input(28, false);
    assert_eq!(m.bus.read32(GPIO + 0x64).unwrap() >> 28 & 1, 0, "pressed");
}

/// Waveshare's own firmware for the board: `examples/ESP-IDF/02_RGB` of
/// github.com/waveshareteam/ESP32-C5-MINI-KIT at 9eb18f4282e2e464b34b911ed6ba63cf28f22c9f, built with
/// ESP-IDF v5.5.4 (`idf.py set-target esp32c5 build`, led_strip 3.1.1 on the RMT backend). It blinks
/// LED1 at (16, 16, 16) once a second through the led_strip RMT driver, whose transmit-done interrupt
/// (source 55) comes through the CLIC.
#[test]
#[ignore = "set C5_RGB_DIR to a built 02_RGB project (examples/waveshare-c5-mini/README.md); needs esp32c5_rev100_rom.elf"]
fn external_waveshare_02_rgb_blinks_led1() {
    let dir = std::path::PathBuf::from(std::env::var_os("C5_RGB_DIR").expect("C5_RGB_DIR must name the built 02_RGB project")).join("build");
    let read = |p: &str| std::fs::read(dir.join(p)).unwrap_or_else(|e| panic!("{}/{p}: {e} (C5_RGB_DIR must name a built 02_RGB)", dir.display()));
    let rom = esp_soc::rom::require("esp32c5_rev100_rom.elf");
    let mut m = machine();
    m.bus.set_flash_size(4 << 20);
    m.console.capture = true;
    m.load_rom(&std::fs::read(rom).unwrap()).unwrap();
    m.write_flash(0x2000, &read("bootloader/bootloader.bin")).unwrap();
    m.write_flash(0x8000, &read("partition_table/partition-table.bin")).unwrap();
    m.write_flash(0x10000, &read("02_RGB.bin")).unwrap();
    m.boot_rom();
    m.max_cycles = 7 * esp32c5::periph::CPU_HZ / 2;   // 3.5 s
    m.run(u64::MAX);
    let console = String::from_utf8_lossy(&m.console.uart0).replace("\r\n", "\n");
    assert!(console.contains("example: Turning the LED ON!") && console.contains("example: Turning the LED OFF!"), "{console}");
    let (leds, updates) = m.bus.board_ref().leds().unwrap();
    // the clear at start-up, then OFF, ON, OFF, ON: the last frame (3.04 s) lit it
    assert_eq!((leds[0], updates), ([16, 16, 16], 5), "{console}");
}
