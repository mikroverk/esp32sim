//! Golden-output tests: the emulator must produce byte-identical console text, audio and
//! instruction counts for the committed demo firmware. This is the regression bar every
//! refactor and every speed change is held to (`docs/decisions.md`, "Performance").
//!
//! They need the ESP32-S3 mask ROM ELF, which ships with ESP-IDF and is not checked in, so they
//! are `#[ignore]`d: run `cargo test --release --workspace -- --include-ignored` (CI does; see
//! `tests/README.md`). Regenerate after an intentional change with `UPDATE_GOLDENS=1`.
#[path = "../../tests/common.rs"]
mod common;
#[path = "../../tests/sd_image.rs"]
mod sd_image;
use common::*;

const BIN: &str = env!("CARGO_BIN_EXE_esp32sim");
const BIN_C3: &str = env!("CARGO_BIN_EXE_esp32sim-c3");
const BIN_C5: &str = env!("CARGO_BIN_EXE_esp32sim-c5");
const BIN_C6: &str = env!("CARGO_BIN_EXE_esp32sim-c6");
const BIN_P4: &str = env!("CARGO_BIN_EXE_esp32sim-p4");
const BIN_S31: &str = env!("CARGO_BIN_EXE_esp32sim-s31");
const FW: &str = "web/wasm/fw/public";

fn atech(extra: &[&str]) -> (Run, Vec<u8>) {
    let wav = tmp("atech.wav"); let rom = rom("esp32s3_rev0");
    let mut args: Vec<String> = ["--rom", rom.to_str().unwrap(), "--board", "atech14", "--boot", "rom", "--no-dump",
        "--bootloader", &format!("{FW}/atech-bootloader.bin"), "--ptable", &format!("{FW}/atech-ptable.bin"), "--app", &format!("{FW}/atech-firmware.bin"),
        "--script", &format!("{FW}/atech-script1.txt"), "--wav", wav.to_str().unwrap(), "--max-seconds", "5"].iter().map(|s| s.to_string()).collect();
    args.extend(extra.iter().map(|s| s.to_string()));
    let args: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let r = run(BIN, &args);
    let data = std::fs::read(&wav).expect("wav written");
    (r, data)
}

/// The Pocket Synth scenario: buttons, encoder, a serial command, the SID voice on I2S.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn atech_script1() {
    let (r, wav) = atech(&[]);
    expect_text("atech-script1.console.txt", &r.stdout);
    expect_sha("atech-script1.wav.sha256", &wav);
    expect_u64("atech-script1.insns", r.insns);
}

/// `--no-jit` is the oracle: the block interpreter and the JIT must agree bit for bit.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn atech_script1_no_jit() {
    let (r, wav) = atech(&["--no-jit"]);
    expect_text("atech-script1.console.txt", &r.stdout);
    expect_sha("atech-script1.wav.sha256", &wav);
    expect_u64("atech-script1.insns", r.insns);
}

/// The C64 SID jukebox (cRSID): a 6502 + SID emulated inside the emulated S3, 3 s of Commando.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn atech_sid_jukebox() {
    let wav = tmp("sid.wav"); let rom = rom("esp32s3_rev0");
    let r = run(BIN, &["--rom", rom.to_str().unwrap(), "--board", "atech14", "--boot", "rom", "--no-dump",
        "--bootloader", &format!("{FW}/atech-bootloader.bin"), "--ptable", &format!("{FW}/atech-ptable.bin"), "--app", &format!("{FW}/atech-firmware.bin"),
        "--script", &format!("{FW}/atech-sid.txt"), "--wav", wav.to_str().unwrap(), "--max-seconds", "6"]);
    expect_text("atech-sid.console.txt", &r.stdout);
    expect_sha("atech-sid.wav.sha256", &std::fs::read(&wav).unwrap());
    expect_u64("atech-sid.insns", r.insns);
}

/// The Touch-LCD-4B energy panel in demo mode: PSRAM, LCD_CAM RGB frames, GT911 touch over I2C,
/// the ES8311 codec on I2S, swipes and a play tap from the script.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn panel_sid() {
    let wav = tmp("panel.wav"); let rom = rom("esp32s3_rev0");
    let r = run(BIN, &["--rom", rom.to_str().unwrap(), "--board", "waveshare-lcd4b", "--boot", "rom", "--no-dump", "--flash-mb", "16", "--psram-mb", "8", "--console", "usb",
        "--bootloader", &format!("{FW}/panel-bootloader.bin"), "--ptable", &format!("{FW}/panel-ptable.bin"), "--app", &format!("{FW}/panel-demo.bin"),
        "--flash-at", &format!("0x610000={FW}/energydata.json"),
        "--script", &format!("{FW}/panel-sid.txt"), "--wav", wav.to_str().unwrap(), "--max-seconds", "7"]);
    expect_text("panel-sid.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("  core")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("panel-sid.report.txt", &report);
    expect_sha("panel-sid.wav.sha256", &std::fs::read(&wav).unwrap());
    expect_u64("panel-sid.insns", r.insns);
}

/// Observers attached must not change the run (the block-path ones run at full speed), and
/// each must produce its report.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn atech_script1_with_observers() {
    let (cov, vcd) = (tmp("cov.txt"), tmp("atech.vcd"));
    let (r, wav) = atech(&["--profile-blocks", "--coverage-file", cov.to_str().unwrap(), "--irq-latency", "--vcd", vcd.to_str().unwrap()]);
    expect_text("atech-script1.console.txt", &r.stdout);
    expect_sha("atech-script1.wav.sha256", &wav);
    expect_u64("atech-script1.insns", r.insns);
    for tag in ["[profile-blocks] top", "[coverage] ", "[irq-latency] per core", "[vcd] wrote"] { assert!(r.stderr.contains(tag), "missing {} in:\n{}", tag, r.stderr); }
    assert!(r.stderr.contains("core0 int9"), "the systimer line should show up in the latency table");
    let v = std::fs::read_to_string(&vcd).unwrap();
    assert!(v.starts_with("$timescale 1ps $end") && v.contains("gpio2 $end") && v.contains("core0_int9 $end"), "vcd header");
    let c = std::fs::read_to_string(&cov).unwrap();
    assert!(c.lines().count() > 5000, "coverage rows: {}", c.lines().count());
}

/// Stock ESP-IDF hello_world from the mask ROM through the bootloader into app_main, on UART0.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn hello_world_s3() {
    let rom = rom("esp32s3_rev0");
    let r = run(BIN, &["--rom", rom.to_str().unwrap(), "--board", "none", "--boot", "rom", "--no-dump", "--console", "uart0",
        "--bootloader", &format!("{FW}/hello-bootloader.bin"), "--ptable", &format!("{FW}/hello-ptable.bin"), "--app", &format!("{FW}/hello_world.bin"), "--max-seconds", "3"]);
    assert!(r.stdout.contains("Hello world!"), "app_main never printed:\n{}", r.stdout);
    expect_text("hello-s3.console.txt", &r.stdout);
    expect_u64("hello-s3.insns", r.insns);
}

/// Through the RTC watchdog reset esp_restart() arms at the end of the countdown and back up
/// from the ROM: the chip-reset path (what survives, what the ROM reports).
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn hello_world_s3_reboot() {
    let rom = rom("esp32s3_rev0");
    let r = run(BIN, &["--rom", rom.to_str().unwrap(), "--board", "none", "--boot", "rom", "--no-dump", "--console", "uart0",
        "--bootloader", &format!("{FW}/hello-bootloader.bin"), "--ptable", &format!("{FW}/hello-ptable.bin"), "--app", &format!("{FW}/hello_world.bin"), "--max-seconds", "12"]);
    assert!(r.stderr.contains("[emu] chip reset at t="), "no reset seen:\n{}", r.stderr);
    assert!(r.stdout.matches("Hello world!").count() >= 2, "the app did not come back after the reset:\n{}", r.stdout);
    expect_text("hello-s3-reboot.console.txt", &r.stdout);
    expect_u64("hello-s3-reboot.insns", r.insns);
}

/// The block profile attributes time to symbols (the ROM's here), and the per-instruction
/// `--profile` (slow path, idle cores stepping) still agrees on the hottest function.
#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn hello_world_s3_profiles() {
    let rom = rom("esp32s3_rev0");
    let base = ["--rom", rom.to_str().unwrap(), "--board", "none", "--boot", "rom", "--no-dump", "--console", "none",
        "--bootloader", &format!("{FW}/hello-bootloader.bin"), "--ptable", &format!("{FW}/hello-ptable.bin"), "--app", &format!("{FW}/hello_world.bin"), "--max-seconds", "1"];
    let mut a = base.to_vec(); a.push("--profile-blocks");
    let r = run(BIN, &a);
    let line = r.stderr.lines().skip_while(|l| !l.starts_with("[profile-blocks]")).nth(1).unwrap_or("");
    assert!(line.contains("ets_delay_us"), "hottest function should be the ROM's delay loop, got: {:?}", line);
    let mut b = base.to_vec(); b.push("--profile");
    let r = run(BIN, &b);
    assert!(r.stderr.contains("[profile] top 12 pcs"), "{}", r.stderr);
}

/// hello_world from the C3 mask ROM, with the MAC / reset cause / straps of the real module the
/// boot log was compared against (`hw/c3-hello-world-real.txt`, `docs/esp32c3.md`).
#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF"]
fn hello_world_c3() {
    let rom = rom("esp32c3_rev3");
    let r = run(BIN_C3, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "3c:84:27:b6:a7:1c", "--reset-cause", "0x15", "--strap", "0xd",
        "--bootloader", &format!("{FW}/c3-hello-bootloader.bin"), "--ptable", &format!("{FW}/c3-hello-ptable.bin"), "--app", &format!("{FW}/c3-hello_world.bin"), "--max-seconds", "3"]);
    assert!(r.stdout.contains("Hello world!"), "app_main never printed:\n{}", r.stdout);
    expect_text("hello-c3.console.txt", &r.stdout);
    expect_u64("hello-c3.insns", r.insns);
    // the same run through the one binary
    let r2 = run(BIN, &["--chip", "c3", "--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "3c:84:27:b6:a7:1c", "--reset-cause", "0x15", "--strap", "0xd",
        "--bootloader", &format!("{FW}/c3-hello-bootloader.bin"), "--ptable", &format!("{FW}/c3-hello-ptable.bin"), "--app", &format!("{FW}/c3-hello_world.bin"), "--max-seconds", "3"]);
    assert_eq!(r.stdout, r2.stdout); assert_eq!(r.insns, r2.insns);
}

/// The C3's esp_restart() path: a software CPU reset, back through the ROM with the right cause.
/// In this unmodeled RV32 path the reported count includes idle cycles and survives reset.
/// A reset charges only its executed partial round, so the 12 s count is 12 * 160 MHz;
/// charging a full reset round previously added device time without matching core work.
#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF"]
fn hello_world_c3_reboot() {
    let rom = rom("esp32c3_rev3");
    let r = run(BIN_C3, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "3c:84:27:b6:a7:1c", "--reset-cause", "0x15", "--strap", "0xd",
        "--bootloader", &format!("{FW}/c3-hello-bootloader.bin"), "--ptable", &format!("{FW}/c3-hello-ptable.bin"), "--app", &format!("{FW}/c3-hello_world.bin"), "--max-seconds", "12"]);
    assert!(r.stderr.contains("[emu] chip reset at t="), "no reset seen:\n{}", r.stderr);
    assert!(r.stdout.matches("Hello world!").count() >= 2, "the app did not come back after the reset:\n{}", r.stdout);
    expect_text("hello-c3-reboot.console.txt", &r.stdout);
    expect_u64("hello-c3-reboot.insns", r.insns);
}

/// hello_world from the C6 mask ROM, with the MAC / reset cause / straps of the Waveshare
/// ESP32-C6-LCD-1.47 the boot log was compared against (`hw/c6-hello-world-real.txt`,
/// `docs/esp32c6.md`).
#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF"]
fn hello_world_c6() {
    let rom = rom("esp32c6_rev0");
    let r = run(BIN_C6, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "dc:1e:d5:6e:8c:dc", "--reset-cause", "0x15", "--strap", "0x6e",
        "--bootloader", &format!("{FW}/c6-hello-bootloader.bin"), "--ptable", &format!("{FW}/c6-hello-ptable.bin"), "--app", &format!("{FW}/c6-hello_world.bin"), "--max-seconds", "3"]);
    assert!(r.stdout.contains("Hello world!"), "app_main never printed:\n{}", r.stdout);
    expect_text("hello-c6.console.txt", &r.stdout);
    expect_u64("hello-c6.insns", r.insns);
    // the same run through the one binary
    let r2 = run(BIN, &["--chip", "c6", "--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "dc:1e:d5:6e:8c:dc", "--reset-cause", "0x15", "--strap", "0x6e",
        "--bootloader", &format!("{FW}/c6-hello-bootloader.bin"), "--ptable", &format!("{FW}/c6-hello-ptable.bin"), "--app", &format!("{FW}/c6-hello_world.bin"), "--max-seconds", "3"]);
    assert_eq!(r.stdout, r2.stdout); assert_eq!(r.insns, r2.insns);
}

/// The C6's esp_restart() path: a software CPU reset through LP_AON, back through the ROM with
/// the right cause and the ROM's `Saved PC` line.
/// As on the C3, partial-reset accounting preserves the 12 * 160 MHz reported count.
#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF"]
fn hello_world_c6_reboot() {
    let rom = rom("esp32c6_rev0");
    let r = run(BIN_C6, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4",
        "--mac", "dc:1e:d5:6e:8c:dc", "--reset-cause", "0x15", "--strap", "0x6e",
        "--bootloader", &format!("{FW}/c6-hello-bootloader.bin"), "--ptable", &format!("{FW}/c6-hello-ptable.bin"), "--app", &format!("{FW}/c6-hello_world.bin"), "--max-seconds", "12"]);
    assert!(r.stderr.contains("[emu] chip reset at t="), "no reset seen:\n{}", r.stderr);
    assert!(r.stdout.matches("Hello world!").count() >= 2, "the app did not come back after the reset:\n{}", r.stdout);
    assert!(r.stdout.contains("rst:0xc (SW_CPU)") && r.stdout.contains("Saved PC:0x4001975a"), "the second boot banner differs from silicon:\n{}", r.stdout);
    expect_text("hello-c6-reboot.console.txt", &r.stdout);
    expect_u64("hello-c6-reboot.insns", r.insns);
}

fn c5_hello(bin: &str, extra: &[&str], seconds: &str) -> Run {
    let rom = rom("esp32c5_rev100");
    let mut args = vec!["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--no-dump",
        "--bootloader", "web/wasm/fw/public/c5-hello-bootloader.bin", "--ptable", "web/wasm/fw/public/c5-hello-ptable.bin", "--app", "web/wasm/fw/public/c5-hello_world.bin", "--max-seconds", seconds];
    args.extend_from_slice(extra);
    run(bin, &args)
}

/// IDF v5.5.4 hello_world, built for the ESP32-C5 with the defaults (`examples/hello_world-c5`), from the
/// C5 ECO2 mask ROM (v1.0 silicon) through the bootloader into FreeRTOS: the CLIC takes the systimer tick
/// and the FreeRTOS yield. The same run through the one binary, and the block interpreter (`--no-jit`).
#[test] #[ignore = "needs the ESP32-C5 mask ROM ELF (esp32c5_rev100_rom.elf, tools/fetch-rom-elfs.sh)"]
fn hello_world_c5() {
    let r = c5_hello(BIN_C5, &[], "3");
    assert!(r.stdout.contains("ESP-ROM:esp32c5-eco2-20250121") && r.stdout.contains("Hello world!"), "app_main never printed:\n{}", r.stdout);
    expect_text("hello-c5.console.txt", &r.stdout);
    expect_u64("hello-c5.insns", r.insns);
    let r2 = c5_hello(BIN, &["--chip", "c5"], "3");
    assert_eq!(r.stdout, r2.stdout); assert_eq!(r.insns, r2.insns);
    let r3 = c5_hello(BIN_C5, &["--no-jit"], "3");
    assert_eq!(r.stdout, r3.stdout); assert_eq!(r.insns, r3.insns);
}

/// The C5's esp_restart(): a software CPU reset through LP_AON, back through the ROM with the reset
/// cause and the ROM's `Saved PC` line, and a second hello_world.
#[test] #[ignore = "needs the ESP32-C5 mask ROM ELF (esp32c5_rev100_rom.elf, tools/fetch-rom-elfs.sh)"]
fn hello_world_c5_reboot() {
    let r = c5_hello(BIN_C5, &[], "12");
    assert!(r.stderr.contains("[emu] chip reset at t="), "no reset seen:\n{}", r.stderr);
    assert!(r.stdout.matches("Hello world!").count() >= 2 && r.stdout.contains("rst:0xc (SW_CPU)"), "the app did not come back after the reset:\n{}", r.stdout);
    expect_text("hello-c5-reboot.console.txt", &r.stdout);
    expect_u64("hello-c5-reboot.insns", r.insns);
}

fn p4_hello(seconds: &str) -> (Vec<String>, Run) { p4_run("p4-hello", seconds) }

/// A P4 example image the page does not run, which tools/fetch-p4-firmware.sh pins and fetches.
fn fetched(name: &str) -> String {
    assert!(root().join(FW).join(name).exists(), "{FW}/{name} is missing: tools/fetch-p4-firmware.sh fetches it");
    format!("{FW}/{name}")
}

fn p4_run(images: &str, seconds: &str) -> (Vec<String>, Run) { p4_run_on("esp32p4_rev0", images, seconds) }

fn p4_run_on(rom_name: &str, images: &str, seconds: &str) -> (Vec<String>, Run) {
    let rom = rom(rom_name);
    let (bl, app) = if images == "p4-hello" { (format!("{FW}/p4-hello-bootloader.bin"), format!("{FW}/p4-hello_world.bin")) }
        else { (fetched(&format!("{images}-bootloader.bin")), fetched(&format!("{images}_world.bin"))) };
    let args: Vec<String> = ["--rom", rom.to_str().unwrap(), "--flash-mb", "2",
        "--bootloader", &bl, "--ptable", &format!("{FW}/p4-hello-ptable.bin"), "--app", &app, "--max-seconds", seconds].iter().map(|s| s.to_string()).collect();
    let r = run(BIN_P4, &args.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    (args, r)
}

/// hello_world for the ESP32-P4 rev < 3 from the ECO0 mask ROM (docs/esp32p4.md), single-core,
/// with the default boot mode and console: through the bootloader into FreeRTOS, `app_main` and
/// the countdown, on the CLIC's systimer tick and yield interrupts.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn hello_world_p4() {
    let (args, r) = p4_hello("3");
    assert!(r.stdout.contains("Hello world!") && r.stdout.contains("Restarting in 9 seconds..."), "app_main never printed:\n{}", r.stdout);
    expect_text("hello-p4.console.txt", &r.stdout);
    expect_u64("hello-p4.insns", r.insns);
    let mut chip = vec!["--chip", "p4"];
    chip.extend(args.iter().map(|s| s.as_str()));
    let r2 = run(BIN, &chip);
    assert_eq!(r.stdout, r2.stdout); assert_eq!(r.insns, r2.insns);
}

/// The P4's esp_restart(): a software CPU reset through LP_CLKRST, back through the ROM with
/// the reset cause and core 0's saved PC, and into app_main again.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn hello_world_p4_reboot() {
    let (_, r) = p4_hello("12");
    assert!(r.stderr.contains("[emu] chip reset at t="), "no reset seen:\n{}", r.stderr);
    assert!(r.stdout.matches("Hello world!").count() >= 2, "the app did not come back after the reset:\n{}", r.stdout);
    assert!(r.stdout.contains("rst:0xc (SW_CPU_RESET)"), "the second boot banner lacks the reset cause:\n{}", r.stdout);
    // the store that requested the reset, as a v1.3 board prints it; core 1 never ran
    assert!(r.stdout.contains("Core0 Saved PC:0x4ff02328") && !r.stdout.contains("Core1 Saved PC"), "{}", r.stdout);
    expect_text("hello-p4-reboot.console.txt", &r.stdout);
    expect_u64("hello-p4-reboot.insns", r.insns);
}

/// The same hello_world built for both cores (`examples/hello_world-p4/sdkconfig.defaults.smp`):
/// the ROM starts core 1 at the boot address the app gives it, FreeRTOS schedules both cores,
/// each on its own systimer alarm and cross-core interrupt, and esp_restart() brings both back.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn hello_world_p4_smp() {
    let (_, r) = p4_run("p4-hello-smp", "12");
    assert!(r.stdout.contains("cpu_start: Multicore app") && r.stdout.matches("Hello world!").count() >= 2, "both boots should reach app_main:\n{}", r.stdout);
    let core1: u64 = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.split("core1 ").nth(1)).and_then(|t| t.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
    assert!(core1 > 1_000_000_000, "core 1 did not run:\n{}", r.stderr);
    // core 0 at its reset store as on a v1.3 board (0x4ff0289a), and core 1 recorded too
    assert!(r.stdout.contains("Core0 Saved PC:0x4ff0289a") && r.stdout.contains("Core1 Saved PC:0x"), "{}", r.stdout);
    expect_text("hello-p4-smp.console.txt", &r.stdout);
    expect_u64("hello-p4-smp.insns", r.insns);
}

/// hello_world as `idf.py set-target esp32p4` builds it, for rev >= 3 (`examples/hello_world-p4`,
/// `sdkconfig.defaults.rev3`), on the rev >= 3 model, which esp32sim-p4 chooses from the
/// bootloader's header: the ECO5 ROM, the standard CLIC's `mintthresh`, the bootloader at the top
/// of L2MEM and the app above the L2 cache, the countdown and esp_restart() back through the ROM.
#[test] #[ignore = "needs the ESP32-P4 rev 3 mask ROM ELF"]
fn hello_world_p4_rev3() {
    let (args, r) = p4_run_on("esp32p4_rev300", "p4-hello-rev3", "12");
    assert!(r.stdout.starts_with("ESP-ROM:esp32p4-eco5-20250430") && r.stdout.contains("boot: chip revision: v3.1"), "not the rev 3 ROM and model:\n{}", r.stdout);
    assert!(r.stdout.matches("Hello world!").count() >= 2 && r.stdout.contains("rst:0xc (SW_CPU_RESET)"), "the app did not come back after the reset:\n{}", r.stdout);
    assert!(r.stdout.contains("Core0 Saved PC:0x4ff2237a") && !r.stdout.contains("Core1 Saved PC"), "the v3.2 board's saved PC:\n{}", r.stdout);
    expect_text("hello-p4-rev3.console.txt", &r.stdout);
    expect_u64("hello-p4-rev3.insns", r.insns);
    let mut chip = vec!["--chip", "p4"];
    chip.extend(args.iter().map(|s| s.as_str()));
    let r2 = run(BIN, &chip);
    assert_eq!(r.stdout, r2.stdout); assert_eq!(r.insns, r2.insns);
}

/// The same for both cores (`sdkconfig.defaults.rev3-smp`).
#[test] #[ignore = "needs the ESP32-P4 rev 3 mask ROM ELF"]
fn hello_world_p4_rev3_smp() {
    let (_, r) = p4_run_on("esp32p4_rev300", "p4-hello-rev3-smp", "12");
    assert!(r.stdout.contains("cpu_start: Multicore app") && r.stdout.matches("Hello world!").count() >= 2, "both boots should reach app_main:\n{}", r.stdout);
    let core1: u64 = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.split("core1 ").nth(1)).and_then(|t| t.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
    assert!(core1 > 1_000_000_000, "core 1 did not run:\n{}", r.stderr);
    assert!(r.stdout.contains("Core0 Saved PC:0x4ff228f0") && r.stdout.contains("Core1 Saved PC:0x"), "the v3.2 board's saved PCs:\n{}", r.stdout);
    expect_text("hello-p4-rev3-smp.console.txt", &r.stdout);
    expect_u64("hello-p4-rev3-smp.insns", r.insns);
}

/// ESP-IDF's sdmmc example on the P4 (`examples/sd_card-p4`) with a card in the SD socket: the
/// driver brings the host up, identifies the card (slot 1 through the GPIO matrix, four lines,
/// 20 MHz), FatFs mounts its FAT32 volume, and the example writes, renames and reads back
/// files through the IDMAC. The card is a 64 MiB image the test lays out, written through, so
/// the files the firmware left are read back from it afterwards.
fn p4_sdcard(card: Option<&std::path::Path>, rw: bool, seconds: &str) -> Run { p4_sd_firmware("p4-sdcard", card, rw, seconds, &[]) }

fn p4_sd_firmware(images: &str, card: Option<&std::path::Path>, rw: bool, seconds: &str, extra: &[&str]) -> Run {
    p4_sd_firmware_on("esp32p4_rev0", images, card, rw, seconds, extra)
}

fn p4_sd_firmware_on(rom_name: &str, images: &str, card: Option<&std::path::Path>, rw: bool, seconds: &str, extra: &[&str]) -> Run {
    let rom = rom(rom_name);
    let (bl, app) = (fetched(&format!("{images}-bootloader.bin")), fetched(&format!("{images}.bin")));
    let mut args = vec!["--rom", rom.to_str().unwrap(), "--flash-mb", "2", "--bootloader", &bl,
        "--ptable", "web/wasm/fw/public/p4-hello-ptable.bin", "--app", &app, "--max-seconds", seconds];
    if let Some(c) = card { args.extend([if rw { "--sd-rw" } else { "--sd" }, c.to_str().unwrap()]); }
    args.extend(extra);
    run(BIN_P4, &args)
}

/// Long raw sector transfers through IDF's driver (`examples/sd_card-p4-sectors`): 64 and 128
/// sectors with CMD25 and CMD18, where the driver refills its four DMA descriptors from its
/// interrupt handler and the host sends the auto-stop; a misaligned buffer split into CMD17s; a
/// read past the end refused by the driver; and a card that programs for 2 ms after each write,
/// which the driver waits out polling CMD13.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn sd_card_sectors_p4() {
    let card = tmp("sdsectors-p4.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let r = p4_sd_firmware("p4-sdsectors", Some(&card), true, "1", &["--sd-prg-us", "2000"]);
    for line in ["sectors 64: write 0x0 in ", "read 0x0 in ", "sectors 128: write 0x0, read 0x0, same 1", "sectors 64 misaligned: read 0x0, same 1",
                 "sectors past the end: read 0x104", "status: 0x0", "Card unmounted"] {
        assert!(r.stdout.contains(line), "missing {line:?} in:\n{}", r.stdout);
    }
    let write_us: u64 = r.stdout.split("sectors 64: write 0x0 in ").nth(1).and_then(|t| t.split(' ').next()).and_then(|n| n.parse().ok()).unwrap();
    assert!(write_us >= 2000, "the write took {write_us} us, less than the card's programming time");
    assert_eq!(r.stdout.matches(", same 1").count(), 3, "every transfer read back what was written:\n{}", r.stdout);
    expect_text("sdcard-sectors-p4.console.txt", &r.stdout);
    expect_u64("sdcard-sectors-p4.insns", r.insns);
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["NIHAO.TXT", "FOO.TXT"]);
}

#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn sd_card_p4() {
    let card = tmp("sdcard-p4.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let r = p4_sdcard(Some(&card), true, "1");
    assert!(r.stdout.contains("Read from file: 'Nihao SIMSD!'") && r.stdout.contains("Card unmounted"), "the example did not finish:\n{}", r.stdout);
    expect_text("sdcard-p4.console.txt", &r.stdout);
    expect_u64("sdcard-p4.insns", r.insns);
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    let want: Vec<(String, Vec<u8>)> = vec![("NIHAO.TXT".into(), b"Nihao SIMSD!\n".to_vec()), ("FOO.TXT".into(), b"Hello SIMSD!\n".to_vec())];
    assert_eq!(files, want, "the files the example left on the card");
}

/// The same sdmmc example built for rev >= 3 (`examples/sd_card-p4/sdkconfig.defaults.rev3`), on
/// the rev >= 3 model: the same card, files and SD bus; as on a Waveshare ESP32-P4-WIFI6 with a v3.2
/// chip.
#[test] #[ignore = "needs the ESP32-P4 rev 3 mask ROM ELF"]
fn sd_card_p4_rev3() {
    let card = tmp("sdcard-p4-rev3.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let r = p4_sd_firmware_on("esp32p4_rev300", "p4-sdcard-rev3", Some(&card), true, "1", &[]);
    assert!(r.stdout.contains("boot: chip revision: v3.1") && r.stdout.contains("Read from file: 'Nihao SIMSD!'") && r.stdout.contains("Card unmounted"), "the example did not finish:\n{}", r.stdout);
    expect_text("sdcard-p4-rev3.console.txt", &r.stdout);
    expect_u64("sdcard-p4-rev3.insns", r.insns);
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    let want: Vec<(String, Vec<u8>)> = vec![("NIHAO.TXT".into(), b"Nihao SIMSD!\n".to_vec()), ("FOO.TXT".into(), b"Hello SIMSD!\n".to_vec())];
    assert_eq!(files, want, "the files the example left on the card");
}

/// IDF's USB mass-storage example on the P4 (`examples/usb_msc-p4`), the card in its socket and a
/// host on its high-speed USB port (`host.txt`): enumeration, the card's capacity, raw blocks
/// written and read back, a FAT32 file written in 64 KiB chunks and read back, an eject that
/// hands the card to the example's application (TEST UNIT READY: MEDIUM NOT PRESENT), the
/// application writing README.MD (`console.txt`) and exposing the card again, the host reading
/// that file, suspend, resume and unplug. Pinned: the console, the host's log with its emulated
/// times, the instruction count, and what is on the card afterwards.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn usb_msc_p4() {
    let card = tmp("usbmsc-p4.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let rom = rom("esp32p4_rev0");
    let r = run(BIN_P4, &["--rom", rom.to_str().unwrap(), "--flash-mb", "4", "--bootloader", &fetched("p4-usbmsc-bootloader.bin"),
        "--ptable", &fetched("p4-usbmsc-ptable.bin"), "--app", &fetched("p4-usbmsc.bin"), "--sd-rw", card.to_str().unwrap(),
        "--script", "examples/usb_msc-p4/console.txt", "--usb-host", "examples/usb_msc-p4/host.txt", "--max-seconds", "2"]);
    let host: String = r.stderr.lines().filter(|l| l.starts_with("[usb-host]")).map(|l| format!("{l}\n")).collect();
    for line in ["port reset: High speed", "device 303a:4002", "interface 0: class 08/06/50, endpoints 01 (512 bytes) 81 (512 bytes)",
                 "READ CAPACITY: 131072 blocks of 512 bytes", "verify 16 blocks at 131056: all a5", "fat-read FILE0001.BIN: 1048576 bytes",
                 "matches what was written", "TEST UNIT READY: sense 2/3a/00 (MEDIUM NOT PRESENT)", "root: FILE0001.BIN (1048576), README.MD (379)", "script done"] {
        assert!(host.contains(line), "missing {line:?} in the host's log:\n{host}");
    }
    assert!(r.stdout.contains("TinyUSB Driver installed on port 1") && r.stdout.contains("README.MD doesn't exist yet, creating"), "{}", r.stdout);
    expect_text("usbmsc-p4.console.txt", &r.stdout);
    expect_text("usbmsc-p4.host.txt", &host);
    expect_u64("usbmsc-p4.insns", r.insns);
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["FILE0001.BIN", "README.MD"]);
    assert!(files[0].1 == esp_soc::usb_host::fat32::file_bytes("FILE0001.BIN", 1 << 20), "the file on the card is the one the host wrote");
    assert!(String::from_utf8_lossy(&files[1].1).starts_with("Mass Storage Devices are one of the most common USB devices."));
    let image = std::fs::read(&card).unwrap();
    assert!(image[131056 * 512..131072 * 512].iter().all(|&b| b == 0xa5), "the raw blocks the host wrote");
}

/// The example against the faults a host meets (examples/usb_msc-p4/faults.txt): a command that
/// times out mid-transfer and the port reset Linux's usb-storage recovers with, a port reset after
/// an eject (tud_mount_cb takes the card back from the application), and VBUS lost mid-write
/// (tud_umount_cb gives it to the application).
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn usb_msc_p4_faults() {
    let card = tmp("usbmsc-p4-faults.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let rom = rom("esp32p4_rev0");
    let r = run(BIN_P4, &["--rom", rom.to_str().unwrap(), "--flash-mb", "4", "--bootloader", &fetched("p4-usbmsc-bootloader.bin"),
        "--ptable", &fetched("p4-usbmsc-ptable.bin"), "--app", &fetched("p4-usbmsc.bin"), "--sd-rw", card.to_str().unwrap(),
        "--usb-host", "examples/usb_msc-p4/faults.txt", "--max-seconds", "3"]);
    let host: String = r.stderr.lines().filter(|l| l.starts_with("[usb-host]")).map(|l| format!("{l}\n")).collect();
    for line in ["command aborted after 5 ms", "port reset", "failed, going on: timeout", "verify 240 blocks at 130000: all 5a", "ejected",
                 "device reset, configuration 1 restored", "no device on the port", "failed, going on: device disconnected",
                 "root: FILE0002.BIN (0)", "script done"] {
        assert!(host.contains(line), "missing {line:?} in the host's log:\n{host}");
    }
    // boot, enumeration, eject, the port reset, VBUS lost, attached again, the final unplug
    let owner: Vec<&str> = r.stdout.lines().filter_map(|l| l.split("Storage mounted to application: ").nth(1)).collect();
    assert_eq!(owner, ["Yes", "No", "Yes", "No", "Yes", "No", "Yes"], "{}", r.stdout);
    assert!(r.stdout.contains("storage exposed over USB: Yes"), "{}", r.stdout);
    // the cut file: an entry of size 0 and no cluster, its clusters allocated in the FAT
    let image = std::fs::read(&card).unwrap();
    let v = &image[2048 * 512..];
    let (reserved, fat_sectors) = (u16::from_le_bytes([v[14], v[15]]) as usize, u32::from_le_bytes(v[36..40].try_into().unwrap()) as usize);
    let fat = &v[reserved * 512..(reserved + fat_sectors) * 512];
    let used = fat.as_chunks::<4>().0.iter().skip(3).filter(|&&e| u32::from_le_bytes(e) & 0x0fff_ffff != 0).count();
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    assert!(files.iter().any(|f| f.0 == "FILE0002.BIN" && f.1.is_empty()), "{:?}", files.iter().map(|f| (&f.0, f.1.len())).collect::<Vec<_>>());
    assert!(used > 0, "the clusters the cut file was given are still allocated");
    expect_text("usbmsc-p4-faults.console.txt", &r.stdout);
    expect_text("usbmsc-p4-faults.host.txt", &host);
    expect_u64("usbmsc-p4-faults.insns", r.insns);
}

/// `--max-insns` bounds the host's script as it bounds a run: the script stops at the limit and
/// the run ends there.
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn usb_host_script_counts_against_max_insns() {
    let card = tmp("usbmsc-p4-insns.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let rom = rom("esp32p4_rev0");
    let r = run(BIN_P4, &["--rom", rom.to_str().unwrap(), "--flash-mb", "4", "--bootloader", &fetched("p4-usbmsc-bootloader.bin"),
        "--ptable", &fetched("p4-usbmsc-ptable.bin"), "--app", &fetched("p4-usbmsc.bin"), "--sd-rw", card.to_str().unwrap(),
        "--usb-host", "examples/usb_msc-p4/host.txt", "--max-insns", "20000000", "--max-seconds", "2"]);
    assert!(r.stderr.contains("failed: the run's instruction limit"), "{}", r.stderr);
    assert!(r.stderr.contains("[emu] stop: MaxInsns — core0 20000000 +"), "{}", r.stderr);
}

/// The same firmware with an unformatted card (FatFs finds no volume and the example does not
/// format) and with an empty socket (every command times out).
#[test] #[ignore = "needs the ESP32-P4 mask ROM ELF"]
fn sd_card_p4_unformatted_and_absent() {
    let card = tmp("sdcard-blank.img");
    std::fs::File::create(&card).unwrap().set_len(64 << 20).unwrap();
    let r = p4_sdcard(Some(&card), false, "1");
    assert!(r.stdout.contains("vfs_fat_sdmmc: failed to mount card (13)") && r.stdout.contains("example: Failed to mount filesystem."), "{}", r.stdout);
    assert!(std::fs::read(&card).unwrap().iter().all(|&b| b == 0), "copy-on-write leaves the image alone");
    let r = p4_sdcard(None, false, "1");
    assert!(r.stdout.contains("example: Failed to initialize the card (ESP_ERR_TIMEOUT)"), "{}", r.stdout);
}

/// The IEEE 802.15.4 energy scanner on the Waveshare ESP32-C6-LCD-1.47 (its owner's firmware,
/// not in this repository): `ENERGY_SCAN_DIR` points at the built project. Pins the console and
/// the counts of energy scans, display writes and LED updates the board model reports.
#[test] #[ignore = "set ENERGY_SCAN_DIR=/path/to/energy_scan (built for esp32c6); needs the ESP32-C6 mask ROM ELF"]
fn external_energy_scan_c6() {
    let dir = std::env::var("ENERGY_SCAN_DIR").expect("ENERGY_SCAN_DIR=/path/to/energy_scan is required for this test");
    let b = format!("{}/build", dir); let rom = rom("esp32c6_rev0");
    let r = run(BIN_C6, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--board", "waveshare-c6-lcd147", "--no-dump",
        "--bootloader", &format!("{b}/bootloader/bootloader.bin"), "--ptable", &format!("{b}/partition_table/partition-table.bin"),
        "--app", &format!("{b}/energy_scan.bin"), "--elf", &format!("{b}/energy_scan.elf"), "--max-seconds", "4"]);
    assert!(r.stdout.contains("libbtbb version"), "the PHY did not come up:\n{}", r.stdout);
    assert!(!r.stdout.contains("Guru Meditation"), "the app panicked:\n{}", r.stdout);
    let scans: u64 = r.stderr.lines().find(|l| l.starts_with("[emu] 802.15.4:")).and_then(|l| l.split_whitespace().nth(2)).and_then(|n| n.parse().ok()).unwrap_or(0);
    assert!(scans >= 50, "too few energy scans: {}\n{}", scans, r.stderr);
    let lcd = r.stderr.lines().find(|l| l.starts_with("[emu] lcd147:")).unwrap_or("");
    assert!(lcd.contains("RAMWR") && lcd.contains("updates"), "no board report:\n{}", r.stderr);
    expect_text("energy-scan-c6.console.txt", &r.stdout);
    expect_u64("energy-scan-c6.insns", r.insns);
}

/// A stock IDF example built for the S3 (examples/usb-sd-s3/README.md): the project directory
/// from `var`, its app `name`, and the run's extra arguments.
fn s3_example(var: &str, name: &str, flash_mb: &str, extra: &[&str]) -> Run {
    let dir = std::env::var(var).unwrap_or_else(|_| panic!("{var}=/path/to/the example project (built for esp32s3) is required for this test"));
    let b = format!("{dir}/build"); let rom = rom("esp32s3_rev0");
    let mut args = vec!["--rom".to_string(), rom.to_str().unwrap().to_string(), "--board".into(), "none".into(), "--boot".into(), "rom".into(), "--no-dump".into(),
        "--flash-mb".into(), flash_mb.into(), "--bootloader".into(), format!("{b}/bootloader/bootloader.bin"),
        "--ptable".into(), format!("{b}/partition_table/partition-table.bin"), "--app".into(), format!("{b}/{name}.bin")];
    args.extend(extra.iter().map(|s| s.to_string()));
    run(BIN, &args.iter().map(|s| s.as_str()).collect::<Vec<_>>())
}

fn usb_host_log(r: &Run) -> String { r.stderr.lines().filter(|l| l.starts_with("[usb-host]")).map(|l| format!("{l}\n")).collect() }

/// IDF's sdmmc example on the S3: slot 1 routed through the GPIO matrix to the example's pins,
/// four lines, FatFs on the card; the files it leaves are read back from the image.
#[test] #[ignore = "set S3_SDMMC_DIR=/path/to/sdmmc (IDF v5.5.4 examples/storage/sd_card/sdmmc built for esp32s3); needs the ESP32-S3 mask ROM ELF"]
fn external_s3_sdmmc() {
    let card = tmp("sdcard-s3.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let r = s3_example("S3_SDMMC_DIR", "sd_card", "2", &["--sd-rw", card.to_str().unwrap(), "--max-seconds", "1"]);
    for line in ["Using SDMMC peripheral", "SSR: bus_width=4", "Read from file: 'Nihao SIMSD!'", "Card unmounted"] {
        assert!(r.stdout.contains(line), "missing {line:?} in:\n{}", r.stdout);
    }
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    let want: Vec<(String, Vec<u8>)> = vec![("NIHAO.TXT".into(), b"Nihao SIMSD!\n".to_vec()), ("FOO.TXT".into(), b"Hello SIMSD!\n".to_vec())];
    assert_eq!(files, want, "the files the example left on the card");
}

/// IDF's tusb_serial_device example on the S3: TinyUSB takes the internal PHY from
/// USB-Serial-JTAG, the host enumerates it at full speed and the CDC-ACM port echoes a line.
#[test] #[ignore = "set S3_TUSB_SERIAL_DIR=/path/to/tusb_serial_device (IDF v5.5.4, built for esp32s3); needs the ESP32-S3 mask ROM ELF"]
fn external_s3_usb_cdc() {
    let r = s3_example("S3_TUSB_SERIAL_DIR", "tusb_serial_device", "2", &["--usb-host", "examples/usb-sd-s3/cdc.txt", "--max-seconds", "1"]);
    let host = usb_host_log(&r);
    for line in ["port reset: Full speed", "device 303a:4001", "EP0 64 bytes", "interface 1: class 0a/00/00, endpoints 02 (64 bytes) 82 (64 bytes)",
                 "CDC: sent \"hello from the host\"", "CDC: 21 bytes received", "script done"] {
        assert!(host.contains(line), "missing {line:?} in the host's log:\n{host}");
    }
    assert!(r.stdout.contains("Line state changed on channel 0: DTR:1, RTS:1") && r.stdout.contains("|hello from the h|"), "{}", r.stdout);
}

/// IDF's tusb_msc example with its SD card storage on the S3: both blocks at once, the card
/// exposed over USB mass storage, a FAT32 file written and read back by the host.
#[test] #[ignore = "set S3_TUSB_MSC_SD_DIR=/path/to/tusb_msc (IDF v5.5.4, CONFIG_EXAMPLE_STORAGE_MEDIA_SDMMC=y, built for esp32s3); needs the ESP32-S3 mask ROM ELF"]
fn external_s3_usb_msc_sd() {
    let card = tmp("usbmsc-s3.img");
    sd_image::fat32(&card, 64 << 20, 512, "").unwrap();
    let r = s3_example("S3_TUSB_MSC_SD_DIR", "tusb_msc", "4", &["--sd-rw", card.to_str().unwrap(), "--usb-host", "examples/usb-sd-s3/msc-sd.txt", "--max-seconds", "2"]);
    let host = usb_host_log(&r);
    for line in ["port reset: Full speed", "device 303a:4002", "interface 0: class 08/06/50, endpoints 01 (64 bytes) 81 (64 bytes)",
                 "READ CAPACITY: 131072 blocks of 512 bytes", "fat-read FILE0001.BIN: 262144 bytes", "matches what was written", "verify 16 blocks at 131056: all a5", "script done"] {
        assert!(host.contains(line), "missing {line:?} in the host's log:\n{host}");
    }
    let files = sd_image::Volume::open(&card).unwrap().root_files();
    assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["FILE0001.BIN"]);
    assert!(files[0].1 == esp_soc::usb_host::fat32::file_bytes("FILE0001.BIN", 1 << 18), "the file on the card is the one the host wrote");
}

/// AWTRIX 3 on the Ulanzi TC001 (the stock release image, not in this repository): `AWTRIX_FLASH`
/// is a 4 MB flash image of its bootloader, partitions, boot_app0 and firmware. With no network
/// configured it starts its access point and shows "AP MODE", drawn through RMT and the zigzag map.
#[test] #[ignore = "set AWTRIX_FLASH=/path/to/awtrix-flash.bin (4 MB image); needs the ESP32 ECO3 mask ROM ELF"]
fn external_awtrix_tc001() {
    let flash = std::env::var("AWTRIX_FLASH").expect("AWTRIX_FLASH=/path/to/awtrix-flash.bin is required for this test");
    let rom = rom("esp32_rev300");
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "ulanzi-tc001", "--boot", "rom", "--no-dump",
        "--flash-image", &flash, "--flash-mb", "4", "--net", "none", "--max-seconds", "10"]);
    assert!(r.stdout.contains("Framebuffer_GFX::begin Width: 32 Height: 8") && r.stdout.contains("AP mode."), "{}", r.stdout);
    let tc = r.stderr.lines().find(|l| l.starts_with("[emu] ulanzi-tc001:")).unwrap_or_else(|| panic!("no board report:\n{}", r.stderr));
    let n = |after: &str| tc.split(after).next().and_then(|s| s.split_whitespace().last()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    assert!(n(" matrix frames") >= 100 && n(" of 256 LEDs lit") >= 40, "{tc}");
}

/// `examples/m5stack-basic` (M5Unified 0.3.1 on Arduino-ESP32 3.3.8): `M5STACK_BASIC_DIR` is its
/// `arduino-cli --output-dir`. The board number, the IP5306's registers and the pixels are what an M5Stack
/// Basic printed; then the three buttons.
#[test] #[ignore = "set M5STACK_BASIC_DIR=/path/to/build of examples/m5stack-basic; needs the ESP32 ECO3 mask ROM ELF"]
fn external_m5stack_basic() {
    let dir = std::env::var("M5STACK_BASIC_DIR").expect("M5STACK_BASIC_DIR=/path/to/build of examples/m5stack-basic is required for this test");
    let file = |suffix: &str| format!("{dir}/m5stack-basic.ino.{suffix}");
    let (rom, examples) = (rom("esp32_rev300"), concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/m5stack-basic"));
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "m5stack-basic", "--boot", "rom", "--no-dump",
        "--bootloader", &file("bootloader.bin"), "--ptable", &file("partitions.bin"), "--app", &file("bin"),
        "--script", &format!("{examples}/buttons.txt"), "--max-seconds", "5"]);
    let sketch: String = r.stdout.lines().skip_while(|l| !l.starts_with("board=")).map(|l| format!("{l}\n")).collect();
    assert_eq!(sketch, std::fs::read_to_string(format!("{examples}/expected.txt")).unwrap(), "{}", r.stderr);
}

/// Espressif's factory ESP-AT v2.0.0.0 image for ESP32-WROOM-32 (built on ESP-IDF v3.3, not in
/// this repository): `WROOM32_AT_FLASH` points at the 4 MiB `factory_WROOM-32.bin` image. Boots
/// from the ECO3 mask ROM through the v3.3 bootloader into `ota_0` at `0x100000` (using legacy
/// FRC2 for `esp_timer`), prints `ready` on UART1 (GPIO 17 TX / GPIO 16 RX), answers CRLF-terminated
/// `AT` and `AT+GMR` (`--script-uart-crlf`), joins the virtual access point (`AT+CWMODE=1`, `AT+CWJAP`),
/// and completes a `--net nat` TCP session (`AT+CIPSTART`, `AT+CIPSEND`, `+IPD`, `AT+CIPCLOSE`) that
/// reaches the `FD_ISSET(-1, &readfds)` unmapped PIF zero-read at `pc=0x40124b88` (`0x5ffb_580c`, 13 reads).
#[test] #[ignore = "set WROOM32_AT_FLASH=/path/to/factory_WROOM-32.bin (4 MB image); needs the ESP32 ECO3 mask ROM ELF"]
fn external_wroom32_esp_at() {
    use std::io::{Read, Write};
    let flash = std::env::var("WROOM32_AT_FLASH").expect("WROOM32_AT_FLASH=/path/to/factory_WROOM-32.bin is required for this test");
    let rom = rom("esp32_rev300");
    // Guest lwIP routes 127.0.0.1 on its internal loopback before Wi-Fi; bind the host's routed IPv4 address.
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    probe.connect("192.0.2.1:9").unwrap();
    let host_ip = probe.local_addr().unwrap().ip();
    assert!(!host_ip.is_loopback(), "non-loopback host IPv4 interface required for --net nat");
    let listener = std::net::TcpListener::bind((host_ip, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut conn, _)) = listener.accept() else { return };
        let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        let _ = conn.write_all(b"220 esp32sim\r\n");
        let (mut buf, mut got) = ([0u8; 64], Vec::new());
        while !got.ends_with(b"\r\n") {
            match conn.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => got.extend_from_slice(&buf[..n]) }
        }
        let _ = conn.write_all(b"250 ok\r\n");
        let _ = tx.send(got);
        let _ = conn.read(&mut buf);
    });
    let script = tmp("wroom32-at.txt");
    std::fs::write(&script, format!(
        "1.0 uart1 AT\n1.3 uart1 AT+GMR\n1.6 uart1 AT+CWMODE=1\n\
         2.0 uart1 AT+CWJAP=\"esp32sim\",\"esp32sim-pass\"\n7.5 uart1 AT+CIFSR\n\
         8.0 uart1 AT+CIPSTART=\"TCP\",\"{host_ip}\",{port}\n\
         9.5 uart1 AT+CIPSEND=6\n9.9 uart1 PING\n11.0 uart1 AT+CIPCLOSE\n11.5 stop\n")).unwrap();
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "wroom32", "--boot", "rom", "--no-dump",
        "--log-periph", "--console", "all", "--console-prefix", "--flash-image", &flash,
        "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "nat",
        "--script", script.to_str().unwrap(), "--script-uart-crlf", "--max-seconds", "12"]);
    for want in ["boot: ESP-IDF v3.3 2nd stage bootloader", "[uart0] 2.0.0", "[uart1] ready", "[uart1] Bin version:2.0.0(WROOM-32)",
                 "[uart1] SDK version:v3.3", "[uart1] WIFI CONNECTED", "[uart1] WIFI GOT IP", "[uart1] +CIFSR:STAIP,\"10.0.2.15\"",
                 "[uart1] CONNECT", "[uart1] +IPD,14:220 esp32sim", "[uart1] SEND OK", "[uart1] +IPD,8:250 ok", "[uart1] CLOSED"] {
        assert!(r.stdout.contains(want), "missing {want:?} in:\n{}\n{}", r.stdout, r.stderr);
    }
    let got = rx.recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_else(|_| panic!("TCP listener received no payload:\n{}\n{}", r.stdout, r.stderr));
    assert_eq!(got, b"PING\r\n");
    assert!(r.stderr.contains("[periph] unmapped PIF read at 0x5ff") && r.stderr.contains("pc=0x40124b88")
        && r.stderr.contains("[periph] unmapped PIF zero-reads:"), "missing zero-read log in:\n{}", r.stderr);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "{}\n{}", r.stdout, r.stderr);
}

/// The WiFi station (`examples/c6-wifi-station`, built with ESP-IDF 5.5.4 for each chip with the
/// emulator's default network and no display, `sdkconfig.ci.defaults`): the unmodified WiFi
/// library scans, finds the virtual access point, joins it through the WPA2 four-way handshake,
/// takes a DHCP lease and gets five of five gateway pings answered. The station's own lines are
/// the same on every chip and are what the board prints against a real network; the console and
/// the instruction count pin the run bit for bit, and the end-of-run counts pin the radio traffic
/// and the interrupts (on the C3 and C6 the instruction count is the cycle count, so a change in
/// the WiFi model's timing shows only in the interrupt count). This is the bar for changes to the
/// WiFi model.
fn wifi_station(chip: &str, bin: &str, rom_name: &str, extra: &[&str]) {
    let rom = rom(rom_name);
    let mut args = vec!["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--console", "usb", "--no-dump"];
    let (bl, pt, app) = (format!("{FW}/{chip}-wifi-bootloader.bin"), format!("{FW}/{chip}-wifi-ptable.bin"), format!("{FW}/{chip}-wifi_station.bin"));
    args.extend(["--bootloader", &bl, "--ptable", &pt, "--app", &app, "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none", "--max-seconds", "14"]);
    args.extend(extra);
    let r = run(bin, &args);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("assert failed"), "the app panicked:\n{}", r.stdout);
    let station: String = r.stdout.lines().filter_map(|l| l.split_once("station: ").map(|(_, rest)| rest.trim_end_matches("\u{1b}[0m"))).map(|l| format!("{l}\n")).collect();
    assert!(station.contains("GOT_IP ip=10.0.2.15") && station.contains("PING done sent=5 received=5"), "the station did not get through:\n{}\n{}", station, r.stderr);
    expect_text(&format!("wifi-station-{chip}.station.txt"), &station);
    expect_text(&format!("wifi-station-{chip}.console.txt"), &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[emu] wifi:") || l.starts_with("[emu] net:"))).map(|l| format!("{l}\n")).collect();
    expect_text(&format!("wifi-station-{chip}.report.txt"), &report);
    expect_u64(&format!("wifi-station-{chip}.insns"), r.insns);
}

#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn wifi_station_s3() { wifi_station("s3", BIN, "esp32s3_rev0", &["--board", "none"]); }

#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF"]
fn wifi_station_c3() { wifi_station("c3", BIN_C3, "esp32c3_rev3", &[]); }

/// The committed image, no ELF and no stub: the PHY blob's baseband calibration (`bb_init`) runs
/// to completion against the modelled baseband status fields (docs/esp32c6.md, #203).
#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF"]
fn wifi_station_c6() { wifi_station("c6", BIN_C6, "esp32c6_rev0", &[]); }

/// The same station on the ESP32-S31 of the ESP-Mosaico (`--board mosaico`): built with ESP-IDF
/// v6.1 by `tools/fetch-s31-firmware.sh` (`s31-wifi-*`, committed in `esp32s31/firmware`), the
/// console on USB Serial/JTAG. The unmodified v6.1 WiFi library scans, joins the virtual access
/// point through the WPA2 four-way handshake, takes the DHCP lease and pings the gateway five
/// times. Pinned: the station's own lines (the console and the counts are not pinned yet, so a
/// timing change in the S31 WiFi model does not fail this test unless the station's lines move).
#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn wifi_station_s31_mosaico() {
    let rom = rom("esp32s31_rev0"); let fw = "esp32s31/firmware";
    let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--board", "mosaico", "--console", "usb", "--no-dump",
        "--bootloader", &format!("{fw}/s31-wifi-bootloader.bin"), "--ptable", &format!("{fw}/s31-wifi-ptable.bin"), "--app", &format!("{fw}/s31-wifi_station.bin"),
        "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none", "--max-seconds", "14"]);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "the app panicked:\n{}", r.stdout);
    let station: String = r.stdout.lines().filter_map(|l| l.split_once("station: ").map(|(_, rest)| rest.trim_end_matches("\u{1b}[0m"))).map(|l| format!("{l}\n")).collect();
    assert!(station.contains("CONNECTED channel=6 bssid=02:53:49:4d:00:01") && station.contains("GOT_IP ip=10.0.2.15 mask=255.255.255.0 gw=10.0.2.2")
        && station.contains("PING done sent=5 received=5"), "the station did not get through:\n{}\n{}", station, r.stderr);
    expect_text("wifi-station-s31.station.txt", &station);
}

/// The S31 without a board and with a flash size other than the hello image's 2 MiB: the
/// devkit W25Q part follows `--flash-mb` (JEDEC 0xef4018 at 16 MiB), so IDF finds a flash clock
/// source and hello_world prints. Before, any size but 2 left the flash part unset and IDF
/// aborted with "Target frequency 80MHz higher than src 6MHz".
#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn hello_s31_flash_16mb() {
    let rom = rom("esp32s31_rev0"); let fw = "esp32s31/firmware";
    let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "16", "--console", "uart0", "--no-dump",
        "--bootloader", &format!("{fw}/s31-hello-bootloader.bin"), "--ptable", &format!("{fw}/s31-hello-ptable.bin"), "--app", &format!("{fw}/s31-hello_world.bin"),
        "--max-seconds", "2"]);
    assert!(r.stdout.contains("Hello world!") && !r.stdout.contains("abort()"), "{}\n{}", r.stdout, r.stderr);
    // IDF reads the 16 MiB part and, as on hardware, keeps the image header's 2 MB.
    assert!(r.stdout.contains("Detected size(16384k)"), "the app did not detect 16 MiB of flash:\n{}", r.stdout);
}

/// The ESP-Mosaico's keys, motor and magnetometers as the esp-mosaico-bsp drives them
/// (`examples/mosaico-board`, IDF v6.1, `esp32s31/firmware/s31-mosaico-board.bin`): a script
/// presses the AI button (GPIO 7) and the Boot key (GPIO 61) and the firmware sees both edges;
/// the vibration motor (GPIO 8) runs from LEDC PWM (60 %, then 100 %) and then as a plain GPIO,
/// and the board report counts the two runs; espressif/bmm150 1.1.0 finds both BMM150s (0x11,
/// 0x12), initialises them and reads the Earth-like field at rest. With `--imu-motion 1` the
/// field read later has turned with the board and kept its magnitude; without it, it has not.
fn mosaico_board(motion: &str) -> (String, String) {
    let rom = rom("esp32s31_rev0"); let fw = "esp32s31/firmware";
    let script = tmp(&format!("mosaico-keys-{motion}.txt"));
    std::fs::write(&script, "3.0 press ai 150\n3.5 press boot 150\n").unwrap();
    let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--board", "mosaico", "--console", "usb", "--no-dump",
        "--bootloader", &format!("{fw}/s31-wifi-bootloader.bin"), "--ptable", &format!("{fw}/s31-hello-ptable.bin"), "--app", &format!("{fw}/s31-mosaico-board.bin"),
        "--script", script.to_str().unwrap(), "--imu-motion", motion, "--max-seconds", "11"]);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "the app panicked:\n{}", r.stdout);
    let board: String = r.stdout.lines().filter_map(|l| l.split_once("board: ").map(|(_, rest)| format!("{rest}\n"))).collect();
    let report = r.stderr.lines().find(|l| l.starts_with("[emu] mosaico: motor")).unwrap_or_else(|| panic!("no motor report:\n{}", r.stderr)).to_string();
    (board, report)
}

#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn mosaico_board_s31() {
    let (rest, report) = mosaico_board("0");
    for want in ["KEYS ai=1 boot=1", "KEY ai pressed", "KEY ai released", "KEY boot pressed", "KEY boot released", "MOTOR pwm init ESP_OK",
        "MAG0 addr=0x11 chip_id=0x32 init=0 drdy=1", "MAG1 addr=0x12 chip_id=0x32 init=0 drdy=1",
        "MAG0 rest r=0 x=20 y=0 z=-40 |B|=45 uT", "MAG1 later r=0 x=20 y=0 z=-40 |B|=45 uT", "DONE"] {
        assert!(rest.contains(want), "missing {want:?}:\n{rest}");
    }
    let (starts, ms): (u64, u64) = report.split_once("motor off, ").and_then(|(_, r)| r.split_once(" ms on")).and_then(|(r, _)| r.split_once(" starts, "))
        .and_then(|(s, m)| Some((s.parse().ok()?, m.parse().ok()?))).unwrap_or_else(|| panic!("{report}"));
    assert!(starts == 2 && (550..=650).contains(&ms) && report.ends_with("PWR_SW released"), "{report}");
    let (moving, _) = mosaico_board("1");
    assert!(moving.contains("MAG0 rest r=0 x=20 y=0 z=-40 |B|=45 uT"), "{moving}");
    let later = moving.lines().find(|l| l.starts_with("MAG0 later")).unwrap();
    assert!(!later.contains("x=20 y=0 z=-40") && later.ends_with("|B|=45 uT"), "{later}");
    expect_text("mosaico-board-s31.board.txt", &moving);
}

/// The page's ESP-Mosaico demo (`web/wasm/fw/s31-mosaico.json`, `examples/mosaico-demo`, IDF v6.1
/// with esp-mosaico-bsp `841f6245`; built and pinned by `tools/fetch-s31-firmware.sh`): the BSP
/// brings up the CO5300 over GP-SPI2 in QSPI mode with LVGL 9 and TE-synchronised full frames, the
/// CST9220, the BMI270 and both BMM150, and the keys through iot_button. With the board's scripted
/// motion, a touch reaches LVGL, the AI button pulses the motor through LEDC and recolours the UI,
/// the Boot key turns to the sensor page and back. The BSP's 3.3 V soft start (an LEDC fade, waited
/// for with its end interrupt) runs at its default 50 ms. Pinned: the demo's lines, the last frame,
/// the instruction count.
#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn mosaico_demo_s31() {
    let rom = rom("esp32s31_rev0");
    let (script, png) = (tmp("mosaico-demo.txt"), tmp("mosaico-demo.png"));
    std::fs::write(&script, "4.5 touch 300 200 1\n4.8 touch 300 200 0\n5.0 press ai 150\n5.5 press boot 150\n6.5 press boot 150\n").unwrap();
    let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--board", "mosaico", "--no-dump",
        "--bootloader", &format!("{FW}/s31-mosaico-demo-bootloader.bin"), "--ptable", &format!("{FW}/s31-mosaico-demo-ptable.bin"), "--app", &format!("{FW}/s31-mosaico-demo.bin"),
        "--script", script.to_str().unwrap(), "--imu-motion", "1", "--tft-png", png.to_str().unwrap(), "--max-seconds", "7.5"]);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "the app panicked:\n{}", r.stdout);
    // The BSP's stock 3.3 V soft start: an LEDC fade the app waits for (its end interrupt).
    assert!(r.stdout.contains("VCC_3V3 power on: VCC_PW GPIO60 ramped to 0 over 50 ms"), "{}", r.stdout);
    let demo: String = r.stdout.lines().filter_map(|l| l.split_once("demo: ").map(|(_, rest)| format!("{rest}\n"))).collect();
    for want in ["sensors imu=1 mag0=1 mag1=1", "ui up", "touch 1 at 300,200", "AI button 1: accent 1, motor pulse", "BOOT key 1: sensors page", "BOOT key 2: compass page"] {
        assert!(demo.contains(want), "missing {want:?}:\n{demo}");
    }
    assert!(r.stderr.contains("[emu] mosaico: CO5300") && r.stderr.contains("power on, reset released; 0 transactions dropped"), "{}", r.stderr);
    // esp_lcd_co5300 wakes the panel and turns it on; the BSP sets full brightness (0x51 = 0xFF).
    assert!(r.stderr.contains("pixels, display on, awake, brightness 255; power on"), "{}", r.stderr);
    assert!(r.stderr.contains("[emu] mosaico: motor off, 1 starts, 120 ms on"), "{}", r.stderr);
    expect_text("mosaico-demo-s31.demo.txt", &demo);
    expect_sha("mosaico-demo-s31.png.sha256", &std::fs::read(&png).unwrap());
    expect_u64("mosaico-demo-s31.insns", r.insns);
}

/// A tap shorter than the demo's read of the CST9220, then a press: a trackpad's tap-to-click on
/// the page sends the press and the release a few milliseconds apart. The demo reads the
/// controller only after INT has fallen. The tap's press is kept until it is read, so its release
/// takes a second read: INT has to fall again for it, or LVGL keeps the finger down and takes the
/// next press for a move (`touch 1` only). A tap dropped altogether would print `touch 1 at
/// 120,360`.
#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn mosaico_demo_s31_quick_tap_then_press() {
    let rom = rom("esp32s31_rev0");
    for tap_ms in [1, 5, 20] {
        let script = tmp(&format!("mosaico-quick-tap-{tap_ms}.txt"));
        std::fs::write(&script, format!("3.0 touch 300 200 1\n3.{tap_ms:03} touch 300 200 0\n3.8 touch 120 360 1\n4.1 touch 120 360 0\n")).unwrap();
        let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--board", "mosaico", "--no-dump",
            "--bootloader", &format!("{FW}/s31-mosaico-demo-bootloader.bin"), "--ptable", &format!("{FW}/s31-mosaico-demo-ptable.bin"), "--app", &format!("{FW}/s31-mosaico-demo.bin"),
            "--script", script.to_str().unwrap(), "--max-seconds", "4.6"]);
        assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "the app panicked:\n{}", r.stdout);
        let touches: Vec<&str> = r.stdout.lines().filter_map(|l| l.split_once("demo: ")).map(|(_, rest)| rest).filter(|l| l.starts_with("touch ")).collect();
        assert_eq!(touches, ["touch 1 at 300,200", "touch 2 at 120,360"], "a {tap_ms} ms tap, then a press:\n{}", r.stdout);
    }
}

/// The P4 with an ESP32-C6 co-processor on SDIO (`examples/esp-hosted-p4`): IDF's WiFi station
/// example on the P4, its WiFi through esp_wifi_remote and ESP-Hosted 2.12.13 to the unmodified
/// ESP-Hosted slave on the C6, whose radio joins the virtual access point. The P4 resets the C6
/// on GPIO 54, brings up the SDIO transport (CMD5/3/7/52/53, the INIT event and capabilities),
/// sends the WiFi RPCs, and takes a DHCP lease over the link. Pinned: both consoles in the order
/// the slices produced them, both chips' instruction counts, the C6's SDIO, WiFi and network
/// counts.
#[test] #[ignore = "needs the ESP32-P4 and ESP32-C6 mask ROM ELFs"]
fn hosted_p4() {
    let (rom_p4, rom_c6) = (rom("esp32p4_rev0"), rom("esp32c6_rev0"));
    let coproc = format!("c6:bootloader={},ptable={},app={},otadata={},rom={},stub=0x420bac5c=0",
        fetched("c6-hosted-bootloader.bin"), fetched("c6-hosted-ptable.bin"), fetched("c6-hosted-slave.bin"), fetched("c6-hosted-otadata.bin"), rom_c6.display());
    let r = run(BIN_P4, &["--rom", rom_p4.to_str().unwrap(), "--flash-mb", "2", "--no-dump",
        "--bootloader", &fetched("p4-hosted-bootloader.bin"), "--ptable", &fetched("p4-hosted-ptable.bin"), "--app", &fetched("p4-hosted-station.bin"),
        "--coproc", &coproc, "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none,epoch=1767225600", "--max-seconds", "4"]);
    assert!(r.stdout.contains("[c6] I (115) co-pro-main:                 ESP-Hosted-MCU Slave FW version :: 2.12.13"), "{}", r.stdout);
    assert!(r.stdout.contains("transport: Identified slave [esp32c6]") && r.stdout.contains("wifi station: got ip:10.0.2.15"), "{}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("Version mismatch"), "{}", r.stdout);
    expect_text("hosted-p4.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[c6]") || l.starts_with("[cosim]") || l.starts_with("[sdmmc]")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("hosted-p4.report.txt", &report);
    expect_u64("hosted-p4.insns", r.insns);
}

/// The same pair with the P4 at rev >= 3 (`examples/esp-hosted-p4/station`,
/// `sdkconfig.defaults.rev3`): esp32sim-p4 takes the rev >= 3 model from the bootloader, and the
/// co-simulation runs it with the same C6. As on a Waveshare ESP32-P4-WIFI6 with a v3.2 chip: the
/// SDIO transport, the slave identified, WiFi started; here the virtual access point gives the lease.
#[test] #[ignore = "needs the ESP32-P4 rev 3 and ESP32-C6 mask ROM ELFs"]
fn hosted_p4_rev3() {
    let (rom_p4, rom_c6) = (rom("esp32p4_rev300"), rom("esp32c6_rev0"));
    let coproc = format!("c6:bootloader={},ptable={},app={},otadata={},rom={},stub=0x420bac5c=0",
        fetched("c6-hosted-bootloader.bin"), fetched("c6-hosted-ptable.bin"), fetched("c6-hosted-slave.bin"), fetched("c6-hosted-otadata.bin"), rom_c6.display());
    let r = run(BIN_P4, &["--rom", rom_p4.to_str().unwrap(), "--flash-mb", "2", "--no-dump",
        "--bootloader", &fetched("p4-hosted-rev3-bootloader.bin"), "--ptable", &fetched("p4-hosted-ptable.bin"), "--app", &fetched("p4-hosted-rev3-station.bin"),
        "--coproc", &coproc, "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none,epoch=1767225600", "--max-seconds", "4"]);
    assert!(r.stdout.contains("boot: chip revision: v3.1") && r.stdout.contains("transport: Identified slave [esp32c6]") && r.stdout.contains("wifi station: got ip:10.0.2.15"), "{}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("Version mismatch"), "{}", r.stdout);
    expect_text("hosted-p4-rev3.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[c6]") || l.starts_with("[cosim]") || l.starts_with("[sdmmc]")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("hosted-p4-rev3.report.txt", &report);
    expect_u64("hosted-p4-rev3.insns", r.insns);
}

/// Scintilla (the Elka Synthex in integer C, GPL-3.0, joakimeriksson/esp32 `3a477c7`, scintilla-fm1's engine 0.3.2, directory
/// `scintilla-p4-lcd35`; licences in web/wasm/fw/public/p4-scintilla-NOTICE.txt) on
/// the model of Waveshare's ESP32-P4-WIFI6-Touch-LCD-3.5, with no C6 on the SDIO bus: Waveshare's
/// BSP 2.0.2 and LVGL 9 bring up the ST7796 over GPSPI2 and the AXI-GDMA, the FT5x06 on I2C1 and
/// the ES8311 on I2S1 and the AHB-GDMA. A4 (the thirteenth white key, at the panel's (290, 160)
/// under the firmware's landscape touch mapping) held for 0.6 s sounds at 220.5 Hz (Chunky Synth is an octave down); a tap on the
/// program display opens the patch picker. Pinned: the audio, the last frame, the instruction count.
#[test] #[ignore = "needs the ESP32-P4 rev 3 mask ROM ELF"]
fn scintilla_p4_lcd35() {
    let rom = rom("esp32p4_rev300");
    let (script, wav, png) = (tmp("scintilla.txt"), tmp("scintilla.wav"), tmp("scintilla.png"));
    std::fs::write(&script, "4.5 touch 290 160 1\n5.1 touch 290 160 0\n6.0 touch 23 179 1\n6.0 touch 23 179 0\n").unwrap();
    let r = run(BIN_P4, &["--rom", rom.to_str().unwrap(), "--board", "waveshare-p4-lcd35", "--flash-mb", "16", "--psram-mb", "32", "--no-dump",
        "--bootloader", &fetched("p4-scintilla-lcd35-bootloader.bin"), "--ptable", &fetched("p4-scintilla-lcd35-ptable.bin"), "--app", &fetched("p4-scintilla-lcd35.bin"),
        "--script", script.to_str().unwrap(), "--wav", wav.to_str().unwrap(), "--tft-png", png.to_str().unwrap(), "--max-seconds", "7"]);
    for line in ["boot: chip revision: v3.1", "audio: preset 0 Chunky Synth", "ble-midi: no co-processor answers, BLE MIDI off", "scintilla: ready"] {
        assert!(r.stdout.contains(line), "missing {line:?}:\n{}", r.stdout);
    }
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "{}", r.stdout);
    assert!(r.stderr.contains("[emu] p4-lcd35:") && r.stderr.contains("madctl=0xe8") && r.stderr.contains("amplifier on"), "{}", r.stderr);
    let data = std::fs::read(&wav).unwrap();
    let pcm: Vec<i16> = data[44..].as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)).collect();
    let onset = pcm.iter().position(|&v| v != 0).expect("the key sounds");
    assert!(onset > 3 * 44100, "sound before the key was touched, at sample {onset}");
    // the fundamental, by autocorrelation over 40 ms from 50 ms after the onset
    let w = &pcm[onset + 2205..onset + 2205 + 1764];
    let lag = (44100 / 1000..44100 / 100).max_by_key(|&l| w[..w.len() - l].iter().zip(&w[l..]).map(|(&a, &b)| a as i64 * b as i64).sum::<i64>()).unwrap();
    let hz = 44100.0 / lag as f64;
    // The key is A4; Chunky Synth sounds it an octave down, at 220.5 Hz as scintilla-fm1's engine
    // renders it on the host. (Before the P4's I2S read its own field layout, every second
    // sample was dropped and this measured 440.)
    assert!((hz - 220.5).abs() < 220.5 * 0.03, "the key sounds at {hz:.1} Hz");
    expect_sha("scintilla-p4-lcd35.wav.sha256", &data);
    expect_sha("scintilla-p4-lcd35.png.sha256", &std::fs::read(&png).unwrap());
    expect_u64("scintilla-p4-lcd35.insns", r.insns);
}

/// ESP-Hosted's raw throughput test on the same pair (`examples/esp-hosted-p4`, "Raw
/// throughput"), the SD bus timed at the slot's 4 lines and 40 MHz: `rx` the C6 sends, `tx` the P4
/// does. Traffic starts near 7.7 s (both sides wait 5 s); the per-second reports pin the steady
/// rate. The receive run carries about 40 MB, so PKT_LEN wraps at 2^20 dozens of times.
fn hosted_rawtp(dir: &str, steady: &str) {
    let (rom_p4, rom_c6) = (rom("esp32p4_rev0"), rom("esp32c6_rev0"));
    let coproc = format!("c6:bootloader={},ptable={},app={},otadata={},rom={},stub=0x420bb020=0",
        fetched("c6-hosted-bootloader.bin"), fetched("c6-hosted-ptable.bin"), fetched("c6-hosted-rawtp-slave.bin"), fetched("c6-hosted-otadata.bin"), rom_c6.display());
    let r = run(BIN_P4, &["--rom", rom_p4.to_str().unwrap(), "--flash-mb", "2", "--no-dump", "--sd-timing",
        "--bootloader", &fetched("p4-hosted-bootloader.bin"), "--ptable", &fetched("p4-hosted-ptable.bin"), "--app", &fetched(&format!("p4-hosted-rawtp-{dir}.bin")),
        "--coproc", &coproc, "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none,epoch=1767225600", "--max-seconds", "10"]);
    assert!(r.stdout.contains(steady), "{}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.lines().any(|l| l.trim_start_matches("[c6] ").starts_with("E (")), "{}", r.stdout);
    expect_text(&format!("hosted-rawtp-{dir}.console.txt"), &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[c6]") || l.starts_with("[cosim]") || l.starts_with("[sdmmc]")))
        .map(|l| format!("{l}\n")).collect();
    expect_text(&format!("hosted-rawtp-{dir}.report.txt"), &report);
    expect_u64(&format!("hosted-rawtp-{dir}.insns"), r.insns);
}

#[test] #[ignore = "needs the ESP32-P4 and ESP32-C6 mask ROM ELFs"]
fn hosted_rawtp_rx() { hosted_rawtp("rx", "stats: 7-8 sec Tx:0 Rx:139518 Kbps"); }

#[test] #[ignore = "needs the ESP32-P4 and ESP32-C6 mask ROM ELFs"]
fn hosted_rawtp_tx() { hosted_rawtp("tx", "stats: 8-9 sec       Rx: 106283.44 Tx: 0.00 kbps"); }

/// The guest controller owns the advertising schedule and handles every END IRQ.
#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF fetched by CI"]
fn ble_advertiser_c3() {
    let rom = rom("esp32c3_rev3");
    let r = run(BIN_C3, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--no-dump",
        "--bootloader", &format!("{FW}/c3-ble-bootloader.bin"), "--ptable", &format!("{FW}/c3-ble-ptable.bin"),
        "--app", &format!("{FW}/c3-ble-advertiser.bin"), "--ble", "full", "--ble-observe", "--max-seconds", "2"]);
    assert!(r.stdout.contains("advertiser: STARTED"), "{}", r.stdout);
    assert!(!r.stdout.contains("assert") && !r.stderr.contains("[ble-error]"), "{}\n{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("0 exceptions"), "{}", r.stderr);
    let packets: Vec<_> = r.stderr.lines().filter(|line| line.starts_with("[ble-air]")).collect();
    assert!(packets.len() >= 51 && packets.len().is_multiple_of(3), "must wrap the 16-entry event table");
    for event in packets.as_chunks::<3>().0 {
        for (line, channel) in event.iter().zip([37, 38, 39]) {
            assert!(line.contains(&format!("channel={channel} type=ADV_SCAN_IND")), "{line}");
            assert!(line.contains("name=\"esp32sim\"") && line.contains("service=180f"), "{line}");
        }
    }
    expect_text("ble-advertiser-c3.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("  core") || l.starts_with("[ble-config]")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("ble-advertiser-c3.report.txt", &report);
    expect_text("ble-advertiser-c3.observer.txt", &(packets.join("\n") + "\n"));
    expect_u64("ble-advertiser-c3.insns", r.insns);
}


fn crypto_tls(chip: &str, bin: &str, rom_name: &str) {
    let rom = rom(rom_name);
    let r = run(bin, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--no-dump",
        "--bootloader", &format!("{FW}/{chip}-crypto-tls-bootloader.bin"),
        "--ptable", &format!("{FW}/{chip}-crypto-tls-ptable.bin"), "--app", &format!("{FW}/{chip}-crypto-tls.bin"),
        "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none", "--max-seconds", "10"]);
    assert!(r.stdout.contains("TLS GOT_IP 10.0.2.15"), "{}", r.stdout);
    assert!(r.stdout.contains("TLS PASS TLSv1.2 TLS-ECDHE-PSK-WITH-AES-128-CBC-SHA256 bidirectional=256"), "{}", r.stdout);
    assert!(!r.stdout.contains("FAIL") && !r.stdout.contains("assert") && r.stderr.contains("0 exceptions"), "{}\n{}", r.stdout, r.stderr);
    expect_text(&format!("crypto-tls-{chip}.console.txt"), &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("  core") || l.starts_with("[emu] wifi:") || l.starts_with("[emu] net:")))
        .map(|l| format!("{l}\n")).collect();
    expect_text(&format!("crypto-tls-{chip}.report.txt"), &report);
}

#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF fetched by CI"]
fn crypto_tls_c3() { crypto_tls("c3", BIN_C3, "esp32c3_rev3"); }

#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF fetched by CI"]
fn crypto_tls_c6() { crypto_tls("c6", BIN_C6, "esp32c6_rev0"); }
/// The stock countdown includes 10 through 0: eleven one-second delays per reset.
#[test]
#[ignore = "needs the ESP32 ECO3 mask ROM ELF"]
fn classic_reset_clock_and_flash_size() {
    let rom = rom("esp32_rev300");
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "esp32dev", "--boot", "rom", "--no-dump", "--console", "uart0", "--flash-mb", "16",
        "--bootloader", &format!("{FW}/classic-hello-bootloader.bin"), "--ptable", &format!("{FW}/classic-hello-ptable.bin"), "--app", &format!("{FW}/classic-hello_world.bin"), "--max-seconds", "25"]);
    let resets: Vec<f64> = r.stderr.lines().filter_map(|l| l.strip_prefix("[emu] chip reset at t="))
        .map(|s| s.split_once('s').unwrap().0.parse().unwrap()).collect();
    assert_eq!(resets.len(), 2, "{}", r.stderr);
    for interval in [resets[0], resets[1] - resets[0]] { assert!((11.0..11.1).contains(&interval), "{resets:?}"); }
    assert_eq!(r.stdout.matches("Detected size(16384k)").count(), 3, "{}", r.stdout);
    assert!(!r.stdout.contains("Detected size(8192k)"));
    assert_eq!(r.stdout.matches("Restarting now.").count(), 2);
    assert!(r.stderr.contains("[emu] stop: Halted"), "{}", r.stderr);
    assert!(!r.stdout.contains("ESP_ERR_FLASH_SIZE_NOT_MATCH"), "{}", r.stdout);
}

/// The guest as a WiFi access point (`examples/wifi-softap`, built with ESP-IDF 5.5.4 for the
/// classic ESP32): the virtual station of `--wifi-sta` follows its beacons, joins it through the
/// WPA2 four-way handshake as the supplicant, and takes a lease from the guest's own DHCP server.
/// The firmware's lines say so from its side (`JOINED`, `LEASED`); the console and the instruction
/// count pin the run bit for bit, and the end-of-run lines the radio traffic.
#[test]
#[ignore = "needs the ESP32 ECO3 mask ROM ELF"]
fn wifi_softap_classic() {
    let rom = rom("esp32_rev300");
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "esp32dev", "--boot", "rom", "--no-dump", "--console", "uart0",
        "--bootloader", &format!("{FW}/classic-softap-bootloader.bin"), "--ptable", &format!("{FW}/classic-softap-ptable.bin"), "--app", &format!("{FW}/classic-wifi_softap.bin"),
        "--wifi-sta", "ssid=esp32sim-ap,psk=esp32sim-pass", "--max-seconds", "6"]);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("assert failed"), "the app panicked:\n{}", r.stdout);
    let softap: String = r.stdout.lines().filter_map(|l| l.split_once("softap: ").map(|(_, rest)| rest)).map(|l| format!("{l}\n")).collect();
    assert!(softap.contains("JOINED mac=02:53:54:41:00:01 aid=1") && softap.contains("LEASED ip=192.168.4.2"), "the station did not get through:\n{}\n{}", softap, r.stderr);
    expect_text("wifi-softap-classic.softap.txt", &softap);
    expect_text("wifi-softap-classic.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[emu] wifi")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("wifi-softap-classic.report.txt", &report);
    expect_u64("wifi-softap-classic.insns", r.insns);
}

/// The same access point on the S3, C3 and C6 (`examples/wifi-softap` built with ESP-IDF 5.5.4 for
/// each, `{chip}-softap-*`, `{chip}-wifi_softap.bin`): the virtual station joins through the WPA2
/// four-way handshake and takes a lease from the guest's DHCP server; the console on USB
/// Serial/JTAG, as for the station goldens. The firmware's lines, the console, the radio counts
/// and the instruction count are pinned.
fn wifi_softap(chip: &str, bin: &str, rom_name: &str, extra: &[&str]) {
    let rom = rom(rom_name);
    let (bl, pt, app) = (format!("{FW}/{chip}-softap-bootloader.bin"), format!("{FW}/{chip}-softap-ptable.bin"), format!("{FW}/{chip}-wifi_softap.bin"));
    let mut args = vec!["--rom", rom.to_str().unwrap(), "--boot", "rom", "--flash-mb", "4", "--console", "usb", "--no-dump",
        "--bootloader", &bl, "--ptable", &pt, "--app", &app, "--wifi-sta", "ssid=esp32sim-ap,psk=esp32sim-pass", "--max-seconds", "6"];
    args.extend(extra);
    let r = run(bin, &args);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("assert failed"), "the app panicked:\n{}", r.stdout);
    let softap: String = r.stdout.lines().filter_map(|l| l.split_once("softap: ").map(|(_, rest)| rest)).map(|l| format!("{l}\n")).collect();
    assert!(softap.contains("JOINED mac=02:53:54:41:00:01 aid=1") && softap.contains("LEASED ip=192.168.4.2"), "the station did not get through:\n{}\n{}", softap, r.stderr);
    expect_text(&format!("wifi-softap-{chip}.softap.txt"), &softap);
    expect_text(&format!("wifi-softap-{chip}.console.txt"), &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[emu] wifi")))
        .map(|l| format!("{l}\n")).collect();
    expect_text(&format!("wifi-softap-{chip}.report.txt"), &report);
    expect_u64(&format!("wifi-softap-{chip}.insns"), r.insns);
}

#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn wifi_softap_s3() { wifi_softap("s3", BIN, "esp32s3_rev0", &["--board", "none"]); }

#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF"]
fn wifi_softap_c3() { wifi_softap("c3", BIN_C3, "esp32c3_rev3", &[]); }

#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF"]
fn wifi_softap_c6() { wifi_softap("c6", BIN_C6, "esp32c6_rev0", &[]); }

/// The guest as an access point and a station at once (`examples/wifi-apsta`, ESP-IDF 5.5.4,
/// `{chip}-wifi_apsta.bin` with `wifi-softap`'s bootloader and partition table, which it builds
/// byte for byte): `--wifi-sta`'s virtual station joins the guest's access point through the WPA2
/// handshake and takes a lease from its DHCP server, while the guest's station joins `--wifi`'s
/// access point, takes a lease from the virtual network and has its gateway answer five pings.
/// The firmware's lines say so from both sides; the console, the radio counts of both and the
/// instruction count are pinned.
fn wifi_apsta(chip: &str, bin: &str, rom_name: &str, args: &[&str]) {
    let rom = rom(rom_name);
    let (bl, pt, app) = (format!("{FW}/{chip}-softap-bootloader.bin"), format!("{FW}/{chip}-softap-ptable.bin"), format!("{FW}/{chip}-wifi_apsta.bin"));
    let mut all = vec!["--rom", rom.to_str().unwrap(), "--boot", "rom", "--no-dump", "--bootloader", &bl, "--ptable", &pt, "--app", &app,
        "--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--wifi-sta", "ssid=esp32sim-ap,psk=esp32sim-pass", "--max-seconds", "10"];
    all.extend(args);
    let r = run(bin, &all);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("assert failed"), "the app panicked:\n{}", r.stdout);
    let apsta: String = r.stdout.lines().filter_map(|l| l.split_once("apsta: ").map(|(_, rest)| rest.trim_end_matches("\u{1b}[0m"))).map(|l| format!("{l}\n")).collect();
    for want in ["JOINED mac=02:53:54:41:00:01 aid=1", "LEASED ip=192.168.4.2", "UPLINK GOT_IP ip=10.0.2.15", "PING done sent=5 received=5"] {
        assert!(apsta.contains(want), "no {want}:\n{}\n{}", apsta, r.stderr);
    }
    expect_text(&format!("wifi-apsta-{chip}.apsta.txt"), &apsta);
    expect_text(&format!("wifi-apsta-{chip}.console.txt"), &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("[emu] wifi") || l.starts_with("[emu] net:")))
        .map(|l| format!("{l}\n")).collect();
    expect_text(&format!("wifi-apsta-{chip}.report.txt"), &report);
    expect_u64(&format!("wifi-apsta-{chip}.insns"), r.insns);
}

#[test] #[ignore = "needs the ESP32 ECO3 mask ROM ELF"]
fn wifi_apsta_classic() { wifi_apsta("classic", BIN, "esp32_rev300", &["--chip", "esp32", "--board", "esp32dev", "--console", "uart0"]); }

#[test] #[ignore = "needs the ESP32-S3 mask ROM ELF"]
fn wifi_apsta_s3() { wifi_apsta("s3", BIN, "esp32s3_rev0", &["--flash-mb", "4", "--console", "usb", "--board", "none"]); }

#[test] #[ignore = "needs the ESP32-C3 mask ROM ELF"]
fn wifi_apsta_c3() { wifi_apsta("c3", BIN_C3, "esp32c3_rev3", &["--flash-mb", "4", "--console", "usb"]); }

#[test] #[ignore = "needs the ESP32-C6 mask ROM ELF"]
fn wifi_apsta_c6() { wifi_apsta("c6", BIN_C6, "esp32c6_rev0", &["--flash-mb", "4", "--console", "usb"]); }

/// The access point on the S31 of the ESP-Mosaico: `examples/wifi-softap` built with ESP-IDF v6.1
/// by `tools/fetch-s31-firmware.sh` (`s31-wifi_softap.bin`, committed in `esp32s31/firmware`; its
/// bootloader and partition table are the station's and hello's). The virtual station joins and
/// takes a lease. Pinned: the firmware's own lines, as for the S31 station.
#[test] #[ignore = "needs the ESP32-S31 mask ROM ELF"]
fn wifi_softap_s31_mosaico() {
    let rom = rom("esp32s31_rev0"); let fw = "esp32s31/firmware";
    let r = run(BIN_S31, &["--rom", rom.to_str().unwrap(), "--boot", "rom", "--board", "mosaico", "--console", "usb", "--no-dump",
        "--bootloader", &format!("{fw}/s31-wifi-bootloader.bin"), "--ptable", &format!("{fw}/s31-hello-ptable.bin"), "--app", &format!("{fw}/s31-wifi_softap.bin"),
        "--wifi-sta", "ssid=esp32sim-ap,psk=esp32sim-pass", "--max-seconds", "6"]);
    assert!(!r.stdout.contains("Guru Meditation") && !r.stdout.contains("abort()"), "the app panicked:\n{}", r.stdout);
    let softap: String = r.stdout.lines().filter_map(|l| l.split_once("softap: ").map(|(_, rest)| rest)).map(|l| format!("{l}\n")).collect();
    assert!(softap.contains("JOINED mac=02:53:54:41:00:01 aid=1") && softap.contains("LEASED ip=192.168.4.2"), "the station did not get through:\n{}\n{}", softap, r.stderr);
    // the end-of-run lines, as on the other chips (their counts are not pinned here)
    assert!(r.stderr.lines().any(|l| l.starts_with("[emu] wifi: ") && l.contains("frames sent by the guest's access point"))
        && r.stderr.lines().any(|l| l.starts_with("[emu] wifi-sta: 'esp32sim-ap' Joined") && l.contains("lease 192.168.4.2")), "no WiFi report:\n{}", r.stderr);
    expect_text("wifi-softap-s31.softap.txt", &softap);
}

/// Classic ECO3 ROM, stock IDF bootloader and hello_world application.
#[test]
#[ignore = "needs the ESP32 ECO3 mask ROM ELF"]
fn hello_world_classic() {
    let rom = rom("esp32_rev300");
    let r = run(BIN, &["--chip", "esp32", "--rom", rom.to_str().unwrap(), "--board", "esp32dev", "--boot", "rom", "--no-dump", "--console", "uart0",
        "--bootloader", &format!("{FW}/classic-hello-bootloader.bin"), "--ptable", &format!("{FW}/classic-hello-ptable.bin"), "--app", &format!("{FW}/classic-hello_world.bin"), "--max-seconds", "3"]);
    for text in ["ets Jul 29 2019", "2nd stage bootloader", "Hello world!"] { assert!(r.stdout.contains(text), "missing {text}: {}", r.stdout); }
    expect_text("hello-classic.console.txt", &r.stdout);
    let events = r.stderr.lines().find(|l| l.starts_with("[emu] stop:")).and_then(|l| l.rsplit_once("); ")).map_or("", |(_, e)| e);
    let report: String = std::iter::once(events).chain(r.stderr.lines().filter(|l| l.starts_with("  core")))
        .map(|l| format!("{l}\n")).collect();
    expect_text("hello-classic.report.txt", &report);
}
