//! Native code against the block interpreter on random programs: every instruction the native
//! emitters compile (and two they hand back to the interpreter), on random registers, window
//! state, shift amounts, loop registers and memory, with the software TLB mapped, unmapped and
//! with the bus ending every block. After the same instructions both must leave the same state,
//! the same trap and the same memory. The instructions come from random words the decoder
//! accepts, so no hand-written encoding can drift from the decoder.
#![cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "linux")))]

use emu_core::bus::{tlb_index, FastMem, TlbEntry, PREV_PAGE_BYTES, TLB_ENTRIES, VPAGE_SHIFT};
use xtensa_lx7::block::run_block;
use xtensa_lx7::state::ps;
use xtensa_lx7::{decode, Bus, Cpu, Fault, FlatRam, Op, Trap};

const CODE: u32 = 0x4037_0000;
const CODE_LEN: usize = 4096;
const DATA: u32 = 0x3ffb_0000;
const DATA_LEN: usize = 1024;
const VECBASE: u32 = CODE + 0x800;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode { Tlb, NoTlb, Breaks,
    /// no TLB; an access to the first word of each 16 bytes of data asks the block to end, as a
    /// device register does, until the next `run_block` call (the test clears `brk`)
    Device }

struct DiffBus { code: FlatRam, data: FlatRam, tlb: Box<[TlbEntry; TLB_ENTRIES]>, ver: Vec<u32>, mode: Mode, brk: bool }

impl DiffBus {
    fn new(code: &[u8], data: &[u8], mode: Mode) -> DiffBus {
        let mut b = DiffBus { code: FlatRam::new(CODE, CODE_LEN), data: FlatRam::new(DATA, DATA_LEN), tlb: Box::new([TlbEntry::EMPTY; TLB_ENTRIES]),
            ver: vec![0; 1 + (DATA_LEN >> VPAGE_SHIFT)], mode, brk: false };
        b.code.mem.copy_from_slice(code);
        b.data.mem.copy_from_slice(data);
        // the data pages' versions follow the code page's (index 0)
        b.tlb[tlb_index(DATA)] = TlbEntry { lo: DATA, hi: DATA + DATA_LEN as u32, base: b.data.mem.as_mut_ptr(), vbase: 1, writable: 1, off: 0, src: 0, code: 1 }.with_span();
        b
    }
    /// A data access; in `Device` mode one to a device word raises the block break.
    fn data(&mut self, a: u32) -> bool {
        let hit = a.wrapping_sub(DATA) < DATA_LEN as u32;
        if hit && self.mode == Mode::Device && (a - DATA) & 0xc == 0 { self.brk = true; }
        hit
    }
    /// What the chip buses do on a store: bump every page the bytes touch, and the previous
    /// page too within its last PREV_PAGE_BYTES (an instruction there may straddle in).
    fn bump(&mut self, a: u32, n: u32) {
        let off = a - DATA;
        for p in off.saturating_sub(PREV_PAGE_BYTES) >> VPAGE_SHIFT..=(off + n - 1).min(DATA_LEN as u32 - 1) >> VPAGE_SHIFT { self.ver[1 + p as usize] += 1; }
    }
}

impl Bus for DiffBus {
    fn note_code_page(&mut self, _vidx: u32) {} // The code is read-only to the guest: stores to it fault.
    fn read8(&mut self, a: u32) -> Result<u8, Fault> { if self.data(a) { self.data.read8(a) } else { self.code.read8(a) } }
    fn read16(&mut self, a: u32) -> Result<u16, Fault> { if self.data(a) { self.data.read16(a) } else { self.code.read16(a) } }
    fn read32(&mut self, a: u32) -> Result<u32, Fault> { if self.data(a) { self.data.read32(a) } else { self.code.read32(a) } }
    fn write8(&mut self, a: u32, v: u8) -> Result<(), Fault> { if self.data(a) { self.data.write8(a, v)?; self.bump(a, 1); Ok(()) } else { Err(Fault::Unmapped) } }
    fn write16(&mut self, a: u32, v: u16) -> Result<(), Fault> { if self.data(a) { self.data.write16(a, v)?; self.bump(a, 2); Ok(()) } else { Err(Fault::Unmapped) } }
    fn write32(&mut self, a: u32, v: u32) -> Result<(), Fault> { if self.data(a) { self.data.write32(a, v)?; self.bump(a, 4); Ok(()) } else { Err(Fault::Unmapped) } }
    fn fetch(&mut self, pc: u32) -> Result<[u8; 4], Fault> { self.code.fetch(pc) }
    fn page_versions(&self) -> &[u32] { &self.ver }
    fn block_break(&self) -> bool { self.mode == Mode::Breaks || self.brk }
    fn fast_mem(&mut self) -> Option<FastMem> {
        if self.mode == Mode::Tlb { Some(FastMem { tlb: self.tlb.as_ptr(), page_ver: self.ver.as_mut_ptr() }) } else { None }
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 16) as u32 }
    fn below(&mut self, n: u32) -> u32 { self.next() % n }
    /// Register values that reach the edges: zero, ±1, the sign bit, data addresses, small numbers.
    fn value(&mut self) -> u32 {
        match self.below(8) {
            0 => [0, 1, u32::MAX, 0x8000_0000, 0x7fff_ffff, 0xffff, 0x8000, 31, 32][self.below(9) as usize],
            1 | 2 => DATA + self.below(DATA_LEN as u32 + 16).wrapping_sub(8),
            3 => self.below(64),
            4 => CODE + self.below(CODE_LEN as u32),
            _ => self.next() << 16 ^ self.next(),
        }
    }
}

/// Instructions the native emitters compile (RETW too: its slow path calls the interpreter), plus
/// RSR, WSR, LSI and SSI, which they hand to the interpreter (LSI and SSI reach the bus from
/// inside `h_exec`, so a block break raised there is seen)
/// (`Op::Mov` is absent: the decoder reports `mov` as the `or` it encodes).
const WANTED: &[Op] = { use Op::*; &[Nop, NopN, Memw, Extw, Movi, MoviN, MovN, Add, AddN, Sub, Addi, Addmi, AddiN, Addx2, Addx4, Addx8, Subx2, Subx4, Subx8
       , And, Or, Xor, Neg, Abs, Extui, Sext, Slli, Srai, Srli, Ssr, Ssl, Ssa8l, Ssa8b, Ssai, Sll, Srl, Sra, Src, Nsau
       , Min, Max, Minu, Maxu, Moveqz, Movnez, Movltz, Movgez, Movf, Movt, Mull, Muluh, Mulsh, Mul16u, Mul16s
       , Quou, Quos, Remu, Rems, Salt, Saltu
       , L8ui, L16ui, L16si, L32i, L32iN, L32ai, L32r, S8i, S16i, S32i, S32iN, S32ri
       , J, Beqz, BeqzN, Bnez, BnezN, Bltz, Bgez, Beqi, Bnei, Blti, Bgei, Bltui, Bgeui
       , Bnone, Bany, Ball, Bnall, Beq, Bne, Blt, Bge, Bltu, Bgeu, Bbc, Bbs, Bbci, Bbsi, Bf, Bt
       , Retw, RetwN, Rsr, Wsr, Lsi, Ssi] };
fn wanted(op: Op) -> bool { WANTED.contains(&op) }

/// Decoder-accepted words of the wanted instructions, up to 64 per instruction, so a program can
/// pick instructions evenly: by raw encoding space a three-register operation is a 1/4096 draw.
fn pool(rng: &mut Rng) -> Vec<Vec<u32>> {
    let mut by_op: Vec<(Op, Vec<u32>)> = Vec::new();
    for _ in 0..4_000_000 {
        let w = rng.next() & 0xff_ffff;
        let op = decode(CODE, w.to_le_bytes()).op;
        if !wanted(op) { continue; }
        // RSR/WSR only of SAR, LBEG, LEND, LCOUNT and BR (others reach state outside the comparison)
        if matches!(op, Op::Rsr | Op::Wsr) && ![3u32, 0, 1, 2, 4].contains(&((w >> 8) & 0xff)) { continue; }
        match by_op.iter_mut().find(|(o, _)| *o == op) { Some((_, v)) => if v.len() < 64 { v.push(w) }, None => by_op.push((op, vec![w])) }
    }
    let missing: Vec<Op> = WANTED.iter().copied().filter(|op| !by_op.iter().any(|(o, _)| o == op)).collect();
    assert!(missing.is_empty(), "no encoding drawn for {missing:?}");
    by_op.into_iter().map(|(_, v)| v).collect()
}

/// Random code: words of evenly chosen instructions, back to back. Returns the code and its
/// instruction boundaries.
fn program(rng: &mut Rng, pool: &[Vec<u32>]) -> (Vec<u8>, Vec<u32>) {
    let mut code = vec![0u8; CODE_LEN];
    let (mut at, mut starts) = (0usize, Vec::new());
    while at + 3 <= CODE_LEN {
        let ws = &pool[rng.below(pool.len() as u32) as usize];
        let bytes = ws[rng.below(ws.len() as u32) as usize].to_le_bytes();
        let len = decode(CODE + at as u32, bytes).len as usize;
        code[at..at + len].copy_from_slice(&bytes[..len]);
        starts.push(CODE + at as u32);
        at += len;
    }
    (code, starts)
}

fn cpu(rng: &mut Rng, starts: &[u32]) -> Cpu {
    let mut c = Cpu::new(0);
    c.blocks.set_jit_hot(0); // compile at decode, whatever XTENSA_JIT_HOT says
    c.lx6 = rng.below(2) == 0;
    for r in c.ar.iter_mut() { *r = rng.value(); }
    c.windowbase = rng.below(16);
    c.windowstart = (rng.next() & 0xffff) | 1 << c.windowbase;
    c.ps = ps::WOE | rng.below(4) << ps::CALLINC_SHIFT;
    c.vecbase = VECBASE;
    c.sar = if rng.below(2) == 0 { [0, 1, 31, 32, 33, 63][rng.below(6) as usize] } else { rng.below(64) };
    c.br = rng.next() & 0xffff;
    c.lbeg = starts[rng.below(starts.len() as u32) as usize];
    c.lend = starts[rng.below(starts.len() as u32) as usize];
    c.lcount = rng.below(4);
    c.pc = starts[rng.below(starts.len() as u32 / 2) as usize];
    c
}

type State = (Vec<u32>, [u32; 12], [u32; 8], u64, Vec<u8>, Vec<u32>);
fn state(c: &Cpu, b: &DiffBus) -> State {
    (c.ar.to_vec(), [c.pc, c.windowbase, c.windowstart, c.ps, c.sar, c.lbeg, c.lend, c.lcount, c.br, c.exccause, c.excvaddr, c.ccount], c.epc, c.insn_count, b.data.mem.clone(), b.ver.clone())
}

/// Run `n` scheduling steps with the JIT on or off, through exceptions (the vectors hold random
/// code too); returns the state, every trap with the instruction count it came at, and how many
/// instructions native code ran.
fn run(mut c: Cpu, mut b: DiffBus, jit: bool, n: u32) -> (State, Vec<(u64, Trap)>, u64) {
    c.blocks.jit_enabled = jit;
    let (mut left, mut traps) = (n, Vec::new());
    while left > 0 {
        let (used, t) = run_block(&mut c, &mut b, left);
        left -= used.clamp(1, left);
        if let Some(t) = t { traps.push((c.insn_count, t)); }
    }
    let jitted = c.blocks.jit_instructions;
    (state(&c, &b), traps, jitted)
}

#[test]
fn native_code_matches_the_interpreter_on_random_programs() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let pool = pool(&mut rng);
    let (mut jitted, mut total) = (0, 0);
    for case in 0..400 {
        let (code, starts) = program(&mut rng, &pool);
        let data: Vec<u8> = (0..DATA_LEN).map(|_| rng.next() as u8).collect();
        let c = cpu(&mut rng, &starts);
        for mode in [Mode::Tlb, Mode::NoTlb, Mode::Breaks] {
            let (want, want_trap, _) = run(c.clone(), DiffBus::new(&code, &data, mode), false, 400);
            let (got, got_trap, n) = run(c.clone(), DiffBus::new(&code, &data, mode), true, 400);
            jitted += n; total += got.3;
            assert_eq!(got_trap, want_trap, "case {case} {mode:?}: traps");
            assert_eq!(got.3, want.3, "case {case} {mode:?}: instruction count");
            assert_eq!(got.1, want.1, "case {case} {mode:?}: pc, windowbase, windowstart, ps, sar, lbeg, lend, lcount, br, exccause, excvaddr, ccount");
            assert_eq!(got.0, want.0, "case {case} {mode:?}: address registers");
            assert_eq!(got.2, want.2, "case {case} {mode:?}: epc");
            assert!(got.4 == want.4, "case {case} {mode:?}: data memory");
            assert_eq!(got.5, want.5, "case {case} {mode:?}: page write versions");
        }
    }
    assert!(jitted * 2 > total, "native code ran only {jitted} of {total} instructions");
}

/// One instruction at a time on the values random state rarely reaches: every pair of edge
/// operands, every edge shift amount, and loads and stores at every offset around each page
/// boundary of the mapped data.
#[test]
fn native_code_matches_the_interpreter_on_edge_operands() {
    const EDGES: [u32; 10] = [0, 1, 2, 31, 32, u32::MAX, 0x8000_0000, 0x7fff_ffff, 0xffff, 0x8000];
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let pool = pool(&mut rng);
    let data: Vec<u8> = (0..DATA_LEN).map(|_| rng.next() as u8).collect();
    let (mut checked, mut jitted) = (0u32, 0u64);
    for words in &pool {
        for &w in words.iter().take(2) {
            let mut code = vec![0u8; CODE_LEN];
            code[..3].copy_from_slice(&w.to_le_bytes()[..3]);
            let i = decode(CODE, w.to_le_bytes());
            let memory = matches!(i.op, Op::L8ui | Op::L16ui | Op::L16si | Op::L32i | Op::L32iN | Op::L32ai | Op::S8i | Op::S16i | Op::S32i | Op::S32iN | Op::S32ri);
            // (s value, t value) pairs: edge operands, or for memory an address at each page edge
            let mut pairs = Vec::new();
            if memory {
                for page in 0..=(DATA_LEN >> VPAGE_SHIFT) as u32 { for d in 0..8u32 { let at = (DATA + (page << VPAGE_SHIFT)).wrapping_add(d).wrapping_sub(4); pairs.push((at.wrapping_sub(i.imm as u32), rng.next())); } }
            } else {
                for &a in &EDGES { for &b in &EDGES { pairs.push((a, b)); } }
            }
            for (vs, vt) in pairs {
                let shifts = matches!(i.op, Op::Sll | Op::Srl | Op::Sra | Op::Src);
                for sar in [0, 1, 31, 32, 33, 63] {
                    let mut c = Cpu::new(0);
                    c.blocks.set_jit_hot(0); // compile at decode, whatever XTENSA_JIT_HOT says
                    c.ps = ps::WOE; c.vecbase = VECBASE; c.windowbase = 0; c.windowstart = 1; c.sar = sar; c.br = 0x5555;
                    c.lbeg = CODE; c.lend = CODE + 0x100; c.lcount = 0; c.pc = CODE;
                    c.set_ar(i.t, vt); c.set_ar(i.s, vs);
                    for mode in [Mode::Tlb, Mode::NoTlb] {
                        let (want, want_trap, _) = run(c.clone(), DiffBus::new(&code, &data, mode), false, 1);
                        let (got, got_trap, n) = run(c.clone(), DiffBus::new(&code, &data, mode), true, 1);
                        jitted += n;
                        let what = format!("{:?} {w:06x} s={vs:#x} t={vt:#x} sar={sar} {mode:?}", i.op);
                        assert_eq!(got_trap, want_trap, "{what}: traps");
                        assert_eq!((got.0, got.1, got.3), (want.0, want.1, want.3), "{what}: registers");
                        assert!(got.4 == want.4, "{what}: data memory");
                        assert_eq!(got.5, want.5, "{what}: page write versions");
                        checked += 1;
                    }
                    if !shifts { break; }
                }
            }
        }
    }
    assert!(checked > 20_000, "only {checked} runs");
    // a single instruction a block: most runs reach native code (traps and fetch faults do not)
    assert!(jitted * 2 > checked as u64, "native code ran in only {jitted} of {checked} runs");
}

/// EX277: blocks compiled only at their third entry (`set_jit_hot`), on random programs run in
/// slices of 1 to 7 instructions, so budget cuts resume mid-block both before and after a block
/// is compiled. Same comparison as above. The lazy path exists only where the backend compiles
/// lazily by default (x86-64); on AArch64 `set_jit_hot` is a no-op and this compiles at decode.
#[test]
fn late_compiled_native_code_matches_the_interpreter() {
    let mut rng = Rng(0x6a09_e667_f3bc_c908);
    let pool = pool(&mut rng);
    let (mut late, mut jitted) = (0u64, 0u64);
    for case in 0..150 {
        let (code, starts) = program(&mut rng, &pool);
        let data: Vec<u8> = (0..DATA_LEN).map(|_| rng.next() as u8).collect();
        let c = cpu(&mut rng, &starts);
        let slices: Vec<u32> = (0..400).map(|_| 1 + rng.below(7)).collect();
        let mut results = Vec::new();
        for jit in [false, true] {
            let (mut c, mut b) = (c.clone(), DiffBus::new(&code, &data, Mode::Tlb));
            c.blocks.jit_enabled = jit;
            c.blocks.set_jit_hot(3);
            let mut traps = Vec::new();
            for &n in &slices { let (_, t) = run_block(&mut c, &mut b, n); if let Some(t) = t { traps.push((c.insn_count, t)); } }
            if jit { late += c.blocks.compiled; jitted += c.blocks.jit_instructions; }
            results.push((state(&c, &b), traps));
        }
        let (want, got) = (&results[0], &results[1]);
        assert_eq!(got.1, want.1, "case {case}: traps");
        assert_eq!((&got.0 .0, &got.0 .1, got.0 .3), (&want.0 .0, &want.0 .1, want.0 .3), "case {case}: registers");
        assert!(got.0 .4 == want.0 .4, "case {case}: data memory");
        assert_eq!(got.0 .5, want.0 .5, "case {case}: page write versions");
    }
    assert!(late > 100 && jitted > 10_000, "only {late} blocks compiled late, {jitted} instructions natively");
}

/// A device's request to end the block (`Bus::block_break`), raised by an access and cleared when
/// the next block starts: native code must end the block where the interpreter does, after a
/// load or store helper and after an interpreter call. `Mode::Breaks` cannot show this (the break
/// is always on, and nothing depends on where a block ends), so this compares every
/// `run_block` call's result and pc.
#[test]
fn native_code_ends_the_block_where_a_device_asks() {
    let mut rng = Rng(0xbb67_ae85_84ca_a73b);
    let pool = pool(&mut rng);
    let (mut breaks, mut jitted) = (0u32, 0u64);
    for case in 0..800 {
        let (code, starts) = program(&mut rng, &pool);
        let data: Vec<u8> = (0..DATA_LEN).map(|_| rng.next() as u8).collect();
        let c = cpu(&mut rng, &starts);
        let mut seqs = Vec::new();
        for jit in [false, true] {
            let (mut c, mut b) = (c.clone(), DiffBus::new(&code, &data, Mode::Device));
            c.blocks.jit_enabled = jit;
            c.blocks.set_jit_hot(0);
            let mut seq = Vec::new();
            for _ in 0..200 {
                b.brk = false;
                let (used, t) = run_block(&mut c, &mut b, 32);
                if !jit && b.brk { breaks += 1; }
                seq.push((used, c.pc, t));
            }
            if jit { jitted += c.blocks.jit_instructions; }
            seqs.push((seq, state(&c, &b)));
        }
        let ((want, ws), (got, gs)) = (&seqs[0], &seqs[1]);
        if let Some(i) = (0..want.len()).find(|&i| want[i] != got[i]) {
            panic!("case {case}: call {i}: interpreter {:?}, native {:?}", want[i], got[i]);
        }
        assert_eq!((&gs.0, &gs.1, gs.3), (&ws.0, &ws.1, ws.3), "case {case}: registers");
        assert!(gs.4 == ws.4, "case {case}: data memory");
    }
    assert!(breaks > 800 && jitted > 10_000, "only {breaks} device breaks, {jitted} instructions natively");
}

/// `Core::run` goes on from block to block; the machine used to be asked after each one. On
/// random programs, in rounds of 64 instructions as the machine schedules them, with a CCOMPARE
/// due every few blocks and a device whose accesses toggle an interrupt line: every trap, every
/// point where the machine must look at the bus, and the final state must be those of one block
/// per call, with the interpreter and with native code.
#[test]
fn consecutive_blocks_match_one_block_per_call() {
    const LINE: u32 = 1; // external, level-triggered, priority 1
    let timers = xtensa_lx7::state::TIMER_INTERRUPT;
    let mut rng = Rng(0xa54f_f53a_5f1d_36f1);
    let pool = pool(&mut rng);
    let (mut calls, mut device, mut timer) = ([0u64; 2], 0usize, 0usize);
    for case in 0..300 {
        let (code, starts) = program(&mut rng, &pool);
        let data: Vec<u8> = (0..DATA_LEN).map(|_| rng.next() as u8).collect();
        let mut c = cpu(&mut rng, &starts);
        c.intenable = LINE | 1 << timers[0] | 1 << timers[1];
        for mode in [Mode::Tlb, Mode::Device] {
            let period = 20 + rng.below(200);
            let mut results = Vec::new();
            for (single, jit) in [(true, false), (false, false), (false, true)] {
                let (mut c, mut b) = (c.clone(), DiffBus::new(&code, &data, mode));
                c.blocks.jit_enabled = jit;
                let (mut events, mut lines) = (Vec::new(), 0);
                let arm = |c: &mut Cpu, i: u32| { c.write_sr(xtensa_lx7::state::sr::CCOMPARE0 + i, c.ccount.wrapping_add(period / (1 + 2 * i))); };
                arm(&mut c, 0); arm(&mut c, 1);
                for _ in 0..12 {
                    let mut left = 64u32;
                    while left > 0 {
                        let (used, trap) = if single { run_block(&mut c, &mut b, left) } else { emu_core::Core::run(&mut c, &mut b, left) };
                        calls[usize::from(!single)] += 1;
                        assert!(used > 0 && used <= left);
                        left -= used;
                        if let Some(t) = trap {
                            events.push((c.insn_count, c.pc, Some(t)));
                            // what a handler does: acknowledge the source and unmask (the vectors hold random code)
                            match t {
                                Trap::Interrupt(0) => { lines = 0; emu_core::Core::set_irq(&mut c, 0); }
                                Trap::Interrupt(i) => arm(&mut c, timers.iter().position(|&t| t == i).unwrap() as u32),
                                _ => {}
                            }
                            c.ps &= !(ps::EXCM | ps::INTLEVEL_MASK);
                        }
                        if std::mem::take(&mut b.brk) { lines ^= LINE; emu_core::Core::set_irq(&mut c, lines); events.push((c.insn_count, c.pc, None)); }
                    }
                }
                results.push((state(&c, &b), c.interrupt, events));
            }
            assert!(results[1] == results[0], "case {case} {mode:?}: interpreter");
            assert!(results[2] == results[0], "case {case} {mode:?}: native code");
            let count = |want: &dyn Fn(u32) -> bool| results[0].2.iter().filter(|e| matches!(e.2, Some(Trap::Interrupt(i)) if want(i))).count();
            device += count(&|i| i == 0);
            timer += count(&|i| i != 0);
        }
    }
    // random code traps and touches the device often; the calls saved are the block edges crossed (none if every
    // block is its own call), and how many there are depends on the instruction pool
    assert!(calls[0] > calls[1] / 2 + 20_000, "runs must span blocks: {calls:?}");
    assert!(device > 100 && timer > 100, "only {device} device and {timer} timer interrupts");
}
