//! RXFIFO_TOUT end to end: the ESP-IDF v5.5.5 UART driver on UART0 counts its receive interrupts for a burst from
//! the host. Built from docs/evidence/uart-rx-timeout/rxcount (`build-rxcount.sh`); the boards' counts are in that
//! receipt. A 1000-byte burst paced at 115200 takes eight RXFIFO_FULL interrupts (rxfifo_full_thrhd 120) and one
//! RXFIFO_TOUT after its last byte, with the driver's timeout at 1 or 10 symbols; a two-byte command one RXFIFO_TOUT.
//! Before the timeout waited for the idle line, the same burst took 873 interrupts.
use std::{env, path::PathBuf, process::Command};

fn burst() -> String { (0..1000).map(|i| b"0123456789abcdefghijklmnopqrstuvwxyz"[i % 36] as char).collect() }

fn rxstat(bin: &str, chip: &[&str], rom: &str, target: &str) -> Vec<String> {
    let root = PathBuf::from(env::var_os("ESP32SIM_UART_RXCOUNT_DIR")
        .expect("set ESP32SIM_UART_RXCOUNT_DIR to the build root of docs/evidence/uart-rx-timeout/build-rxcount.sh"));
    let d = root.join(format!("rxcount-{target}"));
    let rom = esp_soc::rom::require(rom);
    let burst = burst();
    let out = Command::new(bin).args(chip)
        .args(["--boot", "rom", "--rom"]).arg(rom)
        .arg("--bootloader").arg(d.join("bootloader/bootloader.bin"))
        .arg("--ptable").arg(d.join("partition_table/partition-table.bin"))
        .arg("--app").arg(d.join("uart_rxcount.bin"))
        .args(["--max-seconds", "20", "--no-dump", "--console", "uart0"])
        .args(["--inject-on", "READY4", "--inject", &burst, "--inject-on", "READY5", "--inject", &burst, "--inject-on", "READY6", "--inject", "?\\n"])
        .output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let lines: Vec<String> = text.lines().filter(|l| l.starts_with("RXSTAT round=") && l.contains("port=0")).map(|l| l.split_once(" port=0 ").unwrap().1.to_string()).collect();
    assert_eq!(lines.len(), 3, "{target}: {text}");
    lines
}

#[test]
#[ignore = "needs ESP32SIM_UART_RXCOUNT_DIR (docs/evidence/uart-rx-timeout/build-rxcount.sh) and ESP32SIM_ROM_DIR"]
fn external_uart_rx_timeout_burst_interrupts_match_silicon() {
    let expected = [
        "tout=1 sent=1000 bytes=1000 events=9 tout_events=1 other=0",
        "tout=10 sent=1000 bytes=1000 events=9 tout_events=1 other=0",
        "tout=10 sent=2 bytes=2 events=1 tout_events=1 other=0",
    ];
    for (bin, chip, rom, target) in [
        (env!("CARGO_BIN_EXE_esp32sim"), &["--chip", "esp32"][..], "esp32_rev300_rom.elf", "esp32"),
        (env!("CARGO_BIN_EXE_esp32sim"), &[][..], "esp32s3_rev0_rom.elf", "esp32s3"),
        (env!("CARGO_BIN_EXE_esp32sim-c3"), &[][..], "esp32c3_rev3_rom.elf", "esp32c3"),
        (env!("CARGO_BIN_EXE_esp32sim-c6"), &[][..], "esp32c6_rev0_rom.elf", "esp32c6"),
    ] {
        assert_eq!(rxstat(bin, chip, rom, target), expected, "{target}");
    }
}
