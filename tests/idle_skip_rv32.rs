// EX283, for a RISC-V chip that skips idle time (`SocBus::idle_skip_limit`): every scenario runs
// twice, once as an idle machine runs and once held to `IDLE_CHUNK` steps, and the guest must see
// the same. The including test names the chip's registers in `chip` and its interrupt routing in
// `route`. Offsets shared by the C3 and C6 are here: IDF v5.5.5
// components/soc/esp32{c3,c6}/register/soc/{systimer,uart,gpio,usb_serial_jtag,ledc}_reg.h.
use emu_core::Bus as _;
use esp_soc::{Soc, SocBus as _};

const CHUNK: u64 = <chip::Chip as Soc>::IDLE_CHUNK;
/// The sleeping core's interrupt line, level-triggered: each handler clears its source.
const LINE: u32 = 3;
/// Where the trap handler stores the cycle of each interrupt.
const LOG: u32 = chip::DATA + 0x1000;
const SCRATCH: u32 = chip::DATA;

/// Counts nothing: an observer of rounds alone keeps the machine at the chunk.
struct Watch;
impl esp_soc::Observer<chip::Chip> for Watch {
    fn name(&self) -> &'static str { "watch" }
    fn wants(&self) -> esp_soc::Wants { esp_soc::Wants::ROUND }
}

/// What the guest saw: the cycle of every interrupt, and what it had retired by the end.
#[derive(Debug, PartialEq)]
struct Seen { woke: Vec<u32>, retired: u64, cycles: u64 }

/// A core in `wfi` for `cycles`. Each interrupt stores the cycle counter at `LOG`, does the two
/// stores of `acks` (address, value) and returns to `wfi`.
fn sleep(setup: &dyn Fn(&mut chip::Machine), acks: [(u32, u32); 2], cycles: u64, watched: bool) -> Seen {
    let mut m = chip::machine([2, 0, 0, 0, 0, 3], 4 << 20);
    let load = |m: &mut chip::Machine, at: u32, words: &[u32]| m.bus.load_bytes(at, &words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    load(&mut m, chip::RAM, &[0x1050_0073, 0xffdf_f06f]); // wfi; j .-4
    // csrr t0, mpccr; sw t0, 0(a3); addi a3, a3, 4; sw a2, 0(a1); sw a4, 0(a5); mret
    load(&mut m, chip::RAM + 0x100, &[0x7e20_22f3, 0x0056_a023, 0x0046_8693, 0x00c5_a023, 0x00e7_a023, 0x3020_0073]);
    let c = &mut m.cores[0];
    (c.pc, c.mtvec, c.mstatus) = (chip::RAM, chip::RAM + 0x100, c.mstatus | 8);
    (c.x[11], c.x[12], c.x[13], c.x[14], c.x[15]) = (acks[0].0, acks[0].1, LOG, acks[1].1, acks[1].0);
    let lines = &mut m.bus.periph.intc.lines;
    (lines.enable, lines.pri[LINE as usize]) = (1 << LINE, 1);
    setup(&mut m);
    if watched { m.add_observer(Box::new(Watch)); }
    m.run(cycles);
    let n = (m.cores[0].x[13] - LOG) / 4;
    Seen { woke: (0..n).map(|i| m.bus.read32(LOG + 4 * i).unwrap()).collect(), retired: m.cores[0].retired_count, cycles: m.bus.cycles() }
}

/// Runs a scenario both ways: the guest sees the same, `times` interrupts or more.
fn same(setup: &dyn Fn(&mut chip::Machine), acks: [(u32, u32); 2], cycles: u64, times: usize) -> Seen {
    let (skipped, stepped) = (sleep(setup, acks, cycles, false), sleep(setup, acks, cycles, true));
    assert_eq!(skipped, stepped, "the idle skip moved something the guest sees");
    assert!(skipped.woke.len() >= times, "{} interrupts, {times} expected", skipped.woke.len());
    skipped
}
const NO_ACK: (u32, u32) = (SCRATCH, 0);

#[test]
fn a_quiet_bus_lets_an_idle_machine_skip_past_the_chunk() {
    let mut m = chip::machine([0; 6], 4 << 20);
    assert!(m.bus.idle_skip_limit() > 1 << 30);
    assert!(m.idle_chunk() > CHUNK);
    m.rt.enabled = true;
    assert_eq!(m.idle_chunk(), CHUNK, "real-time pacing");
    m.rt.enabled = false;
    m.add_observer(Box::new(Watch));
    assert_eq!(m.idle_chunk(), CHUNK, "observer");
}

/// SYSTIMER comparator 0 in period mode, 52,429 ticks of 16 MHz, no multiple of the chunk.
fn systimer(m: &mut chip::Machine, period: u32) {
    chip::route(&mut m.bus, chip::SYSTIMER_T0, LINE);
    for (off, v) in [(0x34, 1 << 30 | period), (0x50, 1), (0x64, 1), (0x00, 1 << 30 | 1 << 24)] { m.bus.write32(chip::SYSTIMER + off, v).unwrap(); }
}

#[test]
fn a_timer_alarm_in_a_long_skip_wakes_the_core_at_its_cycle() {
    let seen = same(&|m| { systimer(m, 52_429); assert!(m.idle_chunk() > CHUNK); }, [(chip::SYSTIMER + 0x6c, 1), NO_ACK], 16_000_000, 30);
    for (i, &at) in seen.woke.iter().enumerate() {
        let due = 524_290 * (i as u32 + 1);
        assert!((due..due + 64).contains(&at), "interrupt {i} at {at}, alarm at {due}");
    }
}

/// A byte arrives 5 ms into the sleep, from a script: RXFIFO_TOUT (INT_ENA bit 8) follows it at its
/// threshold.
#[test]
fn a_uart_receive_timeout_in_a_long_skip_comes_at_its_cycle() {
    let seen = same(&|m| {
        chip::route(&mut m.bus, chip::UART0, LINE);
        for &(off, v) in chip::UART_TOUT { m.bus.write32(chip::UART + off, v).unwrap(); }
        m.bus.write32(chip::UART + 0x0c, 1 << 8).unwrap();
        for ms in [5, 25] { m.script.events.push((ms * 160_000 + 17, esp_soc::ScriptAction::Uart(0, "x".into()))); }
        assert!(m.idle_chunk() > CHUNK);
    }, [(chip::UART + 0x10, 1 << 8), NO_ACK], 8_000_000, 1);
    assert!(seen.woke[0] > 5 * 160_000 + 1000, "after the byte's own time and an idle line: {}", seen.woke[0]);
}

/// Drives GPIO 5 at the cycles it holds.
struct Edges(Vec<esp_soc::board::BoardEdge>, u64);
impl esp_soc::BoardModel for Edges {
    fn name(&self) -> &'static str { "edges" }
    fn advance_to(&mut self, cycle: u64) { self.1 = cycle; }
    fn next_deadline(&self) -> Option<u64> { self.0.first().map(|e| e.cycle) }
    fn take_edges(&mut self) -> Vec<esp_soc::board::BoardEdge> { let n = self.0.partition_point(|e| e.cycle <= self.1); self.0.drain(..n).collect() }
}

#[test]
fn a_board_edge_in_a_long_skip_wakes_the_core_at_its_cycle() {
    let at: Vec<u64> = (1..8).map(|i| i * 1_234_567).collect();
    let seen = same(&|m| {
        chip::route(&mut m.bus, chip::GPIO_SRC, LINE);
        let edges = at.iter().enumerate().map(|(i, &cycle)| esp_soc::board::BoardEdge { cycle, pin: 5, level: i % 2 != 0 }).collect();
        m.bus.board = Box::new(Edges(edges, 0));
        m.bus.attach_board_devices();
        m.bus.write32(chip::GPIO + 0x74 + 4 * 5, 3 << 7 | 1 << 13).unwrap(); // GPIO_PIN5: any edge, interrupt on
        assert!(m.idle_chunk() > CHUNK);
    }, [(chip::GPIO + 0x4c, 1 << 5), NO_ACK], 10_000_000, at.len());
    for (&woke, &due) in seen.woke.iter().zip(&at) { assert!((due..due + 64).contains(&u64::from(woke)), "edge at {due}, interrupt at {woke}"); }
}

/// The start of frame is raised by the round it falls in, not at its own cycle: the skip ends on the
/// same rounds. Beside it an alarm, which shifts the rounds.
#[test]
fn an_enabled_usb_start_of_frame_comes_in_the_same_round() {
    let usb = |m: &mut chip::Machine| {
        chip::route(&mut m.bus, chip::USB_SRC, LINE);
        m.bus.write32(chip::USB + 0x10, 1 << 1).unwrap();
        assert!(m.idle_chunk() > CHUNK);
    };
    same(&usb, [(chip::USB + 0x14, 1 << 1), NO_ACK], 4_000_000, 90);
    same(&|m| { usb(m); systimer(m, 1_357); }, [(chip::USB + 0x14, 1 << 1), (chip::SYSTIMER + 0x6c, 1)], 4_000_000, 90);
}

/// One receive descriptor that the interrupt hands back: each beacon of the access point (every
/// 102.4 ms from 100 ms) wakes the core. Its frames are in SRAM with their own timestamp, so the
/// round that delivers one shows in it too.
#[test]
fn a_beacon_in_a_long_skip_comes_in_the_same_round() {
    let wifi = |m: &mut chip::Machine| {
        chip::route(&mut m.bus, chip::WIFI_SRC, LINE);
        m.bus.attach_wifi(esp_soc::wifi::ApConfig::parse("").unwrap(), None).unwrap();
        for (i, v) in [chip::RX_ARMED, LOG + 0x4000, SCRATCH].into_iter().enumerate() { m.bus.write32(SCRATCH + 4 * i as u32, v).unwrap(); }
        m.bus.write32(chip::RX_BASE, SCRATCH).unwrap();
        assert!(m.idle_chunk() > CHUNK);
    };
    let acks = [(chip::MAC_INT_CLR, u32::MAX), (SCRATCH, chip::RX_ARMED)];
    let seen = same(&wifi, acks, 40_000_000, 2);
    assert!((16_000_000..16_000_200).contains(&seen.woke[0]), "the first beacon at 100 ms: {}", seen.woke[0]);
    same(&|m| { wifi(m); systimer(m, 52_429); m.bus.write32(chip::SYSTIMER + 0x64, 0).unwrap(); }, acks, 40_000_000, 2);
}

/// The LEDC overflow interrupt has no deadline: the chunk stays, and with it the interrupt's cycle.
#[test]
fn a_device_without_a_deadline_holds_the_skip_at_the_chunk() {
    let ledc = |m: &mut chip::Machine| {
        chip::ledc(&mut m.bus);
        assert!(m.idle_chunk() > CHUNK, "a running timer nobody waits for is caught up in one step");
        chip::route(&mut m.bus, chip::LEDC_SRC, LINE);
        m.bus.write32(chip::LEDC + 0xc8, 1).unwrap();
        assert_eq!(m.idle_chunk(), CHUNK);
    };
    same(&ledc, [(chip::LEDC + 0xcc, 1), NO_ACK], 4_000_000, 90);
}

/// A board on UART pins with one reply due at `at`, which it reports as its `next_deadline` or not.
struct Replies { at: u64, reports: bool, served: std::rc::Rc<std::cell::Cell<u64>> }
impl esp_soc::BoardModel for Replies {
    fn name(&self) -> &'static str { "replies" }
    fn uses_uart_pins(&self) -> bool { true }
    fn next_deadline(&self) -> Option<u64> { (self.reports && self.served.get() == 0).then_some(self.at) }
    fn uart_rx(&mut self, cycle: u64) -> Vec<esp_soc::uart::UartInput> {
        if cycle < self.at || self.served.get() != 0 { return Vec::new(); }
        self.served.set(cycle);
        vec![esp_soc::uart::UartInput::new(5, 115_200, vec![42])]
    }
}

/// A board that paces its UART replies is asked for them when they are due, whether it reports a
/// deadline (then the machine skips to it) or leaves it out (then the chunk stays).
#[test]
fn a_board_that_paces_its_uart_replies_is_asked_on_time() {
    for reports in [true, false] {
        let served = std::rc::Rc::new(std::cell::Cell::new(0));
        let board = Replies { at: 160_000, reports, served: served.clone() };
        sleep(&|m| {
            m.bus.board = Box::new(Replies { served: board.served.clone(), ..board });
            m.bus.attach_board_devices();
            assert_eq!(m.idle_chunk() > CHUNK, reports);
        }, [NO_ACK; 2], 16_000_000, false);
        assert!((160_000..160_000 + CHUNK).contains(&served.get()), "asked at {}, reports: {reports}", served.get());
    }
}

/// `--exit-on` ends the run before the core sleeps through a long skip, not after it.
#[test]
fn exit_on_ends_the_run_before_a_long_skip() {
    let mut m = chip::machine([0; 6], 4 << 20);
    m.bus.load_bytes(chip::RAM, &[0x73, 0x00, 0x50, 0x10, 0x6f, 0xf0, 0xdf, 0xff]).unwrap(); // wfi; j .-4
    m.cores[0].pc = chip::RAM;
    m.console.capture = true;
    m.host.exit_on = Some(b"done".to_vec());
    for b in b"done" { m.bus.write32(chip::UART, u32::from(*b)).unwrap(); }
    assert!(m.idle_chunk() > CHUNK);
    assert!(matches!(m.run(16_000_000), esp_soc::Stop::Halted));
    assert!(m.host.ended.is_some() && m.bus.cycles() <= CHUNK, "ended at {}", m.bus.cycles());
}

#[test]
fn devices_without_a_deadline_keep_the_chunk() {
    for &(name, start) in chip::UNTIMED {
        let mut m = chip::machine([0; 6], 4 << 20);
        start(&mut m.bus);
        assert_eq!(m.bus.idle_skip_limit(), 0, "{name}");
        assert_eq!(m.idle_chunk(), CHUNK, "{name}");
    }
    // A NAT skips to its next look at the host until the host may answer: here, a listener.
    for listeners in [0, 1] {
        let mut m = chip::machine([0; 6], 4 << 20);
        let mut nat = esp_soc::nat::Nat::with_transport(false, Box::new(esp_soc::nat::QueueTransport::new().0));
        nat.hostfwd = listeners;
        m.bus.attach_wifi(esp_soc::wifi::ApConfig::parse("").unwrap(), Some(nat)).unwrap();
        assert_eq!(m.idle_chunk() == CHUNK, listeners != 0, "{listeners} NAT listeners");
    }
}
