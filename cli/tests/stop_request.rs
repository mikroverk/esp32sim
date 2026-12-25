//! `Machine::stop_request`: a board callback that records an event ends `run` at the end of the
//! scheduling round in which the guest caused it, on the classic ESP32 and the S3 with both cores
//! busy, and on the C3 and C6; the event keeps its cycle, and a run stopped at every event is the
//! same run, instruction for instruction, as one that is never stopped.
//!
//! The guests are checked in. Each core runs the same loop (`xt.S` / `rv.S` below) with its own
//! GPIO bit and delay: wait, set its bit in GPIO_ENABLE (a `gpio_output_at`), wait, clear it
//! (another), wait, write a byte to UART0's TX FIFO (a `uart_tx`), again. On the classic ESP32 and
//! the S3 core 1 starts at the reset vector, where a jump takes it to its own copy of the loop.
//! ```text
//! _start: l32r a2, W1TS; l32r a3, W1TC; l32r a4, FIFO; l32r a5, BIT; l32r a7, DELAY
//! loop:   mov a6, a7; d1: addi a6, a6, -1; bnez a6, d1; s32i a5, a2, 0
//!         mov a6, a7; d2: addi a6, a6, -1; bnez a6, d2; s32i a5, a3, 0
//!         mov a6, a7; d3: addi a6, a6, -1; bnez a6, d3; movi a8, 0x55; s32i a8, a4, 0; j loop
//! vector: l32r a2, <core 1's _start>; jx a2           # at 0x40000400, literal at 0x400003fc
//! ```
//! The RISC-V loop is the same with `li`, `sw` and `j`. Five literals (W1TS, W1TC, FIFO, BIT,
//! DELAY), then `_start` at +0x14 on Xtensa; `li` immediates on RISC-V. Assembled with
//! `xtensa-esp32-elf-as` / `xtensa-esp32s3-elf-as` / `riscv32-esp-elf-as -march=rv32imc` (binutils
//! of esp-14.2.0_20260121) and linked with `-Ttext` at the bases below.
//!
//! Registers, IDF v5.5.4 (the classic ESP32's and the S3's the same in v4.4):
//! `components/soc/<chip>/register/soc/gpio_reg.h` GPIO_ENABLE_W1TS_REG +0x24, GPIO_ENABLE_W1TC_REG
//! +0x28; `reg_base.h` DR_REG_GPIO_BASE 0x3ff44000 (esp32), 0x60004000 (S3, C3), 0x60091000 (C6),
//! DR_REG_UART_BASE 0x3ff40000 (esp32), 0x60000000 (S3, C3, C6); `uart_reg.h` UART_FIFO_REG +0.
//! Core 1: esp32 `dport_reg.h` DPORT_APPCPU_CTRL_B_REG 0x3ff00030 bit 0 CLKGATE_EN,
//! DPORT_APPCPU_CTRL_A_REG 0x3ff0002c bit 0 RESETTING clear; S3
//! `system_reg.h` SYSTEM_CORE_1_CONTROL_0_REG 0x600c0000 bit 1 CLKGATE_EN (bit 0 RUNSTALL, bit 2
//! RESETING clear).
use emu_core::{Bus as _, Core as _};
use esp_soc::board::VirtualCycle;
use esp_soc::{BoardModel, Machine, Soc, SocBus, Stop, StopRequest};
use std::cell::RefCell;
use std::rc::Rc;

const XT_ESP32_C0: &str = "2440f43f2840f43f0000f43f200000002500000021fbff31fbff41fbff51fbff71fcff6d070b6656a6ff59026d070b6656a6ff59037067200b6656a6ff5c58890486f7ff";
const XT_ESP32_C1: &str = "2440f43f2840f43f0000f43f000004003500000021fbff31fbff41fbff51fbff71fcff6d070b6656a6ff59026d070b6656a6ff59037067200b6656a6ff5c58890486f7ff";
const XT_S3_C0: &str = "244000602840006000000060200000002500000021fbff31fbff41fbff51fbff71fcff6d070b6656a6ff59026d070b6656a6ff59037067200b6656a6ff5c58890486f7ff";
const XT_S3_C1: &str = "244000602840006000000060000004003500000021fbff31fbff41fbff51fbff71fcff6d070b6656a6ff59026d070b6656a6ff59037067200b6656a6ff5c58890486f7ff";
/// Core 1's reset vector, linked at 0x400003fc: a literal, then `l32r a2; jx a2`.
const XT_ESP32_VEC: &str = "1401084021ffffa00200";
const XT_S3_VEC: &str = "1481374021ffffa00200";
const RV_C3: &str = "3746006013064602b74600609386860237070060930700029308500246887d18e31f08fe1cc246887d18e31f08fe9cc246887d18e31f08fe9302500523205700f1bf";
const RV_C6: &str = "3716096013064602b71609609386860237070060930700029308500246887d18e31f08fe1cc246887d18e31f08fe9cc246887d18e31f08fe9302500523205700f1bf";

fn hex(s: &str) -> Vec<u8> { (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect() }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { Gpio, Uart }

/// Records each callback with its cycle and, for the kinds in `stop_on`, requests a stop.
struct Recorder { log: Rc<RefCell<Vec<(Kind, VirtualCycle)>>>, stop: StopRequest, stop_on: Vec<Kind> }
impl Recorder {
    fn note(&mut self, kind: Kind, cycle: VirtualCycle) {
        self.log.borrow_mut().push((kind, cycle));
        if self.stop_on.contains(&kind) { self.stop.request(); }
    }
}
impl BoardModel for Recorder {
    fn name(&self) -> &'static str { "recorder" }
    fn uses_uart_pins(&self) -> bool { true }
    fn gpio_output_at(&mut self, cycle: VirtualCycle, _changes: &[(u8, bool)], _enabled: u64, _output: u64) { self.note(Kind::Gpio, cycle); }
    fn uart_tx(&mut self, cycle: VirtualCycle, _route: esp_soc::uart::UartRoute, _byte: u8) { self.note(Kind::Uart, cycle); }
}

type Log = Rc<RefCell<Vec<(Kind, VirtualCycle)>>>;

/// A chip's machine with a board made from the machine's own stop handle, and the guest loaded.
trait Chip: Soc + Sized {
    fn build(board: impl FnOnce(StopRequest) -> Box<dyn BoardModel>) -> Machine<Self>;
    /// Core `i`'s own clock in CPU cycles (CCOUNT, `mcycle`): on the approximate and frontier
    /// paths a core runs ahead of device time by its batch.
    fn core_cycles(m: &Machine<Self>, i: usize) -> u64;
}
fn recorder<S: Chip>(stop_on: &[Kind]) -> (Machine<S>, Log) {
    let log = Log::default();
    let mut m = S::build(|stop| Box::new(Recorder { log: log.clone(), stop, stop_on: stop_on.to_vec() }));
    m.console.capture = true;
    (m, log)
}

impl Chip for esp32::Esp32 {
    fn core_cycles(m: &Machine<Self>, i: usize) -> u64 { u64::from(m.cores[i].ccount) }
    fn build(board: impl FnOnce(StopRequest) -> Box<dyn BoardModel>) -> Machine<Self> {
        let mut m = esp32::machine([0x24, 0x6f, 0x28, 0, 0, 1], 4 << 20);
        m.bus.board = board(m.stop_request());
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4008_0000, &hex(XT_ESP32_C0)).unwrap();
        m.bus.load_bytes(0x4008_0100, &hex(XT_ESP32_C1)).unwrap();
        m.bus.load_bytes(0x4000_03fc, &hex(XT_ESP32_VEC)).unwrap();
        m.cores[0].pc = 0x4008_0014;
        m.bus.write32(0x3ff0_0030, 1).unwrap(); // APPCPU clock on
        m.bus.write32(0x3ff0_002c, 0).unwrap(); // and out of reset
        m
    }
}
impl Chip for esp32s3::S3 {
    fn core_cycles(m: &Machine<Self>, i: usize) -> u64 { u64::from(m.cores[i].ccount) }
    fn build(board: impl FnOnce(StopRequest) -> Box<dyn BoardModel>) -> Machine<Self> {
        let mut m = esp32s3::machine([0x24, 0x6f, 0x28, 0, 0, 2]);
        m.bus.board = board(m.stop_request());
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4037_8000, &hex(XT_S3_C0)).unwrap();
        m.bus.load_bytes(0x4037_8100, &hex(XT_S3_C1)).unwrap();
        m.bus.load_bytes(0x4000_03fc, &hex(XT_S3_VEC)).unwrap();
        m.cores[0].pc = 0x4037_8014;
        m.bus.write32(0x600c_0000, 2).unwrap(); // core 1 clock on, out of reset, not stalled
        m
    }
}
impl Chip for esp32c3::C3 {
    fn core_cycles(m: &Machine<Self>, i: usize) -> u64 { m.cores[i].cycle_count }
    fn build(board: impl FnOnce(StopRequest) -> Box<dyn BoardModel>) -> Machine<Self> {
        let mut m = esp32c3::machine([0x24, 0x6f, 0x28, 0, 0, 3], 4 << 20);
        m.bus.board = board(m.stop_request());
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4038_0000, &hex(RV_C3)).unwrap();
        m.cores[0].pc = 0x4038_0000;
        m
    }
}
impl Chip for esp32c6::C6 {
    fn core_cycles(m: &Machine<Self>, i: usize) -> u64 { m.cores[i].cycle_count }
    fn build(board: impl FnOnce(StopRequest) -> Box<dyn BoardModel>) -> Machine<Self> {
        let mut m = esp32c6::machine([0x24, 0x6f, 0x28, 0, 0, 4], 4 << 20);
        m.bus.board = board(m.stop_request());
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4080_0000, &hex(RV_C6)).unwrap();
        m.cores[0].pc = 0x4080_0000;
        m
    }
}

/// How long each run goes: 200 µs of guest time, a few dozen events per core.
fn end<S: Soc>() -> u64 { S::CPU_HZ / 5000 }

/// Everything that makes two runs the same run: the cycle, each core's instructions and pc, the
/// events with their cycles.
type State = (u64, Vec<(u64, u32)>, Vec<(Kind, VirtualCycle)>);
fn state<S: Soc>(m: &Machine<S>, log: &Log) -> State {
    (m.bus.cycles(), m.cores.iter().map(|c| (c.insn_count(), c.pc())).collect(), log.borrow().clone())
}

/// How the machine schedules: each mode is one of `run`'s paths.
#[derive(Clone, Copy, Debug)]
enum Mode {
    /// rounds of one quantum per core (`run_unmodeled`)
    Rounds,
    /// EX177 round batches and EX133 virtual quanta, as on wasm32 (the S3's bus can defer natively
    /// with `ESP32SIM_VQ_NATIVE`, with the interpreter)
    Batched,
    /// a cost model prices one instruction at a time (`run_modeled`)
    CostModel,
    /// `--approximate-jit-timing` (`run_unmodeled::<true>`)
    Approximate,
    /// approximate timing with frontiers (`run_approximate_jit_frontiers`)
    Frontiers,
    /// frontiers with EX139's solo batches of up to 4096 instructions (`vq_max` above 1, a bus
    /// that can defer: the S3 with `ESP32SIM_VQ_NATIVE`)
    FrontiersBatched,
}

struct UnitCost;
impl emu_core::CostModel for UnitCost {
    fn lifecycle(&mut self, _: &emu_core::LifecycleFacts) -> Result<(), String> { Ok(()) }
    fn cycles(&mut self, _: &emu_core::ExecutionFacts<'_>) -> Result<u32, String> { Ok(1) }
}

fn machine<S: Chip>(stop_on: &[Kind], mode: Mode) -> (Machine<S>, Log) {
    let (mut m, log) = recorder::<S>(stop_on);
    match mode {
        Mode::Rounds => {}
        Mode::Batched => {
            std::env::set_var("ESP32SIM_VQ_NATIVE", "1");
            m.vq_max = 1024;
            m.bb_max = 128;
            for c in &mut m.cores { c.set_jit(false); }
        }
        Mode::CostModel => m.set_cost_model(Box::new(UnitCost)).unwrap(),
        Mode::Approximate => m.set_approximate_jit_timing(1, 64).unwrap(),
        Mode::Frontiers => { m.set_approximate_jit_timing(1, 64).unwrap(); m.set_approximate_jit_frontiers(true).unwrap(); }
        Mode::FrontiersBatched => {
            std::env::set_var("ESP32SIM_VQ_NATIVE", "1");
            m.vq_max = 1024;
            for c in &mut m.cores { c.set_jit(false); }
            m.set_approximate_jit_timing(1, 64).unwrap();
            m.set_approximate_jit_frontiers(true).unwrap();
            // core 1 run-stalled (SYSTEM_CORE_1_CONTROL_0, RUNSTALL and CLKGATE_EN): core 0 alone
            // is what lets a batch run past the 64-instruction quantum
            m.bus.write32(0x600c_0000, 3).unwrap();
        }
    }
    m.max_cycles = end::<S>();
    (m, log)
}

/// Requests on `kinds` end each run soon after the event that made them: returns the stops and
/// the most CPU cycles from an event to its stop, by device time or by the clock of any core,
/// whichever ran further. The event's own cycle is unchanged, and so is
/// the whole run: a run stopped at every request is the run that was never stopped.
fn stops_on<S: Chip>(kinds: &[Kind], mode: Mode) -> (usize, u64) {
    let (mut free, free_log) = machine::<S>(&[], mode);
    assert!(matches!(free.run(u64::MAX), Stop::Halted));
    let (mut m, log) = machine::<S>(kinds, mode);
    let (mut stops, mut seen, mut late) = (0, 0, 0);
    loop {
        let stop = m.run(u64::MAX);
        let now = m.bus.cycles();
        let new: Vec<_> = log.borrow()[seen..].to_vec();
        seen += new.len();
        match stop {
            Stop::Requested => {
                // events in one round share its start cycle; the stop is at that round's end
                let &(_, t) = new.iter().rev().find(|(k, _)| kinds.contains(k)).expect("a stop with no event that asked for it");
                assert!(now >= t, "{} {mode:?}: stopped at {now}, before the event at {t}", S::NAME);
                let ran = (0..S::CORES).map(|i| S::core_cycles(&m, i)).max().unwrap().max(m.bus.cpu_cycles_for_bus(now));
                late = late.max(ran - m.bus.cpu_cycles_for_bus(t));
                stops += 1;
            }
            Stop::Halted => break,
            s => panic!("{} {mode:?}: {s:?}", S::NAME),
        }
    }
    assert_eq!(state(&m, &log), state(&free, &free_log), "{} {mode:?}: a run stopped at {kinds:?} differs from one never stopped", S::NAME);
    if matches!(mode, Mode::Batched) { assert!(free.bb_stats[0] > 0, "{}: no round batch ran", S::NAME); }
    (stops, late)
}

/// Every mode on one chip: GPIO and UART events each stop the run, within `bound(mode)` CPU cycles.
fn every_path<S: Chip>(cores: usize, modes: &[Mode], bound: fn(Mode) -> u64) {
    for &mode in modes {
        let (gpio, late_g) = stops_on::<S>(&[Kind::Gpio], mode);
        let (uart, late_u) = stops_on::<S>(&[Kind::Uart], mode);
        let (both, late_b) = stops_on::<S>(&[Kind::Gpio, Kind::Uart], mode);
        let late = late_g.max(late_u).max(late_b);
        println!("{} {mode:?}: stops at GPIO {gpio}, at UART {uart}, at either {both}; at most {late} CPU cycles after the event", S::NAME);
        // each core makes two GPIO events per UART byte; events of one round share one stop
        assert!(gpio >= 10 * cores && uart >= 5 * cores && both >= gpio.max(uart), "{} {mode:?}: {gpio} {uart} {both}", S::NAME);
        assert!(late <= bound(mode), "{} {mode:?}: a stop {late} CPU cycles after its event, more than {}", S::NAME, bound(mode));
        // both cores ran
        let (mut m, _) = machine::<S>(&[], mode);
        m.run(u64::MAX);
        assert!(m.cores.iter().take(cores).all(|c| c.insn_count() > 1000), "{} {mode:?}: {:?}", S::NAME, m.cores.iter().map(|c| c.insn_count()).collect::<Vec<_>>());
    }
}

/// One scheduling round: 64 instructions natively at one cycle each, and the approximate and
/// frontier paths' quantum of 64 at CPI 1 (no memory stalls in this guest's RAM loop); one
/// instruction under a cost model; a 4096-instruction solo batch with frontiers and virtual quanta.
fn bound(mode: Mode) -> u64 {
    match mode { Mode::CostModel => 1, Mode::FrontiersBatched => 4096, _ => 64 }
}
const MODES: [Mode; 4] = [Mode::Rounds, Mode::CostModel, Mode::Approximate, Mode::Frontiers];

#[test]
fn classic_esp32_both_cores_stop_at_board_events() { every_path::<esp32::Esp32>(2, &MODES, bound); }
#[test]
fn s3_both_cores_stop_at_board_events() {
    every_path::<esp32s3::S3>(2, &MODES, bound);
    every_path::<esp32s3::S3>(2, &[Mode::Batched], bound);
    every_path::<esp32s3::S3>(1, &[Mode::FrontiersBatched], bound);
    std::env::remove_var("ESP32SIM_VQ_NATIVE");
}
#[test]
fn c3_stops_at_board_events() { every_path::<esp32c3::C3>(1, &MODES, bound); }
#[test]
fn c6_stops_at_board_events() { every_path::<esp32c6::C6>(1, &MODES, bound); }

/// A request made between runs ends the next run before it runs anything; one withdrawn does not.
#[test]
fn a_request_between_runs_ends_the_next_at_once() {
    let (mut m, _) = recorder::<esp32::Esp32>(&[]);
    m.max_cycles = end::<esp32::Esp32>();
    let stop = m.stop_request();
    stop.request();
    assert!(matches!(m.run(u64::MAX), Stop::Requested));
    assert_eq!((m.bus.cycles(), m.insns()), (0, 0));
    stop.request();
    stop.clear();
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    assert!(!stop.is_requested());
}

/// `run_until_cycle` (single core, as the C6's Cooja bridge runs it) returns `Requested`, not a
/// host event's `Yield`, at the end of the round in which a callback asked, and the run is the one
/// that never returned; a request made before a call ends it at once.
#[test]
fn run_until_cycle_returns_at_a_request() {
    fn go(ask: bool) -> (usize, u64, State) {
        let (mut m, log) = recorder::<esp32c6::C6>(if ask { &[Kind::Uart] } else { &[] });
        let target = end::<esp32c6::C6>();
        let (mut yields, mut late, mut seen) = (0, 0, 0);
        loop {
            match m.run_until_cycle(target) {
                esp_soc::RunUntil::Reached => break,
                esp_soc::RunUntil::Yield => panic!("a host event with no radio"),
                esp_soc::RunUntil::Requested => {
                    let &(_, t) = log.borrow()[seen..].iter().rev().find(|(k, _)| *k == Kind::Uart).expect("a yield with no event");
                    seen = log.borrow().len();
                    late = late.max(m.bus.cpu_cycles_for_bus(m.bus.cycles() - t));
                    yields += 1;
                }
                esp_soc::RunUntil::Stop(s) => panic!("{s:?}"),
            }
        }
        (yields, late, state(&m, &log))
    }
    let (none, _, free) = go(false);
    let (yields, late, asked) = go(true);
    assert_eq!(none, 0);
    assert!(yields >= 5, "{yields}");
    assert!(late <= 64, "{late}");
    assert_eq!(asked, free);
    let (mut m, _) = recorder::<esp32c6::C6>(&[]);
    m.stop_request().request();
    let at = (m.bus.cycles(), m.cores[0].insn_count());
    assert!(matches!(m.run_until_cycle(end::<esp32c6::C6>()), esp_soc::RunUntil::Requested));
    assert_eq!((m.bus.cycles(), m.cores[0].insn_count()), at, "a request before the call runs nothing");
}

/// The browser's externally run quantum ends its run at a request too.
#[test]
fn an_external_quantum_ends_at_a_request() {
    let (mut m, _) = recorder::<esp32c3::C3>(&[]);
    m.max_cycles = end::<esp32c3::C3>();
    assert!(m.finish_browser_external_quantum().is_none());
    m.stop_request().request();
    assert!(matches!(m.finish_browser_external_quantum(), Some(Stop::Requested)));
    assert!(m.finish_browser_external_quantum().is_none());
}

/// A board that asks for a stop from a device tick, at its own deadline (as a board whose peer
/// must be heard at a given time would), while the core sleeps in `wfi`.
struct Alarm { at: VirtualCycle, stop: StopRequest, fired: Rc<RefCell<Vec<VirtualCycle>>> }
impl BoardModel for Alarm {
    fn name(&self) -> &'static str { "alarm" }
    fn uses_gpio_edges(&self) -> bool { true }
    fn next_deadline(&self) -> Option<VirtualCycle> { Some(self.at) }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        if cycle >= self.at {
            self.fired.borrow_mut().push(cycle);
            self.at += 3_000;
            self.stop.request();
        }
    }
}

/// `wfi; j .-4` at 0x40800000 (`riscv32-esp-elf-as -march=rv32imc`, esp-14.2.0_20260121).
const RV_WFI: [u8; 6] = [0x73, 0x00, 0x50, 0x10, 0xf5, 0xbf];

/// A tick that asks, with every core asleep, ends `run` and `run_until_cycle` at that tick: the
/// idle skip stops there.
#[test]
fn a_request_from_a_tick_ends_an_idle_skip() {
    for until in [false, true] {
        let fired = Rc::new(RefCell::new(Vec::new()));
        let mut m = esp32c6::machine([0x24, 0x6f, 0x28, 0, 0, 4], 4 << 20);
        m.console.capture = true;
        m.bus.board = Box::new(Alarm { at: 10_000, stop: m.stop_request(), fired: fired.clone() });
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4080_0000, &RV_WFI).unwrap();
        m.cores[0].pc = 0x4080_0000;
        let target = 99_000;
        m.max_cycles = target;
        let mut stops = Vec::new();
        loop {
            let asked = if until {
                match m.run_until_cycle(target) { esp_soc::RunUntil::Reached => break, esp_soc::RunUntil::Requested => true, esp_soc::RunUntil::Yield => panic!("a host event with no radio"), esp_soc::RunUntil::Stop(s) => panic!("{s:?}") }
            } else {
                match m.run(u64::MAX) { Stop::Halted => break, Stop::Requested => true, s => panic!("{s:?}") }
            };
            if asked { stops.push(m.bus.cycles()); }
        }
        assert!(m.cores[0].waiting(), "the core sleeps");
        assert_eq!(stops.len(), 30, "until={until}: {stops:?}");
        assert_eq!(stops, *fired.borrow(), "until={until}: each stop at the tick that asked");
    }
}

/// A request made in the round that reaches `max_cycles` is returned after `Halted`, by the next
/// run before it runs anything, on the round path and on the cost-model path alike.
#[test]
fn max_cycles_in_the_same_round_comes_first() {
    for cost in [false, true] {
        let fired = Rc::new(RefCell::new(Vec::new()));
        let mut m = esp32c6::machine([0x24, 0x6f, 0x28, 0, 0, 4], 4 << 20);
        m.console.capture = true;
        m.bus.board = Box::new(Alarm { at: 10_000, stop: m.stop_request(), fired: fired.clone() });
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4080_0000, &RV_WFI).unwrap();
        m.cores[0].pc = 0x4080_0000;
        if cost { m.set_cost_model(Box::new(UnitCost)).unwrap(); }
        m.max_cycles = 10_000;
        assert!(matches!(m.run(u64::MAX), Stop::Halted), "cost={cost}");
        assert_eq!(*fired.borrow(), [10_000], "cost={cost}");
        let at = m.bus.cycles();
        assert!(matches!(m.run(u64::MAX), Stop::Halted), "cost={cost}: max_cycles still comes first");
        assert_eq!(m.bus.cycles(), at, "cost={cost}");
        m.max_cycles = 20_000;
        assert!(matches!(m.run(u64::MAX), Stop::Requested), "cost={cost}");
        assert_eq!(m.bus.cycles(), at, "cost={cost}: the request ends the next run at once");
        assert!(matches!(m.run(u64::MAX), Stop::Requested), "cost={cost}: the next alarm");
        assert_eq!(m.bus.cycles(), 13_000, "cost={cost}");
    }
}

/// `usb_host::run_machine_until` (the USB host scripts' run loop) runs on to its target past a
/// request, and the run is the one with no request.
#[test]
fn the_usb_host_run_loop_runs_on_past_a_request() {
    let run = |ask: bool| {
        let fired = Rc::new(RefCell::new(Vec::new()));
        let mut m = esp32c6::machine([0x24, 0x6f, 0x28, 0, 0, 4], 4 << 20);
        m.console.capture = true;
        let stop = if ask { m.stop_request() } else { StopRequest::default() };
        m.bus.board = Box::new(Alarm { at: 10_000, stop, fired: fired.clone() });
        m.bus.attach_board_devices();
        m.bus.load_bytes(0x4080_0000, &RV_WFI).unwrap();
        m.cores[0].pc = 0x4080_0000;
        let mut insns = u64::MAX;
        let r = esp_soc::usb_host::run_machine_until(&mut m, 1_000_000, &mut insns, |_| Err("reset".into()));
        let fired = fired.borrow().len();
        (r, m.bus.cycles(), m.cores[0].insn_count(), fired)
    };
    let free = run(false);
    let asked = run(true);
    assert_eq!(asked.0, Ok(()));
    assert!(asked.3 > 40, "{}", asked.3);
    assert_eq!(asked, free);
}

/// The P4 and C6 pair (`CoSim`) runs both chips to each slice's end past a request the P4's board
/// makes: the pair is the one with no request, and nothing is reported as stopped.
#[test]
fn the_p4_c6_pair_runs_on_past_a_request() {
    const J_SELF: [u8; 4] = [0x6f, 0, 0, 0];
    let run = |ask: bool| {
        let fired = Rc::new(RefCell::new(Vec::new()));
        let mut p4 = esp32p4::machine([0x30, 0xed, 0xa0, 0, 0, 1], 1 << 20);
        p4.bus.load_bytes(0x4ff0_0000, &J_SELF).unwrap();
        p4.bus.load_bytes(0x4fc0_0000, &J_SELF).unwrap();
        p4.cores[0].pc = 0x4ff0_0000;
        let stop = if ask { p4.stop_request() } else { StopRequest::default() };
        p4.bus.board = Box::new(Alarm { at: 10_000, stop, fired: fired.clone() });
        p4.bus.attach_board_devices();
        let mut c6 = esp32c6::machine([0x40, 0x4c, 0xca, 0, 0, 1], 1 << 20);
        c6.bus.load_bytes(0x4080_0000, &J_SELF).unwrap();
        c6.bus.load_bytes(0x4000_0000, &J_SELF).unwrap();
        c6.cores[0].pc = 0x4080_0000;
        let mut cs = esp32sim::cosim::CoSim::new(p4, c6, esp32sim::cosim::Config::default());
        let r = cs.run_until(200_000);
        let c6 = cs.c6.borrow().m.bus.cycles();
        let fired = fired.borrow().len();
        (r.is_ok(), cs.summary.stopped.clone(), cs.p4.bus.cycles(), cs.p4.cores[0].insn_count(), c6, fired)
    };
    let free = run(false);
    let asked = run(true);
    assert!(asked.0 && asked.1.is_none(), "{asked:?}");
    assert!(asked.5 > 10, "{asked:?}");
    assert_eq!(asked, free);
}
