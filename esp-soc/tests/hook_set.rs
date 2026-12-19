//! The machine's hook test (EX280): which pcs reach `Soc::function_hook`, stubs and probes, on the
//! block path and the single-step path, and after stubs, probes and hooks change between runs.
use emu_core::core::pc_bit;
use emu_core::{Bus, Core, Fault, StepKind, StepOutcome, Trap};
use esp_periph::Misc;
use esp_soc::{BoardModel, DebugFlags, Machine, NoBoard, Observer, RunUntil, Soc, SocBus, Stop, Wants};
use std::cell::RefCell;

thread_local! {
    /// What ran at a hooked pc, in order: a probe print, a question to the chip's hook, a stub.
    static EVENTS: RefCell<Vec<(&'static str, u32)>> = const { RefCell::new(Vec::new()) };
}
fn event(what: &'static str, pc: u32) { EVENTS.with(|e| e.borrow_mut().push((what, pc))); }

/// One core that walks a 4 KiB loop of two-byte no-ops (pc + 2, wrapping), as compressed RISC-V code
/// does, so every halfword pc is a block start once per lap when it is a boundary. A hook, stub or probe returns past the next word.
struct HookCore { pc: u32, insns: u64, boundaries: u64, probed: RefCell<Vec<u32>>, stubbed: Vec<u32> }
const LOOP: u32 = 0x1000;
const SKIP: u32 = 8;

impl Core for HookCore {
    type Irq = bool;
    fn reset(&mut self) { self.pc = 0; }
    fn pc(&self) -> u32 { self.pc }
    fn set_pc(&mut self, pc: u32) { self.pc = pc; }
    fn waiting(&self) -> bool { false }
    fn insn_count(&self) -> u64 { self.insns }
    fn set_irq(&mut self, _irq: bool) {}
    fn irq_pending(&self) -> bool { false }
    fn irq_bits(irq: &bool) -> u32 { *irq as u32 }
    fn advance_cycles(&mut self, _cycles: u32) {}
    fn step<B: Bus>(&mut self, _bus: &mut B) -> StepOutcome {
        let pc = self.pc;
        self.insns += 1;
        self.pc = (pc + 2) % LOOP;
        StepOutcome { pc, next_pc: self.pc, bytes: Some([0; 4]), length: 2, kind: StepKind::Retired, control: None }
    }
    /// A block ends before a boundary-bloom pc, as the real cores' blocks do.
    fn run<B: Bus>(&mut self, bus: &mut B, budget: u32) -> (u32, Option<Trap>) {
        for i in 0..budget {
            if i > 0 && self.boundaries & pc_bit(self.pc) != 0 { return (i, None); }
            self.step(bus);
        }
        (budget, None)
    }
    fn set_boundaries(&mut self, bloom: u64) { self.boundaries = bloom; }
    fn regs(&self, _out: &mut Vec<(&'static str, u32)>) {}
    fn arg<B: Bus>(&self, _bus: &mut B, _n: usize) -> u32 { 0 }
    fn return_from_stub<B: Bus>(&mut self, _bus: &mut B, _v: u32) { event("stub", self.pc); self.stubbed.push(self.pc); self.pc = (self.pc + SKIP) % LOOP; self.insns += 1; }
    fn disasm(&self, _pc: u32, _bytes: [u8; 4]) -> String { String::new() }
    fn insn_len(_bytes: [u8; 4]) -> u32 { 2 }
    const TRACE_WIDTH: usize = 1;
    fn trace_regs(&self) -> String { String::new() }
    fn regtrace_line(&self, _pc: u32) -> String { String::new() }
    fn dump(&self, _core: usize, _sym: &dyn Fn(u32) -> String) -> String { String::new() }
    fn has_trap_handler(&self) -> bool { false }
    fn probe_args<B: Bus>(&self, _bus: &mut B) -> String { event("probe", self.pc); self.probed.borrow_mut().push(self.pc); String::new() }
    fn return_address<B: Bus>(&self, _bus: &mut B) -> u32 { 0 }
}

/// `hooks` are the chip's function hooks; `asked` is every pc `function_hook` was called at.
struct HookBus { cycles: u64, dirty: bool, misc: Misc, board: Box<dyn BoardModel>, hooks: Vec<u32>, asked: Vec<u32> }

impl Bus for HookBus {
    fn note_code_page(&mut self, _vidx: u32) {}
    fn read8(&mut self, _a: u32) -> Result<u8, Fault> { Ok(0) }
    fn read16(&mut self, _a: u32) -> Result<u16, Fault> { Ok(0) }
    fn read32(&mut self, _a: u32) -> Result<u32, Fault> { Ok(0) }
    fn write8(&mut self, _a: u32, _v: u8) -> Result<(), Fault> { Ok(()) }
    fn write16(&mut self, _a: u32, _v: u16) -> Result<(), Fault> { Ok(()) }
    fn write32(&mut self, _a: u32, _v: u32) -> Result<(), Fault> { Ok(()) }
    fn fetch(&mut self, _pc: u32) -> Result<[u8; 4], Fault> { Ok([0; 4]) }
    fn note_pc(&mut self, _pc: u32) {}
    fn tick(&mut self, cycles: u32) -> u32 { self.cycles += cycles as u64; 1 }
}

impl SocBus for HookBus {
    fn cycles(&self) -> u64 { self.cycles }
    fn next_deadline(&self) -> Option<u64> { None }
    fn irq_dirty(&mut self) -> &mut bool { &mut self.dirty }
    fn refresh_irq(&mut self) -> bool { false }
    fn misc(&mut self) -> &mut Misc { &mut self.misc }
    fn load_bytes(&mut self, _address: u32, _data: &[u8]) -> Result<(), String> { Ok(()) }
    fn write_flash(&mut self, _offset: usize, _data: &[u8]) -> Result<(), String> { Ok(()) }
    fn read_flash(&self, _offset: usize, _len: usize) -> Option<&[u8]> { None }
    fn flash_len(&self) -> usize { 0 }
    fn boot_app(&mut self, _app_off: usize) -> Result<u32, String> { Ok(0) }
    fn reboot(&mut self, _mac: [u8; 6]) -> u32 { 0 }
    fn sw_reset(&self) -> bool { false }
    fn request_reset(&mut self, _cause: u32) {}
    fn reset_cause(&self) -> u32 { 0 }
    fn last_fault(&self) -> Option<(u32, bool)> { None }
    fn console_take(&mut self) -> [Vec<u8>; 4] { std::array::from_fn(|_| Vec::new()) }
    fn serial_input(&mut self, _data: &[u8]) {}
    fn uart_input(&mut self, _n: usize, _data: &[u8]) {}
    fn gpio_set_input(&mut self, _pin: u8, _level: bool) {}
    fn gpio_input(&self) -> u64 { 0 }
    fn observe_gpio(&mut self, _on: bool) {}
    fn take_gpio_events(&mut self) -> Vec<(u64, u8, bool)> { Vec::new() }
    fn board(&mut self) -> &mut dyn BoardModel { &mut *self.board }
    fn board_ref(&self) -> &dyn BoardModel { &*self.board }
    fn audio(&self) -> (&[i16], u32) { (&[], 44_100) }
    fn irq_sources_of(&self, _core: usize, _line: u32) -> Vec<usize> { Vec::new() }
    fn set_debug(&mut self, _flags: &DebugFlags) {}
    fn set_flash_size(&mut self, _bytes: usize) {}
    fn set_strap(&mut self, _value: u32) {}
    fn set_reset_cause(&mut self, _cause: u32) {}
}

struct HookSoc;
impl Soc for HookSoc {
    type Core = HookCore;
    type Bus = HookBus;
    const NAME: &'static str = "hooks";
    const ROM_ELF: &'static str = "hooks.elf";
    const CPU_HZ: u64 = 1_000_000;
    const CORES: usize = 1;
    const IDLE_CHUNK: u64 = 64;
    const ROM_DATA_TABLE: &'static [&'static str] = &[];
    fn new_core(_i: usize) -> HookCore { HookCore { pc: 0, insns: 0, boundaries: 0, probed: RefCell::new(Vec::new()), stubbed: Vec::new() } }
    fn reset_core(core: &mut HookCore, _i: usize) { core.pc = 0; }
    fn boot_core(core: &mut HookCore, entry: u32) { core.pc = entry; }
    fn irqs(_bus: &HookBus, out: &mut [bool]) { out.fill(false); }
    fn function_hooks(bus: &HookBus) -> &[u32] { &bus.hooks }
    fn function_hook(core: &mut HookCore, bus: &mut HookBus) -> bool {
        bus.asked.push(core.pc);
        event("hook", core.pc);
        if !bus.hooks.contains(&core.pc) { return false; }
        core.pc = (core.pc + SKIP) % LOOP;
        core.insns += 1;
        true
    }
}

/// Wants every instruction, so the machine single-steps (`step_core`).
struct Stepper;
impl Observer<HookSoc> for Stepper {
    fn name(&self) -> &'static str { "stepper" }
    fn wants(&self) -> Wants { Wants::INSN }
}

/// The ways a machine runs a core, each of which rebuilds the hook set at its start.
#[derive(Clone, Copy, Debug)]
enum Mode { Run, RunUntilCycle, ApproximateTiming, ApproximateFrontiers }
const MODES: [Mode; 4] = [Mode::Run, Mode::RunUntilCycle, Mode::ApproximateTiming, Mode::ApproximateFrontiers];

fn machine(hooks: &[u32], single_step: bool, mode: Mode) -> Machine<HookSoc> {
    let bus = HookBus { cycles: 0, dirty: false, misc: Misc::new(), board: Box::new(NoBoard), hooks: hooks.to_vec(), asked: Vec::new() };
    let mut m = Machine::new([0; 6], bus);
    if single_step { m.add_observer(Box::new(Stepper)); }
    if matches!(mode, Mode::ApproximateTiming | Mode::ApproximateFrontiers) { m.set_approximate_jit_timing(1, 64).unwrap(); }
    if matches!(mode, Mode::ApproximateFrontiers) { m.set_approximate_jit_frontiers(true).unwrap(); }
    m
}

/// Two laps of the loop; the hooks, stubs and probes each skip one word, so a lap is a little short.
fn two_laps(m: &mut Machine<HookSoc>, mode: Mode) {
    m.bus.asked.clear();
    EVENTS.with(|e| e.borrow_mut().clear());
    m.cores[0].probed.borrow_mut().clear();
    m.cores[0].stubbed.clear();
    let start = m.cores[0].insns;
    while m.cores[0].insns - start < 2 * u64::from(LOOP / 2) - 16 {
        match mode {
            Mode::RunUntilCycle => { let to = m.bus.cycles + 64; assert!(matches!(m.run_until_cycle(to), RunUntil::Reached)); }
            _ => assert!(matches!(m.run(64), Stop::MaxInsns)),
        }
    }
}

const HOOKS: [u32; 2] = [0x040, 0x384];
const STUB: u32 = 0x108;
const PROBE: u32 = 0x200;
/// Not hooked, but in the same bloom bucket as a hook, the stub or the probe: `(pc >> 2) & 63` agrees.
const COLLIDING: [u32; 5] = [0x140, 0x240, 0x084, 0x208, 0x300];

/// Blocks and single steps, in every mode.
fn every_path(test: impl Fn(bool, Mode, String)) {
    for mode in MODES { for single_step in [false, true] { test(single_step, mode, format!("{mode:?}, {}", if single_step { "single-step" } else { "blocks" })); } }
}

#[test]
fn every_hook_stub_and_probe_pc_is_hit_and_bloom_collisions_reach_no_map() {
    every_path(|single_step, mode, path| {
        let mut m = machine(&HOOKS, single_step, mode);
        m.stubs.insert(STUB, 7);
        m.fn_probes.insert(PROBE, "probe".into());
        let bloom = HOOKS.iter().chain([&STUB, &PROBE]).fold(0, |b, &pc| b | pc_bit(pc));
        assert!(COLLIDING.iter().all(|&pc| bloom & pc_bit(pc) != 0), "the colliding pcs pass the bloom");
        two_laps(&mut m, mode);
        let mut asked = m.bus.asked.clone();
        asked.sort_unstable();
        assert_eq!(asked, [HOOKS[0], HOOKS[0], STUB, STUB, PROBE, PROBE, HOOKS[1], HOOKS[1]], "{path}: only hooked pcs reach function_hook");
        assert_eq!(*m.cores[0].probed.borrow(), [PROBE, PROBE], "{path}");
        assert_eq!(m.cores[0].stubbed, [STUB, STUB], "{path}");
        assert_eq!(m.stub_hits, 2, "{path}");
    });
}

#[test]
fn on_a_hit_the_probe_prints_then_the_hook_is_asked_then_the_stub_runs() {
    every_path(|single_step, mode, path| {
        let mut m = machine(&HOOKS, single_step, mode);
        m.stubs.insert(STUB, 7);
        for pc in [STUB, HOOKS[0]] { m.fn_probes.insert(pc, "probe".into()); }
        two_laps(&mut m, mode);
        let at = |pc: u32| EVENTS.with(|e| e.borrow().iter().filter(|&&(_, p)| p == pc).map(|&(what, _)| what).collect::<Vec<_>>());
        assert_eq!(at(STUB), ["probe", "hook", "stub", "probe", "hook", "stub"], "{path}: a stub's pc that is no hook");
        assert_eq!(at(HOOKS[0]), ["probe", "hook", "probe", "hook"], "{path}: the hook ran, so no stub is looked for");
    });
}

/// The C6's hooks sit at halfword pcs (IDF v5.5.4 `gatt_server`: `esp_vhci_host_send_packet` at
/// 0x4203c84e), in the same bloom bucket as the word pc before them.
#[test]
fn a_halfword_hook_is_hit_and_its_word_neighbour_is_not() {
    const HALF: u32 = 0x0c2;
    assert_eq!(pc_bit(HALF), pc_bit(HALF & !3));
    every_path(|single_step, mode, path| {
        let mut m = machine(&[HALF], single_step, mode);
        m.stubs.insert(HALF + 0x100, 3);
        two_laps(&mut m, mode);
        let mut asked = m.bus.asked.clone();
        asked.sort_unstable();
        assert_eq!(asked, [HALF, HALF, HALF + 0x100, HALF + 0x100], "{path}: the halfword pcs, not 0x0c0 or 0x1c0");
        assert_eq!(m.cores[0].stubbed, [HALF + 0x100, HALF + 0x100], "{path}");
    });
}

#[test]
fn hooks_stubs_and_probes_changed_between_runs_take_effect_at_the_next_run() {
    every_path(|single_step, mode, path| {
        let mut m = machine(&HOOKS, single_step, mode);
        two_laps(&mut m, mode);
        assert!(m.bus.asked.iter().all(|pc| HOOKS.contains(pc)) && m.bus.asked.len() == 4, "{path}: {:x?}", m.bus.asked);

        // A second `enable_ble` replaces the chip's hooks: the old one is gone, the new one is hit.
        m.bus.hooks = vec![HOOKS[1], 0x500];
        two_laps(&mut m, mode);
        let mut asked = m.bus.asked.clone();
        asked.sort_unstable();
        assert_eq!(asked, [HOOKS[1], HOOKS[1], 0x500, 0x500], "{path}: the new hooks");

        // A stub and a probe added, then removed.
        m.stubs.insert(STUB, 1);
        m.fn_probes.insert(PROBE, "probe".into());
        two_laps(&mut m, mode);
        assert_eq!((m.cores[0].stubbed.len(), m.cores[0].probed.borrow().len()), (2, 2), "{path}: added");
        assert!(m.bus.asked.contains(&STUB) && m.bus.asked.contains(&PROBE), "{path}");
        m.stubs.clear();
        m.fn_probes.clear();
        two_laps(&mut m, mode);
        assert_eq!((m.cores[0].stubbed.len(), m.cores[0].probed.borrow().len()), (0, 0), "{path}: removed");
        assert!(!m.bus.asked.contains(&STUB) && !m.bus.asked.contains(&PROBE), "{path}: {:x?}", m.bus.asked);

        // A stub at a hook's pc: the hook answers first, as before.
        m.stubs.insert(0x500, 1);
        two_laps(&mut m, mode);
        assert!(m.cores[0].stubbed.is_empty(), "{path}: the chip's hook wins over a stub at its pc");
    });
}
