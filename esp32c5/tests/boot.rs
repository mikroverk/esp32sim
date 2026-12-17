//! The ESP32-C5 boots IDF v5.5.4 hello_world from its mask ROM, in process: the committed images
//! (`web/wasm/fw/public/c5-hello-*`, built from `examples/hello_world-c5`) through the ECO2 ROM, the
//! 2nd-stage bootloader and FreeRTOS to `app_main`, then `esp_restart()` back through the ROM. The
//! console text and instruction count are pinned by `cli/tests/goldens.rs` (`hello_world_c5*`); this
//! test holds the machine-level facts behind them.
use esp_soc::SocBus as _;

fn fw(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/wasm/fw/public").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn booted(seconds: u64) -> (esp32c5::Machine, String) {
    let rom = esp_soc::rom::require("esp32c5_rev100_rom.elf");
    let mut m = esp32c5::machine([0x10, 0x20, 0x30, 0x40, 0x50, 0x60], 4 << 20);
    m.bus.set_flash_size(4 << 20);
    m.console.capture = true;
    m.load_rom(&std::fs::read(rom).expect("readable esp32c5_rev100_rom.elf")).unwrap();
    m.write_flash(0x2000, &fw("c5-hello-bootloader.bin")).unwrap();
    m.write_flash(0x8000, &fw("c5-hello-ptable.bin")).unwrap();
    m.write_flash(0x10000, &fw("c5-hello_world.bin")).unwrap();
    m.boot_rom();
    m.max_cycles = seconds * esp32c5::periph::CPU_HZ;
    while let esp32c5::Stop::SwReset = m.run(u64::MAX) { m.reboot(); }
    // UART0: the ROM, the bootloader and the app's primary console (USB-Serial/JTAG is its secondary)
    let console = String::from_utf8_lossy(&m.console.uart0).replace("\r\n", "\n");
    (m, console)
}

#[test]
#[ignore = "needs the ESP32-C5 mask ROM ELF (esp32c5_rev100_rom.elf, tools/fetch-rom-elfs.sh)"]
fn hello_world_boots_through_the_rom_and_restarts() {
    let (m, console) = booted(12);
    // The ECO2 ROM's banner, SPI boot from the straps, the bootloader's view of the chip.
    assert!(console.starts_with("ESP-ROM:esp32c5-eco2-20250121\nBuild:Jan 21 2025\nrst:0x1 (POWERON),boot:0x18 (SPI_FAST_FLASH_BOOT)\n"), "{console}");
    assert!(console.contains("I (4) boot: chip revision: v1.0\n"), "{console}");
    // A tuning that finds the five-point window ends without a warning.
    assert!(console.contains("MSPI Timing: Enter flash timing tuning") && !console.contains("tuning fail") && !console.contains("o_code calibration fail"), "{console}");
    assert!(console.contains("cpu_start: cpu freq: 240000000 Hz"), "{console}");
    assert!(console.contains("Hello world!\nThis is esp32c5 chip with 1 CPU core(s), WiFi/BLE, 802.15.4 (Zigbee/Thread), silicon revision v1.0, 2MB external flash\n"), "{console}");
    // The countdown runs on the systimer through the CLIC, then esp_restart() resets the CPU.
    assert!(console.contains("Restarting in 0 seconds...\nRestarting now.\nESP-ROM:esp32c5-eco2-20250121\n"), "{console}");
    assert!(console.contains("rst:0xc (SW_CPU),boot:0x18 (SPI_FAST_FLASH_BOOT)\n"), "{console}");
    assert_eq!(console.matches("Hello world!").count(), 2, "{console}");
    assert_eq!(m.bus.reset_cause(), 0xc);
    // The systimer's alarm 0 (source 61) and FROM_CPU 0 (source 23) are routed onto CLIC IDs.
    let p = &m.bus.periph;
    assert!(p.intmtx.map[esp32c5::periph::src::SYSTIMER_T0] >= 16 && p.intmtx.map[esp32c5::periph::src::FROM_CPU0] >= 16);
}
