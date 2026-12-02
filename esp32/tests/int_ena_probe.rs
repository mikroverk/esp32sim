//! The INT_ENA latency probe of docs/evidence/classic-uart-int-ena-latency under `Machine::run_until_cycle` (the CLI
//! runs it under `Machine::run`). `run_until_cycle` schedules core 0 only, so it needs the probe's unicore build
//! (`sdkconfig.unicore.defaults`). Prints the probe's histograms; fails if any run took the interrupt before the first
//! marker store, the classic bus's behaviour before `bus::ENA_HOLD`.
use emu_core::core::Core as _;
use esp_soc::SocBus as _;
use std::path::PathBuf;

#[test]
#[ignore = "needs the unicore build of the INT_ENA probe: set ENA_PROBE_BUILD to its build directory"]
fn external_int_ena_probe_under_run_until_cycle() {
    let dir = PathBuf::from(std::env::var_os("ENA_PROBE_BUILD").expect(
        "set ENA_PROBE_BUILD to the build directory of docs/evidence/classic-uart-int-ena-latency/firmware built with sdkconfig.unicore.defaults"));
    let rom = std::fs::read(esp_soc::rom::require("esp32_rev300_rom.elf")).unwrap();
    for jit in [true, false] {
        let mut m = esp32::machine([0; 6], 4 << 20);
        m.console.capture = true;
        m.load_rom(&rom).unwrap();
        for (off, f) in [(0x1000, "bootloader/bootloader.bin"), (0x8000, "partition_table/partition-table.bin"), (0x10000, "ena_latency.bin")] {
            m.write_flash(off, &std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(f).display()))).unwrap();
        }
        if !jit { for c in &mut m.cores { c.set_jit(false); } }
        m.boot_rom();
        let done = |m: &esp32::Machine| String::from_utf8_lossy(&m.console.uart0).contains("ENA_LATENCY done");
        while !done(&m) && m.bus.cycles() < 6 * 240_000_000 {
            let t = m.bus.cycles() + 240_000;
            match m.run_until_cycle(t) {
                esp_soc::RunUntil::Reached | esp_soc::RunUntil::Yield => {}
                other => panic!("jit {jit}: stopped at {:#x}: {other:?}", m.cores[0].pc()),
            }
            m.drain_console();
        }
        let console = String::from_utf8_lossy(&m.console.uart0).to_string();
        assert!(done(&m), "jit {jit}: the probe did not finish (a dual-core build stops at core 1's start):\n{console}");
        for line in console.lines().filter(|l| l.contains("ENA_LATENCY cpu=")) {
            println!("jit {jit}: {line}");
            assert!(line.contains("no_irq=0 "), "jit {jit}: an interrupt was not taken: {line}");
            let markers = line.split("markers:").nth(1).unwrap_or("");
            assert!(markers.split_whitespace().all(|e| !e.starts_with("0:")), "jit {jit}: interrupt before the first marker: {line}");
        }
    }
}
