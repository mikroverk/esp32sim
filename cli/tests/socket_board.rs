//! `--board socket:` against the in-repo AT peer (`support/at_peer.rs`), on a classic ESP32 guest
//! small enough to reason about: `MODEM` routes UART1 TX to GPIO27 and RX from GPIO26 through the
//! GPIO matrix at 115273 baud (the peer's 115200 is within the 3 % match), sends `AT\r`, then
//! `ATI\r` about 0.25 ms later (inside one latency window), then echoes every byte it receives back
//! out of UART1. The peer answers each command one latency after its own `\r`, sends a line of its
//! own at 5 ms and a 1500-byte burst at
//! 10 ms, so the run checks the exchange times, the receive pacing (the burst would overflow the
//! 128-byte RX FIFO if it arrived at once), that a sync is not needed per byte, guest resets, and
//! that two runs give the same session byte for byte. No ROM, no firmware, no toolchain: the
//! program's bytes are checked in.
#[path = "support/at_peer.rs"]
mod at_peer;
use at_peer::{Script, Transcript};
use esp32sim::socket_board::{Endpoint, SocketBoard};
use esp_soc::{Soc, Stop};
use std::io::BufReader;

/// `modem.S`, assembled with `xtensa-esp32-elf-as --text-section-literals` (binutils 2.43.1,
/// esp-14.2.0_20260121) and linked at 0x40080000; ten literals, then `_start` at 0x40080028:
/// ```text
/// _start: l32r a2, 0x3ff49028      # IO_MUX GPIO26
///         l32r a3, 0x2200; s32i a3, a2, 0   # GPIO26: FUN_IE, MCU_SEL 2 (GPIO)
///         l32r a3, 0x2000; s32i a3, a2, 4   # GPIO27: MCU_SEL 2
///         l32r a2, 0x3ff4459c; movi a3, 17; s32i a3, a2, 0      # FUNC27_OUT_SEL = U1TXD (17)
///         l32r a2, 0x3ff44024; l32r a3, 1 << 27; s32i a3, a2, 0 # ENABLE_W1TS GPIO27
///         l32r a2, 0x3ff44174; movi a3, 0x9a; s32i a3, a2, 0    # FUNC17_IN_SEL (U1RXD) = SIG_IN_SEL | 26
///         l32r a2, 0x3ff50000      # UART1
///         movi a3, 694; s32i a3, a2, 0x14                       # CLKDIV 694: 115273 baud
///                                   # at the emulator's fixed 80 MHz APB; at the 40 MHz XTAL reset
///                                   # clock silicon would run 57636 baud
///         l32r a3, 0x0800001c; s32i a3, a2, 0x20                # CONF0: TICK_REF_ALWAYS_ON, 8N1
///         movi a3, 'A'; s32i a3, a2, 0; movi a3, 'T'; s32i a3, a2, 0; movi a3, 13; s32i a3, a2, 0
///         l32r a6, 5000                                        # about 0.25 ms at the 40 MHz reset clock
/// delay:  addi a6, a6, -1; bnez a6, delay
///         movi a3, 'A'; s32i a3, a2, 0; movi a3, 'T'; s32i a3, a2, 0
///         movi a3, 'I'; s32i a3, a2, 0; movi a3, 13; s32i a3, a2, 0
/// loop:   l32i a4, a2, 0x1c; extui a4, a4, 0, 8; beqz a4, loop  # STATUS.RXFIFO_CNT
///         l32i a5, a2, 0; s32i a5, a2, 0; j loop                # echo one byte
/// ```
/// Register offsets: IDF v5.5.4 (as v4.4) components/soc/esp32/register/soc/io_mux_reg.h
/// (PERIPHS_IO_MUX_GPIO26_U 0x28, GPIO27_U 0x2c), gpio_reg.h (GPIO_ENABLE_W1TS_REG 0x24,
/// GPIO_FUNC0_IN_SEL_CFG_REG 0x130, GPIO_FUNC0_OUT_SEL_CFG_REG 0x530), gpio_sig_map.h
/// (U1RXD_IN_IDX / U1TXD_OUT_IDX 17) and uart_reg.h (UART_CLKDIV_REG 0x14, UART_CONF0_REG 0x20,
/// UART_STATUS_REG 0x1c).
const MODEM: [u8; 140] = [
    0x28, 0x90, 0xf4, 0x3f, 0x00, 0x22, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x9c, 0x45, 0xf4, 0x3f, 0x24, 0x40, 0xf4, 0x3f,
    0x00, 0x00, 0x00, 0x08, 0x74, 0x41, 0xf4, 0x3f, 0x00, 0x00, 0xf5, 0x3f, 0x1c, 0x00, 0x00, 0x08, 0x88, 0x13, 0x00, 0x00,
    0x21, 0xf6, 0xff, 0x31, 0xf6, 0xff, 0x39, 0x02, 0x31, 0xf6, 0xff, 0x39, 0x12, 0x21, 0xf5, 0xff, 0x1c, 0x13, 0x39, 0x02,
    0x21, 0xf5, 0xff, 0x31, 0xf5, 0xff, 0x39, 0x02, 0x21, 0xf5, 0xff, 0x32, 0xa0, 0x9a, 0x39, 0x02, 0x21, 0xf4, 0xff, 0x32,
    0xa2, 0xb6, 0x39, 0x52, 0x31, 0xf3, 0xff, 0x39, 0x82, 0x4c, 0x13, 0x39, 0x02, 0x5c, 0x43, 0x39, 0x02, 0x0c, 0xd3, 0x39,
    0x02, 0x61, 0xef, 0xff, 0x0b, 0x66, 0x56, 0xa6, 0xff, 0x4c, 0x13, 0x39, 0x02, 0x5c, 0x43, 0x39, 0x02, 0x4c, 0x93, 0x39,
    0x02, 0x0c, 0xd3, 0x39, 0x02, 0x48, 0x72, 0x40, 0x40, 0x74, 0x16, 0x74, 0xff, 0x58, 0x02, 0x59, 0x02, 0x06, 0xfc, 0xff,
];
const BASE: u32 = 0x4008_0000;
const ENTRY: u32 = 0x4008_0028;
const HZ: u64 = <esp32::Esp32 as Soc>::CPU_HZ;
const MS: u64 = 1_000_000;
/// One 8N1 character at the guest's 115273 baud, as the board paces it at the peer's 115200.
const CHAR_NS: u64 = 10 * 1_000_000_000 / 115_200;
/// The board sees time at device ticks (one 64-instruction quantum, 1.6 µs at the 40 MHz reset
/// clock) and the guest needs a few instructions to echo a byte.
const SLACK: u64 = 5_000;
/// Wall time a test peer has to answer; the silent-peer test waits this long.
const TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

fn burst() -> Vec<u8> { (0..1500u32).map(|i| (i * 7 + 1) as u8).collect() }

fn script() -> Script { Script { unprompted: vec![(5 * MS, b"$TICK\r\n".to_vec()), (10 * MS, burst())], ..Script::default() } }

/// A peer on a fresh TCP port, served in a thread; the board connects to it as `--board tcp:` does.
fn peer(s: Script) -> (Endpoint, std::thread::JoinHandle<Transcript>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = Endpoint::Tcp(listener.local_addr().unwrap().to_string());
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut input = BufReader::new(stream.try_clone().unwrap());
        let mut output = stream;
        at_peer::serve(&mut input, &mut output, &s)
    });
    (endpoint, handle)
}

fn machine(board: SocketBoard) -> esp32::Machine {
    let mut m = esp32::machine([0x24, 0x6f, 0x28, 0, 0x11, 0x22], 4 << 20);
    m.bus.board = Box::new(board);
    m.bus.attach_board_devices();
    m.bus.load_bytes(BASE, &MODEM).unwrap();
    m.cores[0].pc = ENTRY;
    m
}

/// The time of the `index`th transmitted byte, if it starts or ends a `uart_tx` message.
fn byte_time(tr: &Transcript, mut index: usize) -> Option<u64> {
    for (t, t_end, _, d) in &tr.tx {
        if index < d.len() { return if index == 0 { Some(*t) } else if index + 1 == d.len() { Some(*t_end) } else { None }; }
        index -= d.len();
    }
    None
}

/// 150 ms of the guest, a chip reset, the end of the run: the peer's view and the board's report.
/// `vq` is `Machine::vq_max` (EX133): with 1, every scheduling round delivers device time.
fn session(vq: u64) -> (Transcript, String) {
    let (endpoint, handle) = peer(script());
    let board = SocketBoard::connect(&endpoint, "esp32", HZ).unwrap();
    let mut m = machine(board);
    m.vq_max = vq;
    m.max_cycles = HZ * 150 / 1000;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    assert_eq!(m.vq_stats[1] > 1, vq > 1, "{:?}", m.vq_stats);
    m.reboot();
    let report = m.bus.board.report();
    drop(m);
    (handle.join().unwrap(), report)
}

#[test]
fn at_session_is_paced_exact_and_reproducible() {
    let (tr, report) = session(1024);
    let (again, _) = session(1024);
    assert_eq!(tr.lines, session(1).0.lines, "the peer's turns come at the same times with single rounds");
    if std::env::var("SOCKET_TEST_DUMP").is_ok() { for l in &tr.lines { eprintln!("{l:.200}"); } }
    assert_eq!(tr.lines, again.lines, "the same peer must see the same session twice");
    assert_eq!(tr.lines[0], "{\"type\":\"hello\",\"version\":1,\"chip\":\"esp32\"}");

    // What left UART1: the commands, then the echo of everything the peer sent, nothing lost.
    let sent: Vec<u8> = tr.tx.iter().flat_map(|(_, _, port, d)| { assert_eq!(*port, 1, "only the port the peer asked for"); d.clone() }).collect();
    let ati = b"\r\nesp32sim AT peer\r\nOK\r\n";
    let mut expect = b"AT\rATI\r\r\nOK\r\n".to_vec();
    expect.extend(ati);
    expect.extend(b"$TICK\r\n");
    expect.extend(burst());
    assert_eq!(sent.len(), expect.len(), "{:?}", String::from_utf8_lossy(&sent[..sent.len().min(40)]));
    assert!(sent == expect, "the echo differs from what the peer sent");
    assert_eq!(tr.commands, ["AT", "ATI"]);
    assert!(tr.unknown.is_empty(), "{:?}", tr.unknown);

    // Byte times, at the FIFO write: a message carries its first and last byte's times, and the
    // two commands, written 0.25 ms apart, are two messages, so each answer is timed from its own
    // \r. The echo of byte k of an answer comes (k + 1) characters after the answer starts on the
    // line: its time, or the end of the answer before it on the same line.
    let at = |offset: usize| byte_time(&tr, offset).unwrap_or_else(|| panic!("byte {offset} is inside a message"));
    let (at_cr, ati_start, ati_cr, ok, ati_answer, tick) = (2, 3, 6, 7, 13, 37);
    assert!(at(at_cr) < 1_000, "AT\\r goes out at once: {}", at(at_cr));
    assert_eq!(tr.tx[0].3, b"AT\r", "one FIFO fill, one message");
    assert!(at(ati_start) > 200_000, "ATI\\r is its own message: {}", at(ati_start));
    let answer = at(at_cr) + MS;
    assert!((answer + CHAR_NS..answer + CHAR_NS + SLACK).contains(&at(ok)), "first OK byte echoed at {} ns", at(ok));
    let ati_on_line = (at(ati_cr) + MS).max(answer + 6 * CHAR_NS);
    assert!((ati_on_line + CHAR_NS..ati_on_line + CHAR_NS + SLACK).contains(&at(ati_answer)), "first ATI answer byte echoed at {} ns", at(ati_answer));
    assert!((5 * MS + CHAR_NS..5 * MS + CHAR_NS + SLACK).contains(&at(tick)), "first $TICK byte echoed at {} ns", at(tick));
    let last = sent.len() - 1;
    assert!((10 * MS + 1500 * CHAR_NS..10 * MS + 1500 * CHAR_NS + 1500 + SLACK).contains(&at(last)), "last burst byte echoed at {} ns", at(last));

    // Not a round trip per byte: one sync per latency window of echo, plus the peer's own times.
    assert!(tr.syncs < 200, "{} syncs for {} bytes", tr.syncs, sent.len());
    assert!(report.contains(&format!("{} syncs, {} bytes to it, {} from it, 1 guest reset", tr.syncs, sent.len(), 6 + ati.len() + 7 + 1500)), "{report}");

    // The reset reaches the peer at the time it happened, then the run's end.
    let end = 150 * MS;
    assert_eq!(tr.resets.len(), 1);
    assert!(tr.resets[0].0 >= end && tr.resets[0].0 < end + 10_000, "{:?}", tr.resets);
    assert_eq!(tr.stop, Some(tr.resets[0].0));
    assert!(tr.lines.last().unwrap().starts_with("{\"type\":\"stop\""), "{:?}", tr.lines.last());
}

/// `power.S`, assembled and linked as `modem.S`; seven literals, then `_start` at 0x4008001c. It
/// presses a modem's power key (GPIO25) for about 0.5 ms, then copies the modem's ring indicator
/// (GPIO21) and status line (GPIO22), both pulled down, to GPIO18 and GPIO19 for ever:
/// ```text
/// _start: l32r a2, 0x3ff49000      # IO_MUX
///         l32r a3, 0x2280; s32i a3, a2, 0x7c; s32i a3, a2, 0x80   # GPIO21, 22: FUN_IE, FUN_PD, MCU_SEL 2 (GPIO)
///         l32r a3, 0x2000; s32i a3, a2, 0x70; s32i a3, a2, 0x74; s32i a3, a2, 0x24  # GPIO18, 19, 25: MCU_SEL 2
///         l32r a2, 0x3ff44000      # GPIO
///         l32r a3, (1 << 18) | (1 << 19) | (1 << 25); s32i a3, a2, 0x24  # ENABLE_W1TS
///         l32r a3, 1 << 25; s32i a3, a2, 0x8   # OUT_W1TS: the key is pressed
///         l32r a6, 10000                       # about 0.5 ms
/// delay:  addi a6, a6, -1; bnez a6, delay
///         s32i a3, a2, 0xc                     # OUT_W1TC: let go
/// loop:   l32i a4, a2, 0x3c; extui a4, a4, 21, 2   # GPIO_IN: GPIO21, GPIO22
///         slli a4, a4, 18; s32i a4, a2, 4; j loop  # GPIO_OUT: to GPIO18, GPIO19
/// ```
/// Register offsets: IDF v5.5.5 components/soc/esp32/register/soc/io_mux_reg.h
/// (PERIPHS_IO_MUX_GPIO18_U 0x70, GPIO19_U 0x74, GPIO21_U 0x7c, GPIO22_U 0x80, GPIO25_U 0x24;
/// FUN_PD bit 7, FUN_IE bit 9, MCU_SEL bits 12..14) and gpio_reg.h (GPIO_OUT_REG 0x4,
/// GPIO_OUT_W1TS_REG 0x8, GPIO_OUT_W1TC_REG 0xc, GPIO_ENABLE_W1TS_REG 0x24, GPIO_IN_REG 0x3c), as
/// in v4.4. GPIO21 and 22 have no RTC function, so FUN_PD is their pull-down on silicon too
/// (soc_caps.h: a pad with RTC functions takes its pulls from RTC_IO).
const POWER: [u8; 88] = [
    0x00, 0x90, 0xf4, 0x3f, 0x80, 0x22, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x40, 0xf4, 0x3f, 0x00, 0x00, 0x0c, 0x02,
    0x00, 0x00, 0x00, 0x02, 0x10, 0x27, 0x00, 0x00, 0x21, 0xf9, 0xff, 0x31, 0xf9, 0xff, 0x32, 0x62, 0x1f, 0x32, 0x62, 0x20,
    0x31, 0xf8, 0xff, 0x32, 0x62, 0x1c, 0x32, 0x62, 0x1d, 0x39, 0x92, 0x21, 0xf6, 0xff, 0x31, 0xf6, 0xff, 0x39, 0x92, 0x31,
    0xf6, 0xff, 0x32, 0x62, 0x02, 0x61, 0xf5, 0xff, 0x0b, 0x66, 0x56, 0xa6, 0xff, 0x39, 0x32, 0x48, 0xf2, 0x40, 0x45, 0x15,
    0xe0, 0x44, 0x01, 0x49, 0x12, 0x86, 0xfc, 0xff,
];
const POWER_ENTRY: u32 = 0x4008_001c;
const KEY: u8 = 25;
const RI: u8 = 21;
const STATUS: u8 = 22;
const RI_LED: u8 = 18;
const STATUS_LED: u8 = 19;

/// The modem's GPIO side: it watches the key and the two LEDs, powers on when the key is let go,
/// and rings: RI high at 20 ms, low at 21 ms, high at 22 ms, released at 30 ms (the guest's
/// pull-down takes it low).
fn power_script() -> Script {
    let pins = vec![(20 * MS, RI, Some(true)), (21 * MS, RI, Some(false)), (22 * MS, RI, Some(true)), (30 * MS, RI, None)];
    Script { gpio: vec![RI_LED, STATUS_LED, KEY], power_key: Some((KEY, STATUS)), pins, ..Script::default() }
}

/// 40 ms of `POWER`, a chip reset, the end of the run: the peer's view, the board's report, and
/// the levels the board says the peer drives after the reset.
fn power_session(vq: u64) -> (Transcript, String, Vec<(u8, bool)>) {
    let (endpoint, handle) = peer(power_script());
    let board = SocketBoard::connect(&endpoint, "esp32", HZ).unwrap();
    let mut m = esp32::machine([0x24, 0x6f, 0x28, 0, 0x11, 0x22], 4 << 20);
    m.bus.board = Box::new(board);
    m.bus.attach_board_devices();
    m.bus.load_bytes(BASE, &POWER).unwrap();
    m.cores[0].pc = POWER_ENTRY;
    m.vq_max = vq;
    m.max_cycles = HZ * 40 / 1000;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    assert_eq!(m.vq_stats[1] > 1, vq > 1, "{:?}", m.vq_stats);
    m.reboot();
    let driven = m.bus.board.input_levels();
    let report = m.bus.board.report();
    drop(m);
    (handle.join().unwrap(), report, driven)
}

#[test]
fn gpio_session_is_timed_exact_and_reproducible() {
    let (tr, report, driven) = power_session(1024);
    let (again, _, _) = power_session(1024);
    assert_eq!(tr.lines, power_session(1).0.lines, "the peer's turns come at the same times with single rounds");
    if std::env::var("SOCKET_TEST_DUMP").is_ok() { for l in &tr.lines { eprintln!("{l:.200}"); } eprintln!("{report}"); }
    assert_eq!(tr.lines, again.lines, "the same peer must see the same session twice");
    assert!(tr.unknown.is_empty(), "{:?}", tr.unknown);
    assert!(tr.tx.is_empty());

    // What the peer was told, in order: the three outputs enabled (driven low), the key pressed and
    // let go, then the two LEDs following what the peer drove, and the reset that releases them.
    let bit = |pins: &[u8]| pins.iter().fold(0u64, |m, &p| m | 1 << p);
    let outputs = bit(&[RI_LED, STATUS_LED, KEY]);
    let changes: Vec<&[(u8, bool)]> = tr.gpio.iter().map(|g| g.1.as_slice()).collect();
    assert_eq!(changes, [
        &[(RI_LED, false), (STATUS_LED, false), (KEY, false)][..], &[(KEY, true)], &[(KEY, false)], &[(STATUS_LED, true)],
        &[(RI_LED, true)], &[(RI_LED, false)], &[(RI_LED, true)], &[(RI_LED, false)], &[(STATUS_LED, false)],
    ]);
    assert!(tr.gpio[..8].iter().all(|g| g.2 == outputs), "enable: {:?}", tr.gpio);
    assert_eq!((tr.gpio[1].3, tr.gpio[3].3, tr.gpio[4].3), (bit(&[KEY]), bit(&[STATUS_LED]), bit(&[RI_LED, STATUS_LED])), "out");

    // Times: the LEDs follow the peer's drives within a device tick and a few instructions.
    let at = |i: usize| tr.gpio[i].0;
    let near = |i: usize, due: u64| assert!((due..due + SLACK).contains(&at(i)), "gpio_out {i} at {} ns, due {due}: {:?}", at(i), tr.gpio[i]);
    assert!((400_000..600_000).contains(&(at(2) - at(1))), "the key is held about 0.5 ms: {} ns", at(2) - at(1));
    near(3, at(2) + MS);
    for (i, due) in [(4, 20), (5, 21), (6, 22), (7, 30)] { near(i, due * MS); }

    // The reset at the end of the run releases the outputs before the peer hears of the reset.
    let end = 40 * MS;
    assert_eq!(tr.resets.len(), 1);
    assert!(tr.resets[0].0 >= end && tr.resets[0].0 < end + 10_000, "{:?}", tr.resets);
    assert_eq!(tr.gpio[8], (tr.resets[0].0, vec![(STATUS_LED, false)], 0, 0));
    let reset_line = tr.lines.iter().position(|l| l.starts_with("{\"type\":\"reset\"")).unwrap();
    assert!(tr.lines[reset_line - 1].starts_with("{\"type\":\"gpio_out\""), "{:?}", tr.lines[reset_line - 1]);

    // The peer still drives the status line after the reset; it released the ring indicator.
    assert_eq!(driven, [(STATUS, true)]);
    assert!(report.contains(&format!("{} syncs, 0 bytes to it, 0 from it, 1 guest reset, 9 gpio_out to it, 5 gpio_in/release from it", tr.syncs)) && !report.contains('\n'), "{report}");
    assert!(tr.syncs < 12, "one sync per event to answer and per time of its own: {}", tr.syncs);
}

/// A peer that hangs up: the board gives up on it, names it, and the guest is not harmed. The CLI
/// ends the run there instead (`exit_on_failure`).
#[test]
fn a_peer_that_hangs_up_is_named_in_the_error() {
    let (endpoint, handle) = peer(Script { hang_up: true, ..script() });
    let board = SocketBoard::connect(&endpoint, "esp32", HZ).unwrap();
    let mut m = machine(board);
    handle.join().unwrap();
    m.max_cycles = HZ * 3 / 1000;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let report = m.bus.board.report();
    assert!(report.contains(&format!("[socket] peer {endpoint}: closed the connection while the emulator waited for done after sync t=")), "{report}");
}

/// A connection whose peer is gone: it reads `data` a line at a time, as a peer writes it, then
/// ends (`fail` `None`) or fails as `fail`; setting its timeouts fails after `timeouts_ok` calls
/// as `refuse`: `InvalidInput` is how macOS refuses it (EINVAL) on a socket the peer has closed or
/// reset. Once an ending peer's data is used up, writes fail with `BrokenPipe`, as on a Unix
/// socket whose peer has closed; a failing (TCP) peer takes writes until the reset arrives.
#[derive(Clone)]
struct Gone { data: std::rc::Rc<std::cell::RefCell<Vec<u8>>>, fail: Option<std::io::ErrorKind>, timeouts_ok: std::rc::Rc<std::cell::Cell<u32>>, refuse: std::io::ErrorKind }
impl Gone {
    fn new(data: &str, fail: Option<std::io::ErrorKind>, timeouts_ok: u32) -> Box<Self> {
        Box::new(Gone { data: std::rc::Rc::new(std::cell::RefCell::new(data.as_bytes().to_vec())), fail, timeouts_ok: std::rc::Rc::new(std::cell::Cell::new(timeouts_ok)), refuse: std::io::ErrorKind::InvalidInput })
    }
}
impl std::io::Read for Gone {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut d = self.data.borrow_mut();
        if d.is_empty() { return self.fail.map_or(Ok(0), |k| Err(k.into())); }
        let n = buf.len().min(d.iter().position(|&b| b == b'\n').map_or(d.len(), |i| i + 1));
        buf[..n].copy_from_slice(&d[..n]);
        d.drain(..n);
        Ok(n)
    }
}
impl std::io::Write for Gone {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.fail.is_none() && self.data.borrow().is_empty() { return Err(std::io::ErrorKind::BrokenPipe.into()); }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}
impl esp32sim::socket_board::Conn for Gone {
    fn set_timeouts(&self, _: Option<std::time::Duration>, _: Option<std::time::Duration>) -> std::io::Result<()> {
        let n = self.timeouts_ok.get();
        if n == 0 { return Err(self.refuse.into()); }
        self.timeouts_ok.set(n - 1);
        Ok(())
    }
    fn try_clone_conn(&self) -> std::io::Result<Box<dyn esp32sim::socket_board::Conn>> { Ok(Box::new(self.clone())) }
}
const HELLO_NOW: &str = "{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}\n";

/// A TCP peer that hung up resets the connection once the board writes to it. The read that
/// follows fails, and on macOS setting its timeout fails first. Either way the peer is named as
/// having closed the connection, like an end of stream.
#[test]
fn a_reset_connection_is_named_as_closed() {
    use esp_soc::BoardModel;
    use std::io::ErrorKind;
    // `over` and the read of `hello` set timeouts twice; the sync's read is the third.
    for (fail, timeouts_ok) in [(ErrorKind::ConnectionReset, u32::MAX), (ErrorKind::ConnectionAborted, u32::MAX), (ErrorKind::ConnectionReset, 2)] {
        let mut board = SocketBoard::over("test".into(), Gone::new(HELLO_NOW, Some(fail), timeouts_ok), "esp32", HZ, TIMEOUT).unwrap();
        board.advance_to(0);
        let e = board.error().unwrap_or("no error");
        assert!(e.starts_with("[socket] peer test: closed the connection while the emulator waited for done after sync t=0 ("), "{fail:?} {timeouts_ok}: {e}");
    }
}

/// A peer that sends its last answer and exits is heard: what it sent before closing is read, on
/// macOS too, where setting a timeout on the closed socket fails. The next sync's write finds it
/// gone.
#[test]
fn a_peer_that_answers_and_closes_is_heard() {
    use esp_soc::BoardModel;
    let says = format!("{HELLO_NOW}{{\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":115200,\"data\":\"41\"}}\n{{\"type\":\"done\",\"quiet_until\":20000}}\n");
    let mut board = SocketBoard::over("test".into(), Gone::new(&says, None, 2), "esp32", HZ, TIMEOUT).unwrap();
    board.advance_to(0);
    assert_eq!(board.error(), None);
    assert_eq!(board.stats().rx_bytes, 1);
    board.advance_to(cyc(20_000));
    let e = board.error().unwrap_or("no error");
    assert!(e.starts_with("[socket] peer test: closed the connection while the emulator wrote to it ("), "{e}");
}

/// Only the refusal a closed socket gets (EINVAL) is read past: any other failure to set the
/// timeout ends the wait, rather than reading under whatever timeout was set before.
#[test]
fn a_timeout_refused_otherwise_ends_the_wait() {
    use esp_soc::BoardModel;
    let says = format!("{HELLO_NOW}{{\"type\":\"done\",\"quiet_until\":null}}\n");
    let mut conn = Gone::new(&says, None, 2);
    conn.refuse = std::io::ErrorKind::Other;
    let mut board = SocketBoard::over("test".into(), conn, "esp32", HZ, TIMEOUT).unwrap();
    board.advance_to(0);
    let e = board.error().unwrap_or("no error");
    assert!(e.starts_with("[socket] peer test: closed the connection while the emulator waited for done after sync t=0 ("), "{e}");
}

/// Malformed peer output is a protocol error naming the field, not a panic.
#[cfg(unix)]
#[test]
fn bad_peer_messages_are_errors() {
    for (reply, expect) in [
        ("{\"type\":\"hello\",\"version\":2}", "speaks protocol version 2"),
        ("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":-5}", "latency: expected nanoseconds or null"),
        ("{\"type\":\"hello\",\"version\":1,\"latency\":null}", "hello without quiet_until (null: never)"),
        ("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null,\"uarts\":[40]}", "uarts: bad port"),
        ("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null,\"gpio\":[40]}", "(this chip has 40)"),
        ("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null,\"gpio\":25}", "gpio: expected an array"),
        ("not json", "bad message"),
    ] {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        std::io::Write::write_all(&mut &b, format!("{reply}\n").as_bytes()).unwrap();
        let e = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, TIMEOUT).err().expect(reply);
        assert!(e.starts_with("[socket] peer test: ") && e.contains(expect), "{reply}: {e}");
    }
    for (rx, expect) in [
        ("{\"type\":\"uart_rx\",\"t\":0,\"pin\":40,\"baud\":115200,\"data\":\"41\"}", "pin: expected an integer in 0..=39"),
        ("{\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":0,\"data\":\"41\"}", "baud: expected an integer"),
        ("{\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":115200,\"data\":\"4\"}", "data must be hex"),
        ("{\"type\":\"spi_rx\",\"t\":0}", "unexpected message \"spi_rx\""),
        ("{\"type\":\"gpio_in\",\"t\":0,\"pin\":4,\"level\":2}", "level: expected 0 or 1"),
        ("{\"type\":\"gpio_in\",\"t\":0,\"pin\":4}", "level: expected 0 or 1"),
        ("{\"type\":\"gpio_in\",\"t\":0,\"pin\":40,\"level\":1}", "pin: expected an integer in 0..=39"),
        ("{\"type\":\"release\",\"t\":0,\"pin\":-1}", "pin: expected an integer in 0..=39"),
        ("{\"type\":\"release\",\"pin\":4}", "release without t"),
        ("{\"type\":\"done\",\"latency\":0}", "done without quiet_until (null: never)"),
    ] {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        std::io::Write::write_all(&mut &b, format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}}\n{rx}\n").as_bytes()).unwrap();
        let board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, TIMEOUT).unwrap();
        let mut m = machine(board);
        m.max_cycles = HZ / 1000;
        assert!(matches!(m.run(u64::MAX), Stop::Halted));
        let report = m.bus.board.report();
        assert!(report.contains(expect), "{rx}: {report}");
        drop(b);
    }
}

/// A peer that stops answering (or never reads what it is sent) is given up on after the timeout,
/// from the moment the sync went out, not left to stall the run.
#[cfg(unix)]
#[test]
fn a_silent_peer_times_out() {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    std::io::Write::write_all(&mut &b, b"{\"type\":\"hello\",\"version\":1,\"quiet_until\":1000,\"latency\":null}\n{\"type\":\"log\",").unwrap();
    let board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, TIMEOUT).unwrap();
    let mut m = machine(board);
    m.max_cycles = HZ / 1000;
    let t0 = std::time::Instant::now();
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let waited = t0.elapsed();
    let report = m.bus.board.report();
    let prefix = "[socket] peer test: no answer within 300ms while the emulator waited for done after sync t=";
    let t: u64 = report.split(prefix).nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|t| t.parse().ok()).unwrap_or_else(|| panic!("{report}"));
    // the first device tick at or after quiet_until (1600 ns, one 64-instruction quantum, when written)
    assert!((1000..1000 + SLACK).contains(&t), "sync at {t} ns: {report}");
    assert!(waited >= TIMEOUT && waited < TIMEOUT * 10, "{waited:?}");
    drop(b);
}

/// A long line (a recording replayed as one `uart_rx`) arrives in many reads and is taken whole.
#[cfg(unix)]
#[test]
fn a_long_line_arrives_in_pieces() {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let data = "41".repeat(200_000);
    let feeder = std::thread::spawn(move || {
        let mut w = &b;
        std::io::Write::write_all(&mut w, b"{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}\n").unwrap();
        let line = format!("{{\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":115200,\"data\":\"{data}\"}}\n{{\"type\":\"done\",\"quiet_until\":null}}\n");
        for piece in line.as_bytes().chunks(1000) { std::io::Write::write_all(&mut w, piece).unwrap(); }
        b
    });
    let board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, std::time::Duration::from_secs(10)).unwrap();
    let mut m = machine(board);
    m.max_cycles = HZ / 1000;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let report = m.bus.board.report();
    // all of it scheduled; in 1 ms the guest echoes the first 11 characters (86.8 µs each) after its AT\r ATI\r
    assert!(report.contains("1 syncs, 18 bytes to it, 200000 from it, 0 guest resets") && !report.contains('\n'), "{report}");
    drop(feeder.join().unwrap());
}

/// The board on one end of a socket pair whose other end has already said `peer_says`; nothing
/// reads what the board writes.
#[cfg(unix)]
fn scripted(peer_says: &str, timeout: std::time::Duration) -> (SocketBoard, std::os::unix::net::UnixStream) {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    std::io::Write::write_all(&mut &b, peer_says.as_bytes()).unwrap();
    (SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, timeout).unwrap(), b)
}
/// The first bus cycle at or after `ns`.
fn cyc(ns: u64) -> u64 { (ns as u128 * HZ as u128).div_ceil(1_000_000_000) as u64 }
#[cfg(unix)]
fn uart1() -> esp_soc::uart::UartRoute { esp_soc::uart::UartRoute::new(1, 1 << 27, Some(26), Some(115_200)) }

/// The receive queue holds about one byte per received byte, and refuses to hold more than its
/// limit (a named protocol error, not unbounded memory).
#[cfg(unix)]
#[test]
fn the_receive_queue_is_compact_and_bounded() {
    use esp_soc::BoardModel;
    let n = 2 << 20;
    for limit in [esp32sim::socket_board::RX_QUEUE_MAX, 1 << 20] {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let feeder = std::thread::spawn(move || {
            let mut w = &b;
            let line = format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}}\n{{\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":115200,\"data\":\"{}\"}}\n{{\"type\":\"done\",\"quiet_until\":null}}\n", "5a".repeat(n));
            std::io::Write::write_all(&mut w, line.as_bytes()).unwrap();
            b
        });
        let mut board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, std::time::Duration::from_secs(10)).unwrap();
        board.set_limits(esp32sim::socket_board::LINE_MAX, limit);
        board.advance_to(0);
        let _b = feeder.join().unwrap();
        if limit > n {
            assert_eq!(board.error(), None);
            let held = board.rx_queue_memory();
            assert!((n..n + 4096).contains(&held), "{held} bytes held for {n} received");
            let first = board.uart_rx(cyc(CHAR_NS));
            assert_eq!(first.iter().map(|i| i.data.len()).sum::<usize>(), 1, "one character per character time");
        } else {
            let e = board.error().unwrap_or("");
            let held = n + esp32sim::socket_board::RX_MESSAGE_COST;
            assert!(e.contains(&format!("would hold {held} bytes of received data not yet on the line ({} more per message); the limit is {limit}", esp32sim::socket_board::RX_MESSAGE_COST)), "{e}");
            assert_eq!(board.rx_queue_memory(), 0);
        }
    }
}

/// A `quiet_until` earlier than `MIN_QUIET_NS` after its sync (at or before it: "at any
/// moment"; or just after it) costs one exchange per `MIN_QUIET_NS`, and the board never syncs
/// twice at one cycle (a GPIO read and a tick both advance it). "At any moment" promised only what
/// follows that sync: a `uart_rx` stamped between it and the next is not late, one stamped before
/// it is.
#[cfg(unix)]
#[test]
fn a_quiet_until_in_the_past_costs_one_sync_per_min_step() {
    use esp_soc::BoardModel;
    let step = esp32sim::socket_board::MIN_QUIET_NS;
    let rx = |t: u64| format!("{{\"type\":\"uart_rx\",\"t\":{t},\"pin\":26,\"baud\":115200,\"data\":\"41\"}}\n");
    // Syncs come at 0, 10, 20 and 30 µs: quiet_until 0 at the first, then t + 1, t - 5 µs, t + 9 µs.
    // The uart_rx at 5 and 15 µs keep a promise; the one at 17 µs, sent at the sync at 30 µs, is
    // from before the sync at 20 µs where the peer said "at any moment".
    let says = format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}}\n\
        {{\"type\":\"done\",\"quiet_until\":0}}\n{}{{\"type\":\"done\",\"quiet_until\":{}}}\n{}{{\"type\":\"done\",\"quiet_until\":{}}}\n{}{{\"type\":\"done\",\"quiet_until\":{}}}\n",
        rx(step / 2), step + 1, rx(step + step / 2), 2 * step - 5000, rx(2 * step - 3000), 3 * step + 9000);
    let (mut board, _b) = scripted(&says, TIMEOUT);
    board.advance_to(0);
    board.advance_to(0);
    assert_eq!(board.stats().syncs, 1);
    for k in 1..=3 {
        assert_eq!(board.next_deadline(), Some(cyc(k * step)), "sync {k}");
        board.advance_to(cyc(k * step) - 1);
        assert_eq!(board.stats().syncs, k);
        board.advance_to(cyc(k * step));
        board.advance_to(cyc(k * step));
        assert_eq!(board.stats().syncs, k + 1);
    }
    assert_eq!(board.next_deadline(), Some(cyc(4 * step)));
    assert_eq!(board.error(), None);
    assert_eq!(board.stats().late_rx, 1, "{}", board.report());
}

/// With no latency, an event at the cycle of the last sync waits for the next cycle: never two
/// syncs at one cycle, however often the bus advances the board there.
#[cfg(unix)]
#[test]
fn never_two_syncs_at_one_cycle() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted(&format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":0}}\n{}", "{\"type\":\"done\",\"quiet_until\":null}\n".repeat(2)), TIMEOUT);
    let c = cyc(5000);
    board.uart_tx(c, uart1(), b'A');
    board.advance_to(c);
    assert_eq!(board.stats().syncs, 1);
    board.uart_tx(c, uart1(), b'B');
    board.advance_to(c);
    board.advance_to(c);
    assert_eq!(board.stats().syncs, 1, "a second sync at the same cycle");
    assert_eq!(board.next_deadline(), Some(c + 1));
    board.advance_to(c + 1);
    assert_eq!(board.stats().syncs, 2);
}

/// A `uart_rx` stamped before the sync that brought it starts on the line at that sync, and one
/// stamped before the peer's own promise is counted as late.
#[cfg(unix)]
#[test]
fn a_uart_rx_from_the_past_starts_at_its_sync() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":1000000,\"latency\":null}\n\
        {\"type\":\"uart_rx\",\"t\":500000,\"pin\":26,\"baud\":115200,\"data\":\"41\"}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    let sync = cyc(1_000_000) + 7;
    board.advance_to(sync);
    assert_eq!(board.stats().syncs, 1);
    let due = board.next_deadline().unwrap();
    assert_eq!(due, sync + cyc(CHAR_NS), "one character after the sync, not after t=500000");
    assert!(board.uart_rx(due - 1).is_empty());
    assert_eq!(board.uart_rx(due).len(), 1);
    assert_eq!(board.stats().late_rx, 1);
    assert!(board.report().contains(", 1 message stamped before the peer's promises allowed"), "{}", board.report());
}

/// A `done` with a new `latency` moves the next sync after an event, and a guest reset is an event
/// the peer has one latency to answer.
#[cfg(unix)]
#[test]
fn latency_from_done_and_resets_set_the_next_sync() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":1000}\n\
        {\"type\":\"done\",\"quiet_until\":null,\"latency\":50000}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    assert_eq!(board.next_deadline(), None, "nothing to answer, nothing of its own");
    board.uart_tx(cyc(2000), uart1(), b'A');
    assert_eq!(board.next_deadline(), Some(cyc(3000)));
    board.advance_to(cyc(3000));
    assert_eq!(board.stats().syncs, 1);
    board.uart_tx(cyc(10_000), uart1(), b'B');
    assert_eq!(board.next_deadline(), Some(cyc(60_000)), "the latency the done named");
    board.advance_to(cyc(60_000));
    board.guest_reset(cyc(100_000), 12);
    assert_eq!(board.next_deadline(), Some(cyc(150_000)), "one latency after the reset");
    assert_eq!(board.error(), None);
}

/// A line longer than the limit is an error, whether it is still arriving or already complete.
#[cfg(unix)]
#[test]
fn a_line_over_the_limit_is_an_error() {
    use esp_soc::BoardModel;
    for complete in [false, true] {
        let tail = if complete { "\"}\n" } else { "" };
        let (mut board, _b) = scripted(&format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}}\n{{\"type\":\"log\",\"line\":\"{}{tail}", "x".repeat(3000)), TIMEOUT);
        board.set_limits(1000, esp32sim::socket_board::RX_QUEUE_MAX);
        board.advance_to(0);
        assert!(board.error().is_some_and(|e| e.contains("sent a line longer than 1000 bytes")), "complete {complete}: {:?}", board.error());
    }
}

/// A peer that hangs up while the board is writing to it is named as having closed the
/// connection, not left as a bare broken pipe.
#[cfg(unix)]
#[test]
fn a_peer_gone_while_written_to_is_named() {
    use esp_soc::BoardModel;
    let (mut board, b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null}\n", TIMEOUT);
    drop(b);
    for i in 0..1u64 << 20 {
        board.uart_tx(i / 256, uart1(), b'U');
        if board.error().is_some() { break; }
    }
    let e = board.error().unwrap_or("no error");
    assert!(e.contains("[socket] peer test: closed the connection while the emulator wrote to it"), "{e}");
}

/// A peer that never reads what the board writes fails at the write timeout, not never.
#[cfg(unix)]
#[test]
fn a_peer_that_never_reads_times_out() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null}\n", TIMEOUT);
    let t0 = std::time::Instant::now();
    for i in 0..64u64 << 20 {
        board.uart_tx(i / 256, uart1(), b'U');
        if board.error().is_some() { break; }
    }
    let waited = t0.elapsed();
    let e = board.error().unwrap_or("no error");
    assert!(e.contains("took nothing the emulator wrote for 300ms"), "{e}");
    assert!(waited >= TIMEOUT, "{waited:?}");
}

/// A `uart_rx` stamped at the peer's `quiet_until` is not late when the sync that brings it comes
/// later than that, as it does when the board sees time only at device ticks.
#[cfg(unix)]
#[test]
fn a_uart_rx_at_its_promise_is_not_late_when_the_sync_comes_later() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":1000,\"latency\":null}\n\
        {\"type\":\"uart_rx\",\"t\":1000,\"pin\":26,\"baud\":115200,\"data\":\"41\"}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    board.advance_to(cyc(1600));
    assert_eq!(board.stats().syncs, 1);
    assert_eq!(board.stats().late_rx, 0, "{}", board.report());
    assert_eq!(board.error(), None);
}

/// Messages due at the same cycle on two pins come out in the order they arrived, whatever the
/// pins' numbers: part of a reproducible run.
#[cfg(unix)]
#[test]
fn a_tie_between_pins_goes_to_the_earlier_message() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}\n\
        {\"type\":\"uart_rx\",\"t\":0,\"pin\":27,\"baud\":115200,\"data\":\"41\"}\n\
        {\"type\":\"uart_rx\",\"t\":0,\"pin\":26,\"baud\":115200,\"data\":\"42\"}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    board.advance_to(0);
    let due = board.next_deadline().unwrap();
    let got: Vec<(u8, Vec<u8>)> = board.uart_rx(due).into_iter().map(|i| (i.pin, i.data)).collect();
    assert_eq!(got, [(27, b"A".to_vec()), (26, b"B".to_vec())]);
}

/// A message that arrives while another pin's byte is the next one due, and is due before it,
/// comes out first: the board's cached next byte follows every arrival.
#[cfg(unix)]
#[test]
fn a_later_message_due_sooner_comes_out_first() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted(&format!("{HELLO_NOW}\
        {{\"type\":\"uart_rx\",\"t\":1000000,\"pin\":27,\"baud\":115200,\"data\":\"41\"}}\n{{\"type\":\"done\",\"quiet_until\":100000}}\n\
        {{\"type\":\"uart_rx\",\"t\":100000,\"pin\":26,\"baud\":115200,\"data\":\"42\"}}\n{{\"type\":\"done\",\"quiet_until\":null}}\n"), TIMEOUT);
    let char_cycles = (10 * HZ).div_ceil(115_200);
    board.advance_to(0);
    assert_eq!(board.next_deadline(), Some(cyc(100_000)), "the sync before GPIO27's byte");
    board.advance_to(cyc(100_000));
    assert_eq!(board.stats().syncs, 2);
    let first = cyc(100_000) + char_cycles;
    assert_eq!(board.next_deadline(), Some(first), "GPIO26's byte, not GPIO27's at {}", cyc(1_000_000) + char_cycles);
    let got: Vec<(u8, Vec<u8>)> = board.uart_rx(first).into_iter().map(|i| (i.pin, i.data)).collect();
    assert_eq!(got, [(26, b"B".to_vec())]);
    assert_eq!(board.next_deadline(), Some(cyc(1_000_000) + char_cycles));
}

/// What a message counts against the receive limit comes back once it is on the line: a peer that
/// sends a long replay a batch per sync is held to what is queued, not to what it ever sent.
#[cfg(unix)]
#[test]
fn a_delivered_message_gives_back_its_count() {
    use esp_soc::BoardModel;
    let (n, cost) = (1000usize, esp32sim::socket_board::RX_MESSAGE_COST);
    let batch = |from: u64| (0..n as u64).map(|i| format!("{{\"type\":\"uart_rx\",\"t\":{},\"pin\":26,\"baud\":115200,\"data\":\"{:02x}\"}}\n", from + i * 2 * CHAR_NS, i as u8)).collect::<String>();
    let next = 200 * MS;
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let text = format!("{HELLO_NOW}{}{{\"type\":\"done\",\"quiet_until\":{next}}}\n{}{{\"type\":\"done\",\"quiet_until\":null}}\n", batch(0), batch(next));
    // The feeder keeps its end open until the board is done with it (a peer that went away would
    // break the board's next write). It gives up if the board stops reading: dropping the board
    // below closes the other end, so a refused batch fails the test rather than hangs it.
    let feeder = std::thread::spawn(move || { let _ = std::io::Write::write_all(&mut &b, text.as_bytes()); b });
    let mut board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, std::time::Duration::from_secs(10)).unwrap();
    board.set_limits(esp32sim::socket_board::LINE_MAX, n * (1 + cost));
    board.advance_to(0);
    assert_eq!(board.error(), None, "the first batch fills the limit exactly");
    // One delivery per message (twice that allowed); a deadline that doesn't move on fails here rather than spinning.
    let (mut got, mut calls) = (0, 0);
    while let Some(due) = board.next_deadline().filter(|&d| d < cyc(next)) {
        calls += 1;
        assert!(calls <= 2 * n, "the deadline stays at {due} after {got} bytes");
        got += board.uart_rx(due).iter().map(|i| i.data.len()).sum::<usize>();
    }
    assert_eq!(got, n, "the first batch is on the line before the next sync");
    board.advance_to(cyc(next));
    let (error, rx_bytes) = (board.error().map(str::to_string), board.stats().rx_bytes);
    drop(board);
    drop(feeder.join().unwrap());
    assert_eq!(error, None, "the second batch fits again");
    assert_eq!(rx_bytes, 2 * n as u64);
}

/// Bytes written at line rate, one character apart give or take a device tick (an echo, or an ISR
/// refilling the FIFO), go out one `uart_tx` message each, so each keeps its time.
#[cfg(unix)]
#[test]
fn bytes_at_line_rate_keep_their_own_times() {
    use esp_soc::BoardModel;
    use std::io::BufRead;
    let (mut board, b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":1000000}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    let tick = 1600;
    let mut t = 0;
    for (i, byte) in b"echo".iter().enumerate() {
        board.uart_tx(cyc(t), uart1(), *byte);
        t += if i % 2 == 0 { CHAR_NS - tick } else { CHAR_NS + tick };
    }
    board.advance_to(cyc(MS));
    assert_eq!(board.stats().syncs, 1);
    b.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut lines = BufReader::new(&b).lines().map(|l| l.unwrap()).skip(1);
    let tx: Vec<String> = lines.by_ref().take_while(|l| !l.contains("\"sync\"")).collect();
    assert_eq!(tx.len(), 4, "{tx:#?}");
    for (l, byte) in tx.iter().zip(b"echo") { assert!(l.contains(&format!("\"data\":\"{byte:02x}\"")), "{l}"); }
}

/// Many small `uart_rx` messages, sent up front as a replay with its timing kept, cost the board
/// little per tick and are bounded by their memory: each counts `RX_MESSAGE_COST` on top of its
/// byte.
#[cfg(unix)]
#[test]
fn many_small_messages_are_cheap_and_bounded() {
    use esp_soc::BoardModel;
    let cost = esp32sim::socket_board::RX_MESSAGE_COST;
    for (n, limit) in [(100_000usize, esp32sim::socket_board::RX_QUEUE_MAX), (1000, 1000 * (1 + cost) - 1)] {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let feeder = std::thread::spawn(move || {
            let mut text = String::from("{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null}\n");
            for i in 0..n as u64 { text += &format!("{{\"type\":\"uart_rx\",\"t\":{},\"pin\":{},\"baud\":115200,\"data\":\"{:02x}\"}}\n", i * 2 * CHAR_NS, 25 + i % 2, i as u8); }
            text += "{\"type\":\"done\",\"quiet_until\":null}\n";
            std::io::Write::write_all(&mut &b, text.as_bytes()).unwrap();
            b
        });
        let mut board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, std::time::Duration::from_secs(10)).unwrap();
        board.set_limits(esp32sim::socket_board::LINE_MAX, limit);
        board.advance_to(0);
        let _b = feeder.join().unwrap();
        if limit < n * (1 + cost) {
            let e = board.error().unwrap_or("");
            assert!(e.contains(&format!("would hold {} bytes of received data not yet on the line", n * (1 + cost))), "{e}");
            continue;
        }
        assert_eq!(board.error(), None);
        // Tick as the bus does, every 64 cycles, asking for input every tick and for the next
        // deadline after each delivery; a slow tick fails here rather than running for minutes.
        let (t0, limit) = (std::time::Instant::now(), std::time::Duration::from_secs(20));
        let (mut got, mut cycle, mut checked) = (Vec::new(), 0u64, false);
        while let Some(due) = board.next_deadline() {
            assert!(due > cycle, "the next byte is due at {due}, already passed at {cycle}");
            while cycle < due {
                cycle += 64;
                for i in board.uart_rx(cycle) { got.extend(i.data); }
                if cycle % (64 << 12) == 0 { assert!(t0.elapsed() < limit, "{} of {n} messages in {:?}", got.len(), t0.elapsed()); }
            }
            // A drained queue gives its memory back: about twice what the rest counts, at most.
            if !checked && got.len() >= n - 1000 {
                let left = n - got.len();
                assert!(board.rx_queue_memory() <= 2 * left * (1 + cost), "{} bytes held for {left} messages", board.rx_queue_memory());
                checked = true;
            }
        }
        assert_eq!(got.len(), n);
        assert!(got.iter().enumerate().all(|(i, &b)| b == i as u8), "in order");
        assert_eq!(board.rx_queue_memory(), 0);
    }
}

#[cfg(unix)]
fn edge(cycle: u64, pin: u8, level: bool) -> esp_soc::board::BoardEdge { esp_soc::board::BoardEdge { cycle, pin, level } }

/// A release takes a pad straight to its pull: a pulled-down line the peer drove low and then
/// released never rises, so a rising-edge interrupt on it does not latch. `POWER` pulls GPIO21
/// down; GPIO_PIN21's INT_TYPE is set to rising (1) before it runs. IDF v5.5.5 (as v4.4)
/// components/soc/esp32/register/soc/gpio_reg.h: GPIO_PIN21_REG 0xdc, INT_TYPE bits 7..9,
/// GPIO_STATUS_REG 0x44, GPIO_IN_REG 0x3c.
#[cfg(unix)]
#[test]
fn a_release_to_a_pull_down_raises_no_edge() {
    use emu_core::Bus;
    let (gpio, status, input, bit) = (0x3ff4_4000u32, 0x44, 0x3c, 1u32 << RI);
    let (board, _b) = scripted(&format!("{HELLO_NOW}\
        {{\"type\":\"gpio_in\",\"t\":1000000,\"pin\":{RI},\"level\":0}}\n{{\"type\":\"release\",\"t\":2000000,\"pin\":{RI}}}\n\
        {{\"type\":\"done\",\"quiet_until\":null}}\n"), TIMEOUT);
    let mut m = esp32::machine([0x24, 0x6f, 0x28, 0, 0x11, 0x22], 4 << 20);
    m.bus.board = Box::new(board);
    m.bus.attach_board_devices();
    m.bus.load_bytes(BASE, &POWER).unwrap();
    m.cores[0].pc = POWER_ENTRY;
    m.bus.write32(gpio + 0x88 + 4 * u32::from(RI), 1 << 7).unwrap();
    for (ms, released) in [(1, false), (3, true)] {
        m.max_cycles = HZ * ms / 1000;
        assert!(matches!(m.run(u64::MAX), Stop::Halted));
        assert_eq!(m.bus.read32(gpio + input).unwrap() & bit, 0, "GPIO{RI} low at {ms} ms");
        assert_eq!(m.bus.read32(gpio + status).unwrap() & bit, 0, "a rising edge latched on GPIO{RI} (released: {released})");
    }
    assert!(m.bus.board.report().contains(", 2 gpio_in/release from it") && !m.bus.board.report().contains('\n'), "{}", m.bus.board.report());
}

/// The peer's drives and releases reach the bus at the cycles they name, in time order whatever
/// order they arrived in, and in arrival order at one time. A pin released and driven again by
/// one advance would come out in the wrong order (the bus applies edges, then releases), so the
/// drive waits for the bus's next delivery.
#[cfg(unix)]
#[test]
fn gpio_in_and_release_reach_the_chip_in_order() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted(&format!("{HELLO_NOW}\
        {{\"type\":\"gpio_in\",\"t\":1000,\"pin\":4,\"level\":1}}\n{{\"type\":\"release\",\"t\":2000,\"pin\":4}}\n\
        {{\"type\":\"gpio_in\",\"t\":2000,\"pin\":4,\"level\":0}}\n{{\"type\":\"gpio_in\",\"t\":500,\"pin\":5,\"level\":true}}\n\
        {{\"type\":\"gpio_in\",\"t\":3000,\"pin\":7,\"level\":1}}\n{{\"type\":\"gpio_in\",\"t\":3000,\"pin\":6,\"level\":1}}\n\
        {{\"type\":\"release\",\"t\":3000,\"pin\":6}}\n{{\"type\":\"gpio_in\",\"t\":3000,\"pin\":7,\"level\":0}}\n\
        {{\"type\":\"done\",\"quiet_until\":null}}\n"), TIMEOUT);
    board.advance_to(0);
    assert!(board.take_edges().is_empty() && board.released_inputs().is_empty());
    assert_eq!(board.next_deadline(), Some(cyc(500)), "the drive due first, though it came last");
    board.advance_to(cyc(500) - 1);
    assert!(board.take_edges().is_empty(), "not before it is due");
    board.advance_to(cyc(500));
    assert_eq!(board.take_edges(), [edge(cyc(500), 5, true)]);
    assert_eq!(board.next_deadline(), Some(cyc(1000)));
    board.advance_to(cyc(2000));
    assert_eq!(board.take_edges(), [edge(cyc(1000), 4, true)]);
    assert_eq!(board.released_inputs(), [4]);
    assert_eq!(board.input_levels(), [(5, true)]);
    assert_eq!(board.next_deadline(), Some(cyc(2000) + 1), "the drive after the release, a cycle later");
    board.advance_to(cyc(2000) + 1);
    assert_eq!(board.take_edges(), [edge(cyc(2000), 4, false)]);
    assert!(board.released_inputs().is_empty());
    assert_eq!(board.input_levels(), [(4, false), (5, true)]);
    // At one time, in the order they came: GPIO7 high then low, GPIO6 driven then released.
    assert_eq!(board.next_deadline(), Some(cyc(3000)));
    board.advance_to(cyc(3000));
    assert_eq!(board.take_edges(), [edge(cyc(3000), 7, true), edge(cyc(3000), 6, true), edge(cyc(3000), 7, false)]);
    assert_eq!(board.released_inputs(), [6]);
    assert_eq!(board.input_levels(), [(4, false), (5, true), (7, false)]);
    assert_eq!(board.next_deadline(), None);
    assert_eq!((board.stats().gpio_in, board.stats().late_rx, board.error()), (8, 0, None));
    assert_eq!(board.rx_queue_memory(), 0, "a drained queue gives its memory back");
}

/// `gpio_out` goes only to a peer that asked for it in `hello`, for the pins it named; an enable
/// that changes no level is a change; each is an event the peer has one latency to answer; and a
/// guest reset releases what the peer saw driven before the `reset` itself, a pin driven low too.
#[cfg(unix)]
#[test]
fn gpio_out_goes_to_a_peer_that_asks_for_its_pins() {
    use esp_soc::BoardModel;
    use std::io::BufRead;
    for watch in ["", ",\"gpio\":[25]"] {
        let (mut board, b) = scripted(&format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":1000{watch}}}\n"), TIMEOUT);
        board.gpio_output_at(cyc(1000), &[(18, true)], 1 << 18, 1 << 18);
        assert_eq!(board.next_deadline(), None, "{watch}: not a pin the peer watches");
        board.gpio_output_at(cyc(2000), &[], 1 << 18 | 1 << 25, 1 << 18);
        board.gpio_output_at(cyc(3000), &[(25, true), (18, false)], 1 << 25, 1 << 25);
        board.gpio_output_at(cyc(4000), &[], 1 << 25 | 1 << 2, 1 << 25);
        board.guest_reset(cyc(5000), 12);
        let due = board.next_deadline();
        let gpio_out = board.stats().gpio_out;
        // The board is gone, so the read ends at the end of its stream.
        drop(board);
        let lines: Vec<String> = BufReader::new(&b).lines().map(|l| l.unwrap()).skip(1).collect();
        if watch.is_empty() {
            assert_eq!(lines, ["{\"type\":\"reset\",\"t\":5000,\"cause\":12}", "{\"type\":\"stop\",\"t\":5000}"]);
            assert_eq!((due, gpio_out), (Some(cyc(6000)), 0), "the reset alone is an event");
            continue;
        }
        assert_eq!(lines, [
            "{\"type\":\"gpio_out\",\"t\":2000,\"changes\":[],\"enable\":33554432,\"out\":0}",
            "{\"type\":\"gpio_out\",\"t\":3000,\"changes\":[[25,1]],\"enable\":33554432,\"out\":33554432}",
            "{\"type\":\"gpio_out\",\"t\":5000,\"changes\":[[25,0]],\"enable\":0,\"out\":0}",
            "{\"type\":\"reset\",\"t\":5000,\"cause\":12}",
            "{\"type\":\"stop\",\"t\":5000}",
        ]);
        assert_eq!((due, gpio_out), (Some(cyc(3000)), 3), "one latency after the first gpio_out");
    }
    // A pin driven low, none high: the reset still tells the peer the chip stopped driving it.
    let (mut board, b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":null,\"latency\":null,\"gpio\":[25]}\n", TIMEOUT);
    board.gpio_output_at(cyc(1000), &[(25, false)], 1 << 25, 0);
    board.guest_reset(cyc(2000), 12);
    drop(board);
    let lines: Vec<String> = BufReader::new(&b).lines().map(|l| l.unwrap()).skip(1).collect();
    assert_eq!(lines, [
        "{\"type\":\"gpio_out\",\"t\":1000,\"changes\":[[25,0]],\"enable\":33554432,\"out\":0}",
        "{\"type\":\"gpio_out\",\"t\":2000,\"changes\":[],\"enable\":0,\"out\":0}",
        "{\"type\":\"reset\",\"t\":2000,\"cause\":12}",
        "{\"type\":\"stop\",\"t\":2000}",
    ]);
}

/// A drive stamped before the peer's own promises allowed is delivered at the sync that brought
/// it, and counted.
#[cfg(unix)]
#[test]
fn a_gpio_in_from_the_past_is_delivered_at_its_sync() {
    use esp_soc::BoardModel;
    let (mut board, _b) = scripted("{\"type\":\"hello\",\"version\":1,\"quiet_until\":1000000,\"latency\":null}\n\
        {\"type\":\"gpio_in\",\"t\":500000,\"pin\":4,\"level\":1}\n{\"type\":\"done\",\"quiet_until\":null}\n", TIMEOUT);
    let sync = cyc(1_000_000) + 7;
    board.advance_to(sync);
    assert_eq!(board.take_edges(), [edge(sync, 4, true)]);
    assert_eq!(board.stats().late_rx, 1);
    assert!(board.report().contains(", 0 gpio_out to it, 1 gpio_in/release from it, 1 message stamped before the peer's promises allowed"), "{}", board.report());
}

/// Each queued drive or release counts `RX_MESSAGE_COST` against the receive limit, and gives it
/// back once the bus has it.
#[cfg(unix)]
#[test]
fn queued_gpio_events_count_against_the_limit() {
    use esp_soc::BoardModel;
    let cost = esp32sim::socket_board::RX_MESSAGE_COST;
    let drive = |t: u64| format!("{{\"type\":\"gpio_in\",\"t\":{t},\"pin\":4,\"level\":{}}}\n", t / 1000 % 2);
    for third in [false, true] {
        let more = if third { drive(3000) } else { String::new() };
        let (mut board, _b) = scripted(&format!("{HELLO_NOW}{}{}{more}{{\"type\":\"done\",\"quiet_until\":10000}}\n{}{}{{\"type\":\"done\",\"quiet_until\":null}}\n",
            drive(1000), drive(2000), drive(11_000), drive(12_000)), TIMEOUT);
        board.set_limits(esp32sim::socket_board::LINE_MAX, 2 * cost);
        board.advance_to(0);
        if third {
            let e = board.error().unwrap_or("no error");
            assert!(e.contains(&format!("would hold {} bytes", 3 * cost)), "{e}");
            assert_eq!(board.rx_queue_memory(), 0, "a board given up on holds nothing");
            continue;
        }
        assert_eq!(board.error(), None);
        board.advance_to(cyc(2000));
        assert_eq!(board.take_edges().len(), 2);
        board.advance_to(cyc(10_000));
        assert_eq!((board.stats().syncs, board.error()), (2, None), "the next two fit again");
    }
}

/// Drives and releases cost little however the peer orders them: here each one arrives between
/// the earlier and the later ones already queued, which would cost a sorted list a move of half
/// of them per arrival. They still reach the bus in time order.
#[cfg(unix)]
#[test]
fn gpio_events_in_any_order_are_cheap() {
    use esp_soc::BoardModel;
    let n = 400_000u64;
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let feeder = std::thread::spawn(move || {
        let mut text = String::from(HELLO_NOW);
        // 0, n-1, 1, n-2, 2, ...: every arrival lands in the middle of what is queued.
        for i in 0..n { let k = if i % 2 == 0 { i / 2 } else { n - 1 - i / 2 }; text += &format!("{{\"type\":\"gpio_in\",\"t\":{},\"pin\":4,\"level\":{}}}\n", 1000 * (k + 1), k % 2); }
        text += "{\"type\":\"done\",\"quiet_until\":null}\n";
        std::io::Write::write_all(&mut &b, text.as_bytes()).unwrap();
        b
    });
    let mut board = SocketBoard::over("test".into(), Box::new(a), "esp32", HZ, std::time::Duration::from_secs(20)).unwrap();
    let t0 = std::time::Instant::now();
    board.advance_to(0);
    let _b = feeder.join().unwrap();
    let queued = t0.elapsed();
    assert_eq!(board.error(), None);
    let (mut got, mut last) = (0u64, 0u64);
    while let Some(due) = board.next_deadline() {
        board.advance_to(due);
        for e in board.take_edges() { assert!(e.cycle >= last && e.level == (got % 2 == 1), "edge {got}: {e:?}"); last = e.cycle; got += 1; }
    }
    assert_eq!(got, n);
    // 0.2 s here; a sorted list that moves half of them per arrival took 15 s.
    assert!(queued < std::time::Duration::from_secs(10), "{n} events queued in {queued:?}");
}

/// Every chip's reboot path calls `guest_reset` once per chip reset, with the cause the ROM will
/// report and the board's own clock (the time of its last `advance_to`: bus cycles, emulated ns on
/// the S31), and not at power-on.
#[test]
fn guest_reset_reaches_the_board_on_every_chip() {
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Seen { advanced: u64, resets: Vec<(u64, u32)> }
    struct Probe(Rc<RefCell<Seen>>);
    impl esp_soc::BoardModel for Probe {
        fn name(&self) -> &'static str { "reset-probe" }
        fn advance_to(&mut self, cycle: u64) { self.0.borrow_mut().advanced = cycle; }
        // always due, so every chip advances the board each tick (the C3 only advances a due board)
        fn next_deadline(&self) -> Option<u64> { Some(self.0.borrow().advanced + 1) }
        fn guest_reset(&mut self, cycle: u64, cause: u32) { self.0.borrow_mut().resets.push((cycle, cause)); }
    }
    fn chip<S: Soc>(_: &esp_soc::Machine<S>) -> &'static str { S::NAME }
    macro_rules! check {
        ($m:expr, $clock_is_cycles:expr) => {{
            let mut m = $m;
            let seen = Rc::new(RefCell::new(Seen::default()));
            m.bus.board = Box::new(Probe(seen.clone()));
            m.bus.attach_board_devices();
            let name = chip(&m);
            assert!(seen.borrow().resets.is_empty(), "{name}: attaching is not a reset");
            for _ in 0..100 { emu_core::Bus::tick(&mut m.bus, 1000); }
            m.bus.request_reset(12);
            let cause = m.reboot();
            assert_eq!(cause, 12, "{name}");
            let s = seen.borrow();
            assert!(s.advanced > 0, "{name}: the board's clock did not move");
            assert_eq!(s.resets, [(s.advanced, 12)], "{name}: reset at the board's clock");
            assert_eq!(s.advanced == m.bus.cycles(), $clock_is_cycles, "{name}: board clock {} vs bus cycles {}", s.advanced, m.bus.cycles());
        }};
    }
    use esp_soc::SocBus as _;
    check!(esp32::machine([0; 6], 4 << 20), true);
    check!(esp32s3::machine([0; 6]), true);
    check!(esp32c3::machine([0; 6], 4 << 20), true);
    check!(esp32c6::machine([0; 6], 4 << 20), true);
    check!(esp32p4::machine_rev::<esp32p4::RevLt3>([0; 6], 16 << 20), true);
    check!(esp32s31::machine([0; 6], 2 << 20), false);
}

/// `link_s3.S`, for the S3: assembled with `xtensa-esp32s3-elf-as --text-section-literals` (binutils
/// 2.43.1, esp-14.2.0_20260121) and linked at 0x40378000; nine literals, then `_start` at
/// 0x40378024. Like `MODEM` and `POWER` together: UART1 on GPIO17 (TX) and GPIO18 (RX) at 115190
/// baud sends `AT\r`, then echoes what it receives, while GPIO4 (pulled down) is copied to GPIO38,
/// a pin in the second GPIO bank:
/// ```text
/// _start: l32r a2, 0x60009000      # IO_MUX
///         l32r a3, 0x1000; s32i a3, a2, 0x48; s32i a3, a2, 0x9c   # GPIO17, 38: MCU_SEL 1 (GPIO)
///         l32r a3, 0x1200; s32i a3, a2, 0x4c                      # GPIO18: FUN_IE, MCU_SEL 1
///         l32r a3, 0x1280; s32i a3, a2, 0x14                      # GPIO4: FUN_IE, FUN_PD, MCU_SEL 1
///         l32r a7, 0x60004000; addmi a8, a7, 0x500                # GPIO
///         movi a3, 15; s32i a3, a8, 0x98                          # FUNC17_OUT_SEL = U1TXD (15)
///         movi a3, 0x92; s32i a3, a7, 0x190                       # FUNC15_IN_SEL (U1RXD) = SIG_IN_SEL | 18
///         l32r a3, 1 << 17; s32i a3, a7, 0x24                     # ENABLE_W1TS: GPIO17
///         movi a3, 1 << 6; s32i a3, a7, 0x30                      # ENABLE1_W1TS: GPIO38
///         l32r a2, 0x60010000      # UART1
///         l32r a3, 0x03701000; s32i a3, a2, 0x78                  # CLK_CONF: its reset value, XTAL / 2
///         l32r a3, 173 | 10 << 20; s32i a3, a2, 0x14              # CLKDIV: 20 MHz / 173.625 = 115190 baud
///         movi a3, 'A'; s32i a3, a2, 0; movi a3, 'T'; s32i a3, a2, 0; movi a3, 13; s32i a3, a2, 0
/// loop:   l32i a4, a2, 0x1c; extui a4, a4, 0, 10; beqz a4, pins   # STATUS.RXFIFO_CNT
///         l32i a5, a2, 0; s32i a5, a2, 0                          # echo one byte
/// pins:   l32i a4, a7, 0x3c; extui a4, a4, 4, 1                   # GPIO_IN: GPIO4
///         slli a4, a4, 6; s32i a4, a7, 0x10; j loop               # GPIO_OUT1: to GPIO38
/// ```
/// Register offsets: IDF v5.5.5 components/soc/esp32s3/register/soc/io_mux_reg.h
/// (PERIPHS_IO_MUX_GPIO4_U 0x14, PERIPHS_IO_MUX_DAC_1_U 0x48 and PERIPHS_IO_MUX_DAC_2_U 0x4c, the
/// S2's names, aliased IO_MUX_GPIO17_REG and IO_MUX_GPIO18_REG, PERIPHS_IO_MUX_GPIO38_U 0x9c;
/// FUN_PD bit 7, FUN_IE bit 9, MCU_SEL bits 12..14; GPIO function 1: FUNC_GPIO4_GPIO4,
/// FUNC_DAC_1_GPIO17, FUNC_DAC_2_GPIO18, FUNC_GPIO38_GPIO38), gpio_reg.h (GPIO_OUT1_REG 0x10,
/// GPIO_ENABLE_W1TS_REG 0x24, GPIO_ENABLE1_W1TS_REG 0x30, GPIO_IN_REG 0x3c,
/// GPIO_FUNC0_IN_SEL_CFG_REG 0x154 with GPIO_SIG0_IN_SEL bit 7, GPIO_FUNC0_OUT_SEL_CFG_REG 0x554),
/// uart_reg.h (UART_CLKDIV_REG 0x14 with UART_CLKDIV_FRAG bits 20..23, UART_STATUS_REG 0x1c with
/// RXFIFO_CNT bits 0..9, UART_CLK_CONF_REG 0x78: SCLK_DIV_NUM 1, SCLK_SEL 3 (XTAL), SCLK_EN,
/// TX_SCLK_EN and RX_SCLK_EN at reset) and include/soc/gpio_sig_map.h (U1RXD_IN_IDX / U1TXD_OUT_IDX
/// 15), the same in v4.4.8, where the register headers are under include/soc/. The S3's IO_MUX
/// pulls work on its RTC pads too (soc_caps.h SOC_GPIO_SUPPORT_RTC_INDEPENDENT, v5.5.5 and v4.4.8).
const LINK_S3: [u8; 136] = [
    0x00, 0x90, 0x00, 0x60, 0x00, 0x10, 0x00, 0x00, 0x00, 0x12, 0x00, 0x00, 0x80, 0x12, 0x00, 0x00, 0x00, 0x40, 0x00, 0x60,
    0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x60, 0x00, 0x10, 0x70, 0x03, 0xad, 0x00, 0xa0, 0x00, 0x21, 0xf7, 0xff, 0x31,
    0xf7, 0xff, 0x32, 0x62, 0x12, 0x32, 0x62, 0x27, 0x31, 0xf6, 0xff, 0x32, 0x62, 0x13, 0x31, 0xf5, 0xff, 0x39, 0x52, 0x71,
    0xf5, 0xff, 0x82, 0xd7, 0x05, 0x0c, 0xf3, 0x32, 0x68, 0x26, 0x32, 0xa0, 0x92, 0x32, 0x67, 0x64, 0x31, 0xf2, 0xff, 0x39,
    0x97, 0x4c, 0x03, 0x39, 0xc7, 0x21, 0xf0, 0xff, 0x31, 0xf1, 0xff, 0x32, 0x62, 0x1e, 0x31, 0xf0, 0xff, 0x39, 0x52, 0x4c,
    0x13, 0x39, 0x02, 0x5c, 0x43, 0x39, 0x02, 0x0c, 0xd3, 0x39, 0x02, 0x48, 0x72, 0x40, 0x40, 0x94, 0x8c, 0x24, 0x58, 0x02,
    0x59, 0x02, 0x48, 0xf7, 0x40, 0x44, 0x04, 0xa0, 0x44, 0x11, 0x49, 0x47, 0xc6, 0xf9, 0xff, 0x00,
];
const LINK_S3_BASE: u32 = 0x4037_8000;
const LINK_S3_ENTRY: u32 = 0x4037_8024;

/// `link_c6.S`, the same program for the C6: assembled with `riscv32-esp-elf-as
/// -march=rv32imac_zicsr` (`.option norvc`; binutils 2.43.1, esp-14.2.0_20260121) and linked at
/// 0x40810000. UART1 on GPIO5 (TX) and GPIO4 (RX), GPIO2 (pulled down) copied to GPIO3:
/// ```text
/// _start: li a0, 0x60090000        # IO_MUX
///         li t0, 0x1000; sw t0, 0x18(a0); sw t0, 0x10(a0)          # GPIO5, 3: MCU_SEL 1 (GPIO)
///         li t0, 0x1200; sw t0, 0x14(a0)                           # GPIO4: FUN_IE, MCU_SEL 1
///         li t0, 0x1280; sw t0, 0x0c(a0)                           # GPIO2: FUN_IE, FUN_PD, MCU_SEL 1
///         li a1, 0x60091000        # GPIO
///         li t0, 9; sw t0, 0x568(a1)                               # FUNC5_OUT_SEL = U1TXD (9)
///         li t0, 0x84; sw t0, 0x178(a1)                            # FUNC9_IN_SEL (U1RXD) = SIG_IN_SEL | 4
///         li t0, 1 << 5 | 1 << 3; sw t0, 0x24(a1)                  # ENABLE_W1TS: GPIO5, GPIO3
///         li a2, 0x60096000        # PCR
///         li t0, 0x00701000; sw t0, 0x10(a2)                       # UART1_SCLK_CONF: XTAL / 2, SCLK_EN
///         li a2, 0x60001000        # UART1
///         li t0, 173 | 10 << 20; sw t0, 0x14(a2)                   # CLKDIV_SYNC: 115190 baud
///         li t0, 1; sw t0, 0x98(a2)                                # REG_UPDATE
///         li t0, 'A'; sw t0, 0(a2); li t0, 'T'; sw t0, 0(a2); li t0, 13; sw t0, 0(a2)
/// loop:   lw t1, 0x1c(a2); andi t1, t1, 0xff; beqz t1, pins       # STATUS.RXFIFO_CNT
///         lw t2, 0(a2); sw t2, 0(a2)                               # echo one byte
/// pins:   lw t1, 0x3c(a1); srli t1, t1, 2; andi t1, t1, 1          # GPIO_IN: GPIO2
///         slli t1, t1, 3; sw t1, 4(a1); j loop                     # GPIO_OUT: to GPIO3
/// ```
/// Register offsets: IDF v5.5.5 components/soc/esp32c6/register/soc/io_mux_reg.h
/// (PERIPHS_IO_MUX_GPIO2_U 0xc, GPIO3_U 0x10, MTMS_U (GPIO4) 0x14, MTDI_U (GPIO5) 0x18; FUN_PD bit
/// 7, FUN_IE bit 9, MCU_SEL bits 12..14, GPIO function 1), gpio_reg.h (GPIO_OUT_REG 0x4,
/// GPIO_ENABLE_W1TS_REG 0x24, GPIO_IN_REG 0x3c, GPIO_FUNC0_IN_SEL_CFG_REG 0x154 with
/// GPIO_SIG0_IN_SEL bit 7, GPIO_FUNC0_OUT_SEL_CFG_REG 0x554), pcr_reg.h (PCR_UART1_SCLK_CONF_REG
/// 0x10: SCLK_DIV_NUM bits 12..19, SCLK_SEL bits 20..21 (3: XTAL), SCLK_EN bit 22), uart_reg.h
/// (UART_CLKDIV_SYNC_REG 0x14, UART_STATUS_REG 0x1c with RXFIFO_CNT bits 0..7, UART_REG_UPDATE_REG
/// 0x98) and include/soc/gpio_sig_map.h (U1RXD_IN_IDX / U1TXD_OUT_IDX 9). The C6 came with IDF
/// v5.1, so there is no v4.4 to compare.
const LINK_C6: [u8; 172] = [
    0x37, 0x05, 0x09, 0x60, 0xb7, 0x12, 0x00, 0x00, 0x23, 0x2c, 0x55, 0x00, 0x23, 0x28, 0x55, 0x00, 0xb7, 0x12, 0x00, 0x00,
    0x93, 0x82, 0x02, 0x20, 0x23, 0x2a, 0x55, 0x00, 0xb7, 0x12, 0x00, 0x00, 0x93, 0x82, 0x02, 0x28, 0x23, 0x26, 0x55, 0x00,
    0xb7, 0x15, 0x09, 0x60, 0x93, 0x02, 0x90, 0x00, 0x23, 0xa4, 0x55, 0x56, 0x93, 0x02, 0x40, 0x08, 0x23, 0xac, 0x55, 0x16,
    0x93, 0x02, 0x80, 0x02, 0x23, 0xa2, 0x55, 0x02, 0x37, 0x66, 0x09, 0x60, 0xb7, 0x12, 0x70, 0x00, 0x23, 0x28, 0x56, 0x00,
    0x37, 0x16, 0x00, 0x60, 0xb7, 0x02, 0xa0, 0x00, 0x93, 0x82, 0xd2, 0x0a, 0x23, 0x2a, 0x56, 0x00, 0x93, 0x02, 0x10, 0x00,
    0x23, 0x2c, 0x56, 0x08, 0x93, 0x02, 0x10, 0x04, 0x23, 0x20, 0x56, 0x00, 0x93, 0x02, 0x40, 0x05, 0x23, 0x20, 0x56, 0x00,
    0x93, 0x02, 0xd0, 0x00, 0x23, 0x20, 0x56, 0x00, 0x03, 0x23, 0xc6, 0x01, 0x13, 0x73, 0xf3, 0x0f, 0x63, 0x06, 0x03, 0x00,
    0x83, 0x23, 0x06, 0x00, 0x23, 0x20, 0x76, 0x00, 0x03, 0xa3, 0xc5, 0x03, 0x13, 0x53, 0x23, 0x00, 0x13, 0x73, 0x13, 0x00,
    0x13, 0x13, 0x33, 0x00, 0x23, 0xa2, 0x65, 0x00, 0x6f, 0xf0, 0x9f, 0xfd,
];
const LINK_C6_ENTRY: u32 = 0x4081_0000;

/// Where `LINK` is wired on a chip: UART1's RX pin, the ring indicator it reads, the LED it drives.
struct Link { rx: u8, ri: u8, led: u8 }
const LINK_S3_PINS: Link = Link { rx: 18, ri: 4, led: 38 };
const LINK_C6_PINS: Link = Link { rx: 4, ri: 2, led: 3 };

/// The peer for `LINK`: the AT modem answers on the chip's RX pin, watches the LED, and rings:
/// RI high at 2 ms, low at 3 ms, high at 4 ms, released at 6 ms (the guest's pull-down takes it low).
fn link_script(l: &Link) -> Script {
    let pins = vec![(2 * MS, l.ri, Some(true)), (3 * MS, l.ri, Some(false)), (4 * MS, l.ri, Some(true)), (6 * MS, l.ri, None)];
    Script { rx_pin: l.rx, gpio: vec![l.led], pins, ..Script::default() }
}

/// The board a chip's CLI path makes: `SocketBoard::connect` with the chip's name and clock.
fn connect_for<S: Soc>(_: &esp_soc::Machine<S>, endpoint: &Endpoint) -> SocketBoard { SocketBoard::connect(endpoint, S::NAME, S::CPU_HZ).unwrap() }
fn hz_of<S: Soc>(_: &esp_soc::Machine<S>) -> u64 { S::CPU_HZ }

/// 8 ms of `LINK` on a fresh machine, a chip reset, the end of the run: the peer's view, the
/// board's report and the levels it says the peer drives after the reset.
macro_rules! link_session {
    ($machine:expr, $code:expr, $base:expr, $entry:expr, $pins:expr) => {{
        let (endpoint, handle) = peer(link_script(&$pins));
        let mut m = $machine;
        m.bus.board = Box::new(connect_for(&m, &endpoint));
        m.bus.attach_board_devices();
        esp_soc::SocBus::load_bytes(&mut m.bus, $base, &$code).unwrap();
        emu_core::Core::set_pc(&mut m.cores[0], $entry);
        m.max_cycles = hz_of(&m) * 8 / 1000;
        assert!(matches!(m.run(u64::MAX), Stop::Halted));
        esp_soc::SocBus::request_reset(&mut m.bus, 12);   // RTC_SW_CPU_RESET, what esp_restart gives
        m.reboot();
        let driven = m.bus.board.input_levels();
        let report = m.bus.board.report();
        drop(m);
        (handle.join().unwrap(), report, driven)
    }};
}

fn s3_link() -> (Transcript, String, Vec<(u8, bool)>) { link_session!(esp32s3::machine([0x44, 0x1b, 0xf6, 0, 0xdc, 0xe0]), LINK_S3, LINK_S3_BASE, LINK_S3_ENTRY, LINK_S3_PINS) }
fn c6_link() -> (Transcript, String, Vec<(u8, bool)>) { link_session!(esp32c6::machine([0xdc, 0x1e, 0xd5, 0, 0x8c, 0xdc], 4 << 20), LINK_C6, LINK_C6_ENTRY, LINK_C6_ENTRY, LINK_C6_PINS) }

/// What the peer saw of `LINK` on a chip, checked as for `MODEM` and `POWER` on the classic ESP32:
/// the `hello` names the chip; UART1 sends `AT\r` and echoes the answer, each byte one character
/// after the one before it on the line; the LED follows the peer's drives on the ring indicator
/// and goes low with the release (the pull-down); the reset releases the LED before `reset`.
fn check_link(chip: &str, tx: u8, l: &Link, (tr, report, driven): (Transcript, String, Vec<(u8, bool)>), again: Transcript) {
    if std::env::var("SOCKET_TEST_DUMP").is_ok() { for line in &tr.lines { eprintln!("{line:.200}"); } eprintln!("{report}"); }
    assert_eq!(tr.lines, again.lines, "{chip}: the same peer must see the same session twice");
    assert_eq!(tr.lines[0], format!("{{\"type\":\"hello\",\"version\":1,\"chip\":\"{chip}\"}}"));
    assert!(tr.unknown.is_empty(), "{chip}: {:?}", tr.unknown);
    let route = format!("\"port\":1,\"tx\":[{tx}],\"rx\":{},\"baud\":115190,", l.rx);
    assert!(tr.lines.iter().filter(|line| line.starts_with("{\"type\":\"uart_tx\"")).all(|line| line.contains(&route)), "{chip}: every byte on {route}");

    // UART1: the command at once, then the answer, which starts one latency after the command's \r,
    // echoed a byte at a time as each one completes on the line.
    let sent: Vec<u8> = tr.tx.iter().flat_map(|(_, _, port, d)| { assert_eq!(*port, 1); d.clone() }).collect();
    assert_eq!(String::from_utf8_lossy(&sent), "AT\r\r\nOK\r\n", "{chip}");
    assert_eq!(tr.commands, ["AT"], "{chip}");
    assert_eq!(tr.tx[0].3, b"AT\r", "{chip}: one FIFO fill");
    let answer = tr.tx[0].1 + MS;
    for (k, (t, _, _, d)) in tr.tx[1..].iter().enumerate() {
        let due = answer + (k as u64 + 1) * CHAR_NS;
        assert!(d.len() == 1 && (due..due + SLACK).contains(t), "{chip}: echo of answer byte {k} at {t} ns, due {due}");
    }

    // GPIO: the LED enabled (low), then following RI; the release takes RI to its pull-down; the
    // reset at the end of the run releases the LED, then the peer hears of the reset.
    let led = 1u64 << l.led;
    let changes: Vec<&[(u8, bool)]> = tr.gpio.iter().map(|g| g.1.as_slice()).collect();
    assert_eq!(changes, [&[][..], &[(l.led, true)], &[(l.led, false)], &[(l.led, true)], &[(l.led, false)], &[]], "{chip}");
    let masks: Vec<(u64, u64)> = tr.gpio.iter().map(|g| (g.2, g.3)).collect();
    assert_eq!(masks, [(led, 0), (led, led), (led, 0), (led, led), (led, 0), (0, 0)], "{chip}: enable, out");
    assert!(tr.gpio[0].0 < 10_000, "{chip}: the LED is enabled at once: {:?}", tr.gpio[0]);
    for (i, due) in [(1, 2), (2, 3), (3, 4), (4, 6)] {
        let (at, due) = (tr.gpio[i].0, due * MS);
        assert!((due..due + SLACK).contains(&at), "{chip}: gpio_out {i} at {at} ns, due {due}");
    }
    let end = 8 * MS;
    assert_eq!(tr.resets.len(), 1, "{chip}");
    assert_eq!(tr.resets[0].1, 12, "{chip}: the reset cause, as the ROM reports it");
    assert!((end..end + 10_000).contains(&tr.resets[0].0) && tr.gpio[5].0 == tr.resets[0].0, "{chip}: {:?} {:?}", tr.resets, tr.gpio[5]);
    let reset_line = tr.lines.iter().position(|line| line.starts_with("{\"type\":\"reset\"")).unwrap();
    assert!(tr.lines[reset_line - 1].starts_with("{\"type\":\"gpio_out\""), "{chip}: {:?}", tr.lines[reset_line - 1]);
    assert!(driven.is_empty(), "{chip}: the peer released RI: {driven:?}");
    assert!(report.contains(&format!("{} syncs, 9 bytes to it, 6 from it, 1 guest reset, 6 gpio_out to it, 4 gpio_in/release from it", tr.syncs)) && !report.contains('\n'), "{chip}: {report}");
    assert!(tr.syncs < 10, "{chip}: one sync per event to answer and per time of its own: {}", tr.syncs);
}

#[test]
fn the_s3_and_c6_link_the_same_way() {
    check_link("esp32s3", 17, &LINK_S3_PINS, s3_link(), s3_link().0);
    check_link("esp32c6", 5, &LINK_C6_PINS, c6_link(), c6_link().0);
}

/// On the S3 and C6, too, a release takes the pad straight to its pull: `LINK` pulls RI down, the
/// peer drives it low at 1 ms and releases it at 2 ms, and a rising-edge interrupt set on it does
/// not latch. IDF v5.5.5 components/soc/esp32{s3,c6}/register/soc/gpio_reg.h: GPIO_PIN0_REG 0x74
/// (INT_TYPE bits 7..9), GPIO_STATUS_REG 0x44, GPIO_IN_REG 0x3c; the S3's as in v4.4.
#[cfg(unix)]
#[test]
fn a_release_to_a_pull_down_raises_no_edge_on_the_s3_and_c6() {
    use emu_core::Bus;
    fn said(ri: u8) -> String {
        format!("{HELLO_NOW}{{\"type\":\"gpio_in\",\"t\":1000000,\"pin\":{ri},\"level\":0}}\n\
            {{\"type\":\"release\",\"t\":2000000,\"pin\":{ri}}}\n{{\"type\":\"done\",\"quiet_until\":null}}\n")
    }
    fn over<S: Soc>(_: &esp_soc::Machine<S>, conn: std::os::unix::net::UnixStream) -> SocketBoard {
        SocketBoard::over("test".into(), Box::new(conn), S::NAME, S::CPU_HZ, TIMEOUT).unwrap()
    }
    macro_rules! check {
        ($machine:expr, $code:expr, $base:expr, $entry:expr, $pins:expr, $gpio:expr) => {{
            let (ri, gpio) = ($pins.ri, $gpio);
            let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
            std::io::Write::write_all(&mut &b, said(ri).as_bytes()).unwrap();
            let mut m = $machine;
            m.bus.board = Box::new(over(&m, a));
            m.bus.attach_board_devices();
            esp_soc::SocBus::load_bytes(&mut m.bus, $base, &$code).unwrap();
            emu_core::Core::set_pc(&mut m.cores[0], $entry);
            m.bus.write32(gpio + 0x74 + 4 * u32::from(ri), 1 << 7).unwrap();
            for (ms, released) in [(1, false), (3, true)] {
                m.max_cycles = hz_of(&m) * ms / 1000;
                assert!(matches!(m.run(u64::MAX), Stop::Halted));
                let name = m.bus.board.report();
                assert_eq!(m.bus.read32(gpio + 0x3c).unwrap() & 1 << ri, 0, "GPIO{ri} low at {ms} ms: {name}");
                assert_eq!(m.bus.read32(gpio + 0x44).unwrap() & 1 << ri, 0, "a rising edge latched on GPIO{ri} (released: {released}): {name}");
            }
            assert!(m.bus.board.report().contains(", 2 gpio_in/release from it"), "{}", m.bus.board.report());
            drop(b);
        }};
    }
    check!(esp32s3::machine([0x44, 0x1b, 0xf6, 0, 0xdc, 0xe0]), LINK_S3, LINK_S3_BASE, LINK_S3_ENTRY, LINK_S3_PINS, 0x6000_4000u32);
    check!(esp32c6::machine([0xdc, 0x1e, 0xd5, 0, 0x8c, 0xdc], 4 << 20), LINK_C6, LINK_C6_ENTRY, LINK_C6_ENTRY, LINK_C6_PINS, 0x6009_1000u32);
}

/// Each chip refuses the GPIOs it does not have: 40 and up on the classic ESP32, 49 on the S3, 31
/// on the C6 (`gpio_count`), in `hello`'s `gpio` and in a `gpio_in`.
#[cfg(unix)]
#[test]
fn each_chip_knows_its_gpio_count() {
    use esp_soc::BoardModel;
    for (chip, count) in [("esp32", 40u8), ("esp32s3", 49), ("esp32c6", 31)] {
        let hello = |pin: u8| format!("{{\"type\":\"hello\",\"version\":1,\"quiet_until\":0,\"latency\":null,\"gpio\":[{pin}]}}\n");
        let board = |said: String| {
            let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
            std::io::Write::write_all(&mut &b, said.as_bytes()).unwrap();
            (SocketBoard::over("test".into(), Box::new(a), chip, HZ, TIMEOUT), b)
        };
        let e = board(hello(count)).0.err().expect(chip);
        assert!(e.contains(&format!("(this chip has {count})")), "{chip}: {e}");
        let gpio_in = |pin: u8| format!("{}{{\"type\":\"gpio_in\",\"t\":0,\"pin\":{pin},\"level\":1}}\n{{\"type\":\"done\",\"quiet_until\":null}}\n", hello(count - 1));
        let (b, _peer) = board(gpio_in(count - 1));
        let mut b = b.unwrap();
        b.advance_to(0);
        assert_eq!((b.take_edges(), b.error()), (vec![edge(0, count - 1, true)], None), "{chip}");
        let (b, _peer) = board(gpio_in(count));
        let mut b = b.unwrap();
        b.advance_to(0);
        assert!(b.error().is_some_and(|e| e.contains(&format!("pin: expected an integer in 0..={}", count - 1))), "{chip}: {:?}", b.error());
    }
}

/// `esp32sim` itself, as a test runs it: (exit status, stderr).
fn esp32sim(args: &[&str]) -> (Option<i32>, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_esp32sim")).args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The CLI connects `--board tcp:` on each chip it takes it for, with the chip's name in `hello`,
/// prints the board's report and ends cleanly, and ends the run with status 1 when the peer hangs
/// up. The guest is the chip's mask ROM on blank flash (it reports an invalid header and waits).
#[test]
#[ignore = "needs the ESP32, ESP32-S3 and ESP32-C6 mask ROM ELFs (ESP32SIM_ROM_DIR, or ESP-IDF's esp-rom-elfs)"]
fn the_cli_takes_a_socket_board_on_the_classic_esp32_s3_and_c6() {
    let dir = std::env::temp_dir().join(format!("esp32sim-socket-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let blank = dir.join("blank.bin");
    std::fs::write(&blank, vec![0xff; 64 << 10]).unwrap();
    let hz = [<esp32::Esp32 as Soc>::CPU_HZ, <esp32s3::S3 as Soc>::CPU_HZ, <esp32c6::C6 as Soc>::CPU_HZ];
    for ((chip, name), hz) in [("esp32", "esp32"), ("s3", "esp32s3"), ("c6", "esp32c6")].into_iter().zip(hz) {
        let (endpoint, handle) = peer(Script::default());
        let board = format!("{endpoint}");
        let (code, stderr) = esp32sim(&["--chip", chip, "--board", &board, "--boot", "rom", "--flash-image", blank.to_str().unwrap(), "--max-insns", "100000", "--no-dump"]);
        // before the join: a CLI that exits without connecting leaves the peer waiting to accept
        assert_eq!(code, Some(0), "{chip}: {stderr}");
        let tr = handle.join().unwrap();
        assert_eq!(tr.lines[0], format!("{{\"type\":\"hello\",\"version\":1,\"chip\":\"{name}\"}}"), "{chip}");
        // The board's clock is the chip's: the peer's `stop` is the run's last cycle in the report, or
        // a few device ticks before it (the S3 defers its ticks, and the board sees the last flush).
        let cycles: u64 = stderr.split(" cycles)").next().and_then(|s| s.rsplit('(').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{chip}: {stderr}"));
        let end = (cycles as u128 * 1_000_000_000 / hz as u128) as u64;
        assert!(cycles > 100_000 && tr.stop.is_some_and(|t| (end - 5_000..=end).contains(&t)), "{chip}: stop {:?}, {cycles} cycles at {hz} Hz", tr.stop);
        assert!(stderr.contains(&format!("[socket] peer {board} (at-peer): ")), "{chip}: {stderr}");
        // A peer gone at its first sync (10 µs) ends the run with status 1 and an error naming it.
        let (endpoint, handle) = peer(Script { hang_up: true, unprompted: vec![(10_000, b"$".to_vec())], ..Script::default() });
        let board = format!("{endpoint}");
        let (code, stderr) = esp32sim(&["--chip", chip, "--board", &board, "--boot", "rom", "--flash-image", blank.to_str().unwrap(), "--max-insns", "100000", "--no-dump"]);
        assert_eq!(code, Some(1), "{chip}: {stderr}");
        handle.join().unwrap();
        assert!(stderr.contains(&format!("[socket] peer {board}: closed the connection")), "{chip}: {stderr}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The CLI refuses a socket board on the other chips, with `--cooja` and with the flags that need a
/// board model in the emulator (`--cam-image`, `--imu-motion`, `--measured-te`), and refuses a flag
/// the chip does not take before it connects, so such a run never sends the peer a `hello`: with no
/// peer listening, a connection first would fail at once (status 1, "cannot connect"). No ROM: all
/// of this is decided before one is loaded.
#[test]
fn the_cli_refuses_a_socket_board_where_it_does_not_work() {
    for (args, why) in [
        (&["--chip", "c3", "--board", "socket:/nonexistent.sock"][..], "the classic ESP32, the S3 and the C6 so far"),
        (&["--chip", "p4", "--board", "tcp:127.0.0.1:1"][..], "the classic ESP32, the S3 and the C6 so far"),
        (&["--chip", "c6", "--cooja", "--board", "socket:/nonexistent.sock"][..], "not with --cooja"),
        // flags for a board model in the emulator, refused before connecting (no "cannot connect")
        (&["--chip", "s3", "--board", "socket:/nonexistent.sock", "--imu-motion", "1"][..], "--imu-motion: needs a board model in the emulator"),
        (&["--chip", "s3", "--board", "socket:/nonexistent.sock", "--measured-te"][..], "--measured-te: needs a board model in the emulator"),
        (&["--chip", "esp32", "--board", "socket:/nonexistent.sock", "--cam-image", "/nonexistent.jpg"][..], "--cam-image: needs a board model in the emulator"),
    ] {
        let (code, stderr) = esp32sim(args);
        assert_eq!(code, Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(why), "{args:?}: {stderr}");
    }
    for (args, why) in [
        (&["--chip", "c6", "--board", "socket:/nonexistent.sock", "--psram-mb", "4"][..], "--psram-mb is not available on the C6"),
        (&["--chip", "esp32", "--board", "socket:/nonexistent.sock", "--flash-octal"][..], "--flash-octal is not available on the classic ESP32"),
    ] {
        let (code, stderr) = esp32sim(args);
        assert!(code == Some(2) && stderr.contains(why) && !stderr.contains("cannot connect"), "{args:?}: the flag is refused before connecting: {stderr}");
    }
}
