//! The classic mask ROM's UART download mode (strap 0x03) answers esptool's SYNC wherever in its UART poll loop the
//! packets land. The ROM alternates `UartConnCheck(0)` and `UartConnCheck(1)`; each starts with `uart_buff_switch`,
//! which enables the UART's RXFIFO_FULL interrupt one instruction before it stores which UART the handler serves. A
//! packet already waiting in UART0's FIFO when UART0 is switched back in must neither be taken by the handler for
//! UART1, which discards what it reads, nor be copied in only after the ROM's RcvMsg has polled the receive ring, which
//! the next switch to UART1 empties.
use emu_core::core::Core as _;
use esp_soc::{RunUntil, SocBus as _};

const REPLY: [u8; 9] = [0xc0, 0x01, 0x08, 0x04, 0x00, 0x07, 0x07, 0x12, 0x20];
/// esptool's SYNC command as one SLIP frame (46 bytes): op 0x08, 36 bytes of 07 07 12 20 + 32 x 0x55.
fn sync() -> Vec<u8> {
    let mut p = vec![0xc0, 0x00, 0x08, 0x24, 0x00, 0, 0, 0, 0, 0x07, 0x07, 0x12, 0x20];
    p.extend([0x55; 32]); p.push(0xc0);
    p
}
fn run_to(m: &mut esp32::Machine, target: u64) {
    match m.run_until_cycle(target) { RunUntil::Reached | RunUntil::Yield => {}, other => panic!("stopped at {:#x}: {other:?}", m.cores[0].pc()) }
    m.drain_console();
}

/// One esptool connection attempt: boot in download mode, then send five SYNCs 10 ms apart, the first `offset` device
/// cycles into the poll loop, as one host write each. The first also feeds the autobaud detector
/// (`uart_baudrate_detect`). Returns whether any was answered.
fn answered(rom: &[u8], jit: bool, offset: u64) -> bool {
    const BOOT: u64 = 240_000;       // 1 ms (240 MHz device clock): past `waiting for download`, in the poll loop
    const GAP: u64 = 2_400_000;      // 10 ms, fixed: the packets of an attempt can all land at one loop phase
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.console.capture = true;
    m.load_rom(rom).unwrap();
    if !jit { for c in &mut m.cores { c.set_jit(false); } }
    m.boot_rom();
    m.bus.set_strap(0x3);
    for k in 0..5 {
        run_to(&mut m, BOOT + offset + k * GAP);
        if k == 0 { assert!(String::from_utf8_lossy(&m.console.uart0).contains("waiting for download"), "{}", String::from_utf8_lossy(&m.console.uart0)); }
        m.bus.uart_input(0, &sync());
    }
    run_to(&mut m, BOOT + offset + 5 * GAP);
    m.console.uart0.windows(REPLY.len()).any(|w| w == REPLY)
}

#[test]
#[ignore = "needs the classic mask ROM ELF (ESP32SIM_ROM_DIR or ESP-IDF's esp-rom-elfs)"]
fn classic_rom_download_answers_sync_at_every_poll_loop_phase() {
    let rom = std::fs::read(esp_soc::rom::require("esp32_rev300_rom.elf")).unwrap();
    // One poll-loop period (UartConnCheck(0) + UartConnCheck(1)) is about 200 instructions, some 1200 device cycles at
    // the ROM's 40 MHz XTAL clock (6 device cycles per CPU cycle). Two periods, in steps coprime with 6.
    let offsets: Vec<u64> = (0..2400).step_by(5).collect();
    // The native JIT exists on AArch64 only; elsewhere both passes run the interpreter.
    for jit in [true, false] {
        let missed: Vec<u64> = offsets.iter().copied().filter(|&o| !answered(&rom, jit, o)).collect();
        assert!(missed.is_empty(), "jit {jit}: {} of {} attempts got no SYNC answer, at offsets {missed:?}", missed.len(), offsets.len());
    }
}
