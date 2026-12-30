//! `Core::run` on native hosts goes from block to block within its budget. It must come back to
//! the machine wherever the machine acts between two blocks, and leave the state that one block
//! per call, or one instruction at a time, leaves. Random programs: `jit_differential.rs`.
use emu_core::{core::pc_bit, Core};
use xtensa_lx7::state::{ps, sr, vec, INTTYPE_LEVEL};
use xtensa_lx7::{decode, disasm, step, Bus, Cpu, Fault, FlatRam, Trap};

const BASE: u32 = 0x4037_0000;
const VECBASE: u32 = BASE + 0x800;
/// The one device register of `Device`; an access ends the block, as on the chips' buses.
const REG: u32 = 0x6000_0000;

fn cpu(jit: bool) -> Cpu {
    let mut c = Cpu::new(0);
    c.blocks.set_jit_hot(0);
    c.blocks.jit_enabled = jit;
    (c.pc, c.ps, c.vecbase) = (BASE, 0, VECBASE);
    c
}
fn ram(code: &[u8], listing: &[&str]) -> FlatRam {
    let mut ram = FlatRam::new(BASE, 4096);
    ram.mem[..code.len()].copy_from_slice(code);
    let mut pc = BASE;
    for want in listing { let i = decode(pc, ram.fetch(pc).unwrap()); assert_eq!(&disasm::format(&i), want); pc += i.len as u32; }
    ram
}
type State = (Vec<u32>, [u32; 9], u64);
fn state(c: &Cpu) -> State { (c.ar.to_vec(), [c.pc, c.ps, c.windowbase, c.windowstart, c.epc[1], c.exccause, c.interrupt, c.ccount, c.lcount], c.insn_count) }

/// RAM with one device register whose write drives a level-1 interrupt line, and which defers
/// device accesses while `armed` (virtual quanta).
struct Device { ram: FlatRam, dirty: bool, line: u32, armed: bool, deferred: bool, refusals: u32 }
impl Device { fn new(ram: FlatRam) -> Device { Device { ram, dirty: false, line: 0, armed: false, deferred: false, refusals: 0 } } }
impl Bus for Device {
    fn note_code_page(&mut self, _: u32) {}
    fn read8(&mut self, a: u32) -> Result<u8, Fault> { self.ram.read8(a) }
    fn read16(&mut self, a: u32) -> Result<u16, Fault> { self.ram.read16(a) }
    fn read32(&mut self, a: u32) -> Result<u32, Fault> { if a == REG { assert!(!self.armed, "undeferred access"); self.dirty = true; Ok(self.line) } else { self.ram.read32(a) } }
    fn write8(&mut self, a: u32, v: u8) -> Result<(), Fault> { self.ram.write8(a, v) }
    fn write16(&mut self, a: u32, v: u16) -> Result<(), Fault> { self.ram.write16(a, v) }
    fn write32(&mut self, a: u32, v: u32) -> Result<(), Fault> { if a == REG { assert!(!self.armed, "undeferred access"); self.line = v; self.dirty = true; Ok(()) } else { self.ram.write32(a, v) } }
    fn fetch(&mut self, pc: u32) -> Result<[u8; 4], Fault> { self.ram.fetch(pc) }
    fn page_versions(&self) -> &[u32] { self.ram.page_versions() }
    fn block_break(&self) -> bool { self.dirty }
    fn defer_armed(&self) -> bool { self.armed }
    fn defer_access(&mut self, a: u32) -> bool {
        if !self.armed || a != REG { return false; }
        self.refusals += 1;
        assert!(self.refusals < 100, "the core retries a deferred access instead of returning");
        self.deferred = true; true
    }
    fn deferred(&self) -> bool { self.deferred }
}

/// addi.n a3,a3,-1 ; j BASE: two instructions a block.
const SPIN: [u8; 5] = [0x0b, 0x33, 0x86, 0xfe, 0xff];
const SPIN_LISTING: [&str; 2] = ["addi.n a3, a3, -1", "j 40370000"];

#[test]
fn one_call_runs_consecutive_blocks_up_to_its_budget() {
    for jit in [false, true] {
        for budget in [1, 2, 3, 64, 65] {
            let (mut c, mut bus) = (cpu(jit), ram(&SPIN, &SPIN_LISTING));
            assert_eq!(c.run(&mut bus, budget), (budget, None), "jit={jit}");
            let (mut one, mut bus) = (cpu(false), ram(&SPIN, &SPIN_LISTING));
            for _ in 0..budget { step(&mut one, &mut bus).unwrap(); }
            assert_eq!(state(&c), state(&one), "jit={jit} budget={budget}");
        }
    }
}

/// A stub or probe address: the machine looks there before the block runs. Another pc with the same bloom bit
/// does not end the run.
#[test]
fn a_boundary_address_ends_the_run() {
    for jit in [false, true] {
        // addi.n a3,a3,-1 ; j +0 ; addi.n a3,a3,-1 ; j BASE
        let code = [0x0b, 0x33, 0x06, 0x00, 0x00, 0x00, 0x0b, 0x33, 0x06, 0xfd, 0xff];
        let (mut c, mut bus) = (cpu(jit), ram(&code, &["addi.n a3, a3, -1", "j 40370006"]));
        c.set_boundaries(pc_bit(BASE + 6), &[BASE + 6]);
        assert_eq!((c.run(&mut bus, 64), c.pc), ((2, None), BASE + 6), "jit={jit}");
        let alias = BASE + 6 + 256;
        assert_eq!(pc_bit(alias), pc_bit(BASE + 6));
        c.set_boundaries(pc_bit(alias), &[alias]);
        assert_eq!(c.run(&mut bus, 64), (64, None), "jit={jit}: a false bloom hit");
    }
}

/// Block observers get a callback, and the timing models charge their prices, after every block.
/// The CPI of approximate timing may be 1, the value it has without it.
#[test]
fn observers_and_timing_models_get_one_block_per_call() {
    for jit in [false, true] {
        let (mut c, mut bus) = (cpu(jit), ram(&SPIN, &SPIN_LISTING));
        c.set_block_observation(true);
        assert_eq!(c.run(&mut bus, 64), (2, None), "observed, jit={jit}");
        c.set_block_observation(false);
        assert_eq!(c.run(&mut bus, 64), (64, None), "not observed, jit={jit}");
        c.price_control = true;
        assert_eq!(c.run(&mut bus, 64), (2, None), "priced control flow, jit={jit}");
        c.price_control = false;
        c.set_approximate_cpi(1);
        assert_eq!(c.run(&mut bus, 64), (2, None), "approximate timing, jit={jit}");
    }
}

/// addi.n a3,a3,-1 ; j +0 ; s32i.n a2,a4,0 ; j BASE. With device accesses deferred the core stops
/// in front of the store, whether instructions of this call ran before it or none did.
#[test]
fn a_deferred_device_access_returns_to_the_machine() {
    let code = [0x0b, 0x33, 0x06, 0x00, 0x00, 0x00, 0x29, 0x04, 0x06, 0xfd, 0xff];
    for jit in [false, true] {
        let mut bus = Device::new(ram(&code, &["addi.n a3, a3, -1", "j 40370006"]));
        let mut c = cpu(jit);
        c.set_ar(4, REG);
        bus.armed = true;
        assert_eq!((c.run(&mut bus, 64), c.pc), ((2, None), BASE + 6), "jit={jit}: the blocks before the store");
        assert!(std::mem::take(&mut bus.deferred));
        assert_eq!((c.run(&mut bus, 64), c.pc), ((0, None), BASE + 6), "jit={jit}: nothing can run");
        assert!(std::mem::take(&mut bus.deferred));
        assert_eq!((c.insn_count, c.ccount, bus.refusals), (2, 2, 2), "jit={jit}");
        bus.armed = false;
        assert_eq!((c.run(&mut bus, 64), c.pc), ((1, None), BASE + 8), "jit={jit}: the store ends its block and the run");
    }
}

/// The store raises an interrupt line in the middle of a run: the machine presents it before the
/// next instruction, so the interrupt is taken there and not at the end of the budget.
#[test]
fn a_line_raised_inside_a_run_interrupts_at_the_next_instruction() {
    let code = [0x0b, 0x33, 0x06, 0x00, 0x00, 0x00, 0x29, 0x04, 0x06, 0xfd, 0xff];
    let irq = 1 << 0;
    assert_ne!(INTTYPE_LEVEL & irq, 0);
    for jit in [false, true] {
        let mut bus = Device::new(ram(&code, &["addi.n a3, a3, -1", "j 40370006"]));
        let mut c = cpu(jit);
        c.set_ar(4, REG); c.set_ar(2, irq);
        c.intenable = irq;
        assert_eq!(c.run(&mut bus, 64), (3, None), "jit={jit}");
        assert!(std::mem::take(&mut bus.dirty));
        c.set_irq(bus.line);
        assert_eq!(c.run(&mut bus, 61), (1, Some(Trap::Interrupt(0))), "jit={jit}");
        assert_eq!((c.epc[1], c.pc), (BASE + 8, VECBASE + vec::KERNEL), "jit={jit}");
    }
}

/// A CCOMPARE match at every distance from the start of a run, so on, before and behind the block
/// edges: the interrupt is taken at the instruction where single steps take it.
#[test]
fn a_timer_due_inside_a_run_interrupts_at_its_instruction() {
    for due in 1..40 {
        let mut seen = Vec::new();
        for mode in 0..3 {
            let (mut c, mut bus) = (cpu(mode == 2), ram(&SPIN, &SPIN_LISTING));
            c.intenable = 1 << 6;
            c.write_sr(sr::CCOMPARE0, due);
            let trap = if mode == 0 { (0..64).find_map(|_| step(&mut c, &mut bus).err()) } else { c.run(&mut bus, 64).1 };
            assert_eq!(trap, Some(Trap::Interrupt(6)), "due={due} mode={mode}");
            seen.push(state(&c));
        }
        assert_eq!((&seen[1], &seen[2]), (&seen[0], &seen[0]), "due={due}");
        assert_eq!(seen[0].2, u64::from(due));
    }
}

/// A loop that, at its 20th pass, stores a new first instruction over its own start and jumps
/// there: the block already decoded, compiled and run 20 times in this call is stale.
#[test]
fn a_store_into_the_next_block_is_seen_inside_a_run() {
    // movi.n a5,1 ; add.n a6,a6,a5 ; addi.n a9,a9,-1 ; bnez.n a9,+3 ; s16i a7,a4,0 ; j BASE
    let code = [0x0c, 0x15, 0x5a, 0x66, 0x0b, 0x99, 0xcc, 0x19, 0x72, 0x54, 0x00, 0x46, 0xfc, 0xff];
    let listing = ["movi.n a5, 1", "add.n a6, a6, a5", "addi.n a9, a9, -1", "bnez.n a9, 4037000b", "s16i a7, a4, 0", "j 40370000"];
    let mut seen = Vec::new();
    for mode in 0..3 {
        let (mut c, mut bus) = (cpu(mode == 2), ram(&code, &listing));
        c.set_ar(4, BASE); c.set_ar(7, 0x250c); c.set_ar(9, 20);                    // 0c 25: movi.n a5,2
        if mode == 0 { for _ in 0..200 { step(&mut c, &mut bus).unwrap(); } } else { assert_eq!(c.run(&mut bus, 200), (200, None)); }
        assert_eq!(bus.mem[..2], [0x0c, 0x25]);
        seen.push(state(&c));
    }
    assert_eq!((&seen[1], &seen[2]), (&seen[0], &seen[0]));
    assert!(seen[0].0[6] > 40, "passes after the store add 2: {}", seen[0].0[6]);
}

/// Recursive call8 until the window file wraps: the overflow exception ends the run at the call
/// that touches the live window, a block edge.
#[test]
fn a_window_exception_at_a_block_edge_ends_the_run() {
    // BASE: call8 +8 ; j . ; (pad) ; BASE+8: entry a1,32 ; call8 BASE+8
    let mut code = vec![0u8; 16];
    let call8 = |at: u32, to: u32| ((((to as i32 - (at as i32 & !3) - 4) >> 2) as u32 & 0x3ffff) << 6 | 0x25).to_le_bytes();
    code[..3].copy_from_slice(&call8(0, 8)[..3]);
    code[8..11].copy_from_slice(&[0x36, 0x41, 0x00]);
    code[11..14].copy_from_slice(&call8(11, 8)[..3]);
    let mut seen = Vec::new();
    for mode in 0..3 {
        let (mut c, mut bus) = (cpu(mode == 2), ram(&code, &["call8 40370008"]));
        assert_eq!(disasm::format(&decode(BASE + 8, bus.fetch(BASE + 8).unwrap())), "entry a1, 32");
        assert_eq!(disasm::format(&decode(BASE + 11, bus.fetch(BASE + 11).unwrap())), "call8 40370008");
        c.ps = ps::WOE;
        c.set_ar(1, BASE + 0x700);
        let trap = if mode == 0 { (0..200).find_map(|_| step(&mut c, &mut bus).err()) } else { c.run(&mut bus, 200).1 };
        assert!(matches!(trap, Some(Trap::Exception(0x202))), "mode={mode}: {trap:?}");
        assert!(c.insn_count > 10, "several blocks ran first");
        seen.push(state(&c));
    }
    assert_eq!((&seen[1], &seen[2]), (&seen[0], &seen[0]));
}

/// addi.n a3,a3,-1 ; j +0 ; waiti 0 ; j .: a sleeping core goes back to the machine, which skips
/// its idle time.
#[test]
fn waiti_ends_the_run() {
    let code = [0x0b, 0x33, 0x06, 0x00, 0x00, 0x00, 0x00, 0x70, 0x00, 0x06, 0xff, 0xff];
    for jit in [false, true] {
        let (mut c, mut bus) = (cpu(jit), ram(&code, &["addi.n a3, a3, -1", "j 40370006"]));
        assert_eq!(c.run(&mut bus, 64), (3, None), "jit={jit}");
        assert!(c.waiting);
        assert_eq!(c.run(&mut bus, 61), (1, None), "jit={jit}: asleep, one cycle a call");
    }
}
