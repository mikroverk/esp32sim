//! x86-64 code generation for scheduled blocks: the AArch64 emitter in `mod.rs`, instruction for
//! instruction, with the same exits, helpers and results, so the interpreter stays the oracle.
//!
//! Register plan (System V callee-saved, so helpers may be called freely):
//!   rbx = &Cpu, ebp = instructions left, r12d = windowbase*4, r13 = TLB entries, r14 = &Bus,
//!   r15 = &Helpers. The initial budget is kept at [rsp]; the write-version counters (the
//!   seventh argument) stay where the caller passed them, at [rsp + PVER_ARG].
//! Six callee-saved registers are four fewer than AArch64 pins, so `cpu.lend` is compared in
//! memory: only helpers can change it, as only helpers make AArch64 reload w26/w28.
//! Scratch: rax, rcx, rdx, rsi, rdi, r8, r9; r10d carries "the bus wants the block to end",
//! r11 the guest register index. Guest register `n` lives at `ar[(r12d + n) & 63]`.
use super::host::{exec_helper, EXIT_CUT, EXIT_END, EXIT_LEFT, EXIT_TRAP, EXIT_TRAP_PRE, H_EXEC, H_OVERFLOW, H_RAISE_MEM, H_READ16, H_READ32, H_READ8, H_WRITE16, H_WRITE32, H_WRITE8};
pub use super::host::{run, CodeCache, Helpers, AVAILABLE, CODE_CUT, CODE_END, CODE_LEFT, CODE_TRAP, CODE_TRAP_PRE, NONE};
use super::x64::{mem, mem_idx, Alu, Asm, Cond, Label, Mem, Px, PxShift, Reg, Sh, Ss, R10, R11, R12, R13, R14, R15, R8, R9, RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP};
use crate::block::BlockInsn;
use crate::bus::{TlbEntry, TLB_ENTRIES, TLB_INDEX_SHIFT, TLB_XOR_SHIFT, VPAGE_SHIFT};
use crate::decode::{Insn, Op};
use crate::state::{exc, ps, Cpu};

const OFF_PC: i32 = std::mem::offset_of!(Cpu, pc) as i32;
const OFF_AR: i32 = std::mem::offset_of!(Cpu, ar) as i32;
const OFF_WB: i32 = std::mem::offset_of!(Cpu, windowbase) as i32;
const OFF_WS: i32 = std::mem::offset_of!(Cpu, windowstart) as i32;
const OFF_PS: i32 = std::mem::offset_of!(Cpu, ps) as i32;
const OFF_SAR: i32 = std::mem::offset_of!(Cpu, sar) as i32;
const OFF_LBEG: i32 = std::mem::offset_of!(Cpu, lbeg) as i32;
const OFF_LEND: i32 = std::mem::offset_of!(Cpu, lend) as i32;
const OFF_LCOUNT: i32 = std::mem::offset_of!(Cpu, lcount) as i32;
const OFF_BR: i32 = std::mem::offset_of!(Cpu, br) as i32;
const OFF_FR: i32 = std::mem::offset_of!(Cpu, fr) as i32;
const OFF_QR: i32 = std::mem::offset_of!(Cpu, qr) as i32;
const OFF_SAR_BYTE: i32 = std::mem::offset_of!(Cpu, sar_byte) as i32;
const OFF_PIE_MODE: i32 = std::mem::offset_of!(Cpu, approximate_pie_mode) as i32;
const OFF_CPENABLE: i32 = std::mem::offset_of!(Cpu, cpenable) as i32;

const TLB_INDEX_BITS: u32 = TLB_ENTRIES.ilog2();
/// Scale an index by the entry size: size == TLB_ENTRY_ODD << TLB_ENTRY_SHIFT.
const TLB_ENTRY_SHIFT: u32 = std::mem::size_of::<TlbEntry>().trailing_zeros();
const TLB_ENTRY_ODD: u32 = (std::mem::size_of::<TlbEntry>() >> TLB_ENTRY_SHIFT) as u32;
const TLB_LO: i32 = std::mem::offset_of!(TlbEntry, lo) as i32;
const TLB_HI: i32 = std::mem::offset_of!(TlbEntry, hi) as i32;
const TLB_BASE: i32 = std::mem::offset_of!(TlbEntry, base) as i32;
const TLB_VBASE: i32 = std::mem::offset_of!(TlbEntry, vbase) as i32;
const TLB_WRITABLE: i32 = std::mem::offset_of!(TlbEntry, writable) as i32;
// Generated instructions require power-of-two indexing and encodable shifts.
const _: () = {
    assert!(TLB_ENTRIES.is_power_of_two() && TLB_INDEX_BITS > 0 && TLB_INDEX_BITS < 32);
    assert!(matches!(TLB_ENTRY_ODD, 1 | 5) && TLB_ENTRY_SHIFT < 32);   // 1 << k, or 5 << k with one lea
    assert!(TLB_INDEX_SHIFT < 32 && TLB_XOR_SHIFT < 32);
    assert!(VPAGE_SHIFT >= 3 && VPAGE_SHIFT < 32);
    assert!(std::mem::size_of::<u16>() == 2 && TLB_WRITABLE >= 0);   // `writable` is read as a u16
};

const CPU: Reg = RBX; const LEFT: Reg = RBP; const WB4: Reg = R12; const TLB: Reg = R13; const BUS: Reg = R14; const HELP: Reg = R15;
const IDX: Reg = R11; const FLAG: Reg = R10;
/// Six pushes and the return address leave rsp 8 mod 16; this frame realigns it for calls.
const FRAME: i32 = 40; const BUDGET_SLOT: i32 = 0;
/// The seventh argument, above the frame, the six pushes and the return address.
const PVER_ARG: i32 = FRAME + 6 * 8 + 8;
/// Entries into a block before it is compiled (`XTENSA_JIT_HOT` overrides). EX277: compiling
/// every block as it is decoded lost up to 16% on Intel runners (boot code runs once); 32, the
/// RV32 JIT's value, won on every workload on five runner CPUs.
pub const HOT: u16 = 32;
/// Most code one block can need, with slack; the cache is flushed when less than this is free.
pub const MAX_BLOCK_CODE: usize = 24 * 1024;

type Stub<'a> = Box<dyn FnOnce(&mut Asm) + 'a>;

/// r11 = the slot of guest register `n` in the current window.
fn ar_idx(a: &mut Asm, n: u8) { a.lea(IDX, mem(WB4, n as i32)); a.alu_ri(Alu::And, IDX, 63); }
fn ar_slot() -> Mem { mem_idx(CPU, IDX, 2, OFF_AR) }
fn ld_ar(a: &mut Asm, dst: Reg, n: u8) { ar_idx(a, n); a.load(dst, ar_slot()); }
fn st_ar(a: &mut Asm, n: u8, src: Reg) { ar_idx(a, n); a.store(ar_slot(), src); }
fn fr(n: u8) -> Mem { mem(CPU, OFF_FR + 4 * (n as i32 & 15)) }
fn qr(n: i32) -> Mem { mem(CPU, OFF_QR + 16 * (n & 7)) }
fn add_imm(a: &mut Asm, r: Reg, imm: u32) { if imm != 0 { a.alu_ri(Alu::Add, r, imm); } }
/// One instruction through the interpreter (`h_exec` / `h_pie`): eax holds its result bits.
fn call_exec(a: &mut Asm, insn: u64, pc: u32, h: u32) { a.mov_q(RDI, CPU); a.mov_q(RSI, BUS); a.mov_ri_q(RDX, insn); a.mov_ri(RCX, pc); a.call_m(mem(HELP, h as i32)); }

struct Gen<'a> {
    a: Asm,
    exit_trap: Label, exit_trap_pre: Label, exit_left: Label,
    /// shared tails: ecx holds the pc to store, then leave with EXIT_CUT / EXIT_LEFT
    cut_ecx: Label, left_ecx: Label, loop_shared: Label,
    stubs: Vec<Stub<'a>>,
}

impl<'a> Gen<'a> {
    /// Out-of-line stub that leaves the block at `pc` with EXIT_LEFT (taken branch, bus break).
    fn left_stub(&mut self, pc: u32) -> Label {
        let l = self.a.label();
        let tail = self.left_ecx;
        self.stubs.push(Box::new(move |a: &mut Asm| { a.bind(l); a.mov_ri(RCX, pc); a.jmp(tail); }));
        l
    }
    fn cut_stub(&mut self, pc: u32) -> Label {
        let l = self.a.label();
        let tail = self.cut_ecx;
        self.stubs.push(Box::new(move |a: &mut Asm| { a.bind(l); a.mov_ri(RCX, pc); a.jmp(tail); }));
        l
    }
    /// Probe the software TLB for `size` bytes at esi (left intact, as are edx and the
    /// callee-saved registers). On a hit: rax = &entry, r8 = host base of the entry, r9d =
    /// offset of the access within it. Otherwise jumps to `slow`.
    fn tlb_probe(&mut self, size: u32, slow: Label) {
        let a = &mut self.a;
        a.mov(RAX, RSI); a.shift(Sh::Shr, RAX, TLB_INDEX_SHIFT); a.mov(RCX, RSI); a.shift(Sh::Shr, RCX, TLB_XOR_SHIFT);
        a.alu(Alu::Xor, RAX, RCX); a.alu_ri(Alu::And, RAX, TLB_ENTRIES as u32 - 1);
        // 32-bit operations zero the upper half, so the 64-bit scaling below sees the index alone
        if TLB_ENTRY_ODD == 5 { a.lea(RAX, mem_idx(RAX, RAX, 2, 0)); }
        a.shift_q(Sh::Shl, RAX, TLB_ENTRY_SHIFT); a.alu_q(Alu::Add, RAX, TLB);
        a.load(R8, mem(RAX, TLB_LO)); a.cmp(RSI, R8); a.jcc(Cond::B, slow);
        a.load(R9, mem(RAX, TLB_HI)); a.cmp(RSI, R9); a.jcc(Cond::Ae, slow);
        // Subtract only after ordering the endpoints: addr + size could wrap at 4 GiB.
        a.sub(R9, RSI); a.alu_ri(Alu::Cmp, R9, size); a.jcc(Cond::B, slow);
        a.mov(R9, RSI); a.sub(R9, R8);                                              // offset
        a.load_q(R8, mem(RAX, TLB_BASE));
    }
    /// After `tlb_probe` (rax = &entry, r9d = offset): go on only when the entry is writable and the
    /// write-version bump touches one page and not its first three bytes (an instruction may
    /// straddle into it).
    fn store_check(&mut self, size: u32, slow: Label) {
        let a = &mut self.a;
        a.load_u16(RCX, mem(RAX, TLB_WRITABLE)); a.test(RCX, RCX); a.jcc(Cond::E, slow);
        a.mov(RCX, R9); a.alu_ri(Alu::And, RCX, (1 << VPAGE_SHIFT) - 1); a.alu_ri(Alu::Sub, RCX, emu_core::bus::PREV_PAGE_BYTES);
        a.alu_ri(Alu::Cmp, RCX, (1 << VPAGE_SHIFT) - emu_core::bus::PREV_PAGE_BYTES - size); a.jcc(Cond::A, slow);
    }
    /// `bumps` write-version steps for the store just made, one per word as the bus counts them.
    /// Unconditional on native backends; watched-code gating is used by the WASM one.
    fn bump_version(&mut self, bumps: u32) {
        let a = &mut self.a;
        a.load(RCX, mem(RAX, TLB_VBASE)); a.mov(R11, R9); a.shift(Sh::Shr, R11, VPAGE_SHIFT); a.add(RCX, R11);
        a.load_q(RAX, mem(RSP, PVER_ARG));
        if bumps == 1 { a.inc_m(mem_idx(RAX, RCX, 2, 0)); } else { a.alu_mi(Alu::Add, mem_idx(RAX, RCX, 2, 0), bumps); }
    }
    /// Out of line, the whole instruction through the interpreter, from unchanged state. It does the
    /// loop back-edge itself, so it rejoins at `resume`, behind the inline one.
    fn exec_stub(&mut self, slow: Label, resume: Label, insn: u64, pc: u32, next: u32, helper: u32) {
        let (tr, el) = (self.exit_trap, self.exit_left);
        self.stubs.push(Box::new(move |a: &mut Asm| {
            a.bind(slow);
            call_exec(a, insn, pc, helper);
            a.test_ri(RAX, 1); a.jcc(Cond::Ne, tr);
            a.load(WB4, mem(CPU, OFF_WB)); a.shift(Sh::Shl, WB4, 2);
            a.alu_mi(Alu::Cmp, mem(CPU, OFF_PC), next); a.jcc(Cond::Ne, el);
            a.test_ri(RAX, 2); a.jcc(Cond::Ne, el);
            a.jmp(resume);
        }));
    }
    /// Store xmm0 to FR `r` unless it is a NaN: which payload survives depends on how the host
    /// compiler ordered the operands, so the interpreter computes those.
    fn st_fr(&mut self, r: u8, slow: Label) { self.a.ucomiss(0, 0); self.a.jcc(Cond::P, slow); self.a.movss_store(fr(r), 0); }
    /// A PIE instruction on whole Q registers, as SSE2. False, with nothing emitted, for what the
    /// interpreter keeps. Memory is probed before any register changes, so `slow` can restart it.
    fn vector(&mut self, i: &Insn, fast: bool, slow: Label) -> bool {
        use crate::pie::{extract, ArithOp, Cmp, Kind, Mode, Role, OPS};
        let p = &OPS[i.imm as usize];
        let o = extract(i.raw, p);
        // (store, bytes, post-increment) of the instruction's memory access
        let access = match p.kind {
            Kind::Vld128(m) | Kind::LdUsar(m) => Some((false, 16, m)),
            Kind::Vst128(m) => Some((true, 16, m)),
            Kind::Ldbc { w, mode } => Some((false, w as u32 / 8, mode)),
            Kind::Ldhbc16 | Kind::Arith { ld: true, .. } => Some((false, 16, Mode::Incp)),
            Kind::Arith { st: true, .. } => Some((true, 16, Mode::Incp)),
            _ => None,
        };
        let known = match p.kind {
            Kind::Arith { op: ArithOp::Adds | ArithOp::Subs, w, .. } => w != 32,
            Kind::Arith { op: ArithOp::Max | ArithOp::Min | ArithOp::Mul { .. }, w, .. } => w == 16,
            Kind::Vunzip { w } => w != 32,
            Kind::Vzip { .. } | Kind::Vcmp { .. } | Kind::ZeroQ | Kind::MvQr | Kind::Andq | Kind::Orq | Kind::Xorq => true,
            _ => access.is_some(),
        };
        if !known || (access.is_some() && !fast) { return false; }
        self.a.test_mi8(mem(CPU, OFF_CPENABLE), 1 << 3); self.a.jcc(Cond::E, slow);
        let base = o.get(Role::As) as u8;
        if let Some((store, size, _)) = access {
            // `exec_table` charges the timing experiments (EX059)
            if matches!(p.kind, Kind::Vld128(_) | Kind::Vst128(_) | Kind::LdUsar(_)) { self.a.alu_mi(Alu::Cmp, mem(CPU, OFF_PIE_MODE), 0); self.a.jcc(Cond::Ne, slow); }
            ld_ar(&mut self.a, RSI, base);
            if p.kind == Kind::LdUsar(Mode::Ip) || p.kind == Kind::LdUsar(Mode::Xp) { self.a.mov(RDX, RSI); }
            if size > 1 { self.a.alu_ri(Alu::And, RSI, !(size - 1)); }
            self.tlb_probe(size, slow);
            if store { self.store_check(size, slow); }
        }
        let host = mem_idx(R8, R9, 0, 0);
        let q = |role: Role| qr(o.get(role));
        let a = &mut self.a;
        match p.kind {
            Kind::Vld128(_) => { a.movdqu_load(0, host); a.movdqu_store(q(Role::Qu), 0); }
            Kind::LdUsar(_) => { a.movdqu_load(0, host); a.movdqu_store(q(Role::Qu), 0); a.alu_ri(Alu::And, RDX, 15); a.store(mem(CPU, OFF_SAR_BYTE), RDX); }
            Kind::Vst128(_) => { a.movdqu_load(0, q(Role::Qv)); a.movdqu_store(host, 0); }
            Kind::Ldbc { w, .. } => {
                match w { 8 => a.load_u8(RCX, host), 16 => a.load_u16(RCX, host), _ => a.load(RCX, host) }
                a.movd(0, RCX);
                if w == 8 { a.px(Px::Unpcklbw, 0, 0); }
                if w != 32 { a.pshuflw(0, 0, 0); }
                a.pshufd(0, 0, 0); a.movdqu_store(q(Role::Qu), 0);
            }
            Kind::Ldhbc16 => {
                a.movdqu_load(0, host); a.movdqa(1, 0); a.px(Px::Unpcklwd, 0, 0); a.px(Px::Unpckhwd, 1, 1);
                a.movdqu_store(q(Role::Qu), 0); a.movdqu_store(q(Role::Qu1), 1);
            }
            Kind::Arith { op, w, ld, st } => {
                a.movdqu_load(0, q(Role::Qx)); a.movdqu_load(1, q(Role::Qy));
                match op {
                    ArithOp::Adds => a.px(if w == 8 { Px::Addsb } else { Px::Addsw }, 0, 1),
                    ArithOp::Subs => a.px(if w == 8 { Px::Subsb } else { Px::Subsw }, 0, 1),
                    ArithOp::Max => a.px(Px::Maxsw, 0, 1),
                    ArithOp::Min => a.px(Px::Minsw, 0, 1),
                    ArithOp::Mul { signed } => {
                        // 32-bit products shifted by SAR (a count past 31 fills, as the 64-bit shift does), then their low halves
                        a.movdqa(2, 0); a.px(Px::Mullw, 0, 1); a.px(if signed { Px::Mulhw } else { Px::Mulhuw }, 2, 1);
                        a.movdqa(1, 0); a.px(Px::Unpcklwd, 0, 2); a.px(Px::Unpckhwd, 1, 2);
                        a.load(RCX, mem(CPU, OFF_SAR)); a.alu_ri(Alu::And, RCX, 63); a.movd(2, RCX);
                        for x in [0, 1] { a.px(if signed { Px::Srad } else { Px::Srld }, x, 2); a.px_shift(PxShift::Slld, x, 16); a.px_shift(PxShift::Srad, x, 16); }
                        a.px(Px::Packssdw, 0, 1);
                    }
                }
                a.movdqu_store(q(if o.has(Role::Qz) { Role::Qz } else { Role::Qa }), 0);
                if ld { a.movdqu_load(0, host); a.movdqu_store(q(Role::Qu), 0); }
                if st { a.movdqu_load(0, q(Role::Qv)); a.movdqu_store(host, 0); }
            }
            Kind::Vcmp { cmp, w } => {
                let (x, y) = if cmp == Cmp::Lt { (Role::Qy, Role::Qx) } else { (Role::Qx, Role::Qy) };
                a.movdqu_load(0, q(x)); a.movdqu_load(1, q(y));
                a.px(match (cmp == Cmp::Eq, w) { (true, 8) => Px::Cmpeqb, (true, 16) => Px::Cmpeqw, (true, _) => Px::Cmpeqd, (false, 8) => Px::Cmpgtb, (false, 16) => Px::Cmpgtw, _ => Px::Cmpgtd }, 0, 1);
                a.movdqu_store(q(Role::Qa), 0);
            }
            Kind::Vzip { w } => {
                let (lo, hi) = match w { 8 => (Px::Unpcklbw, Px::Unpckhbw), 16 => (Px::Unpcklwd, Px::Unpckhwd), _ => (Px::Unpckldq, Px::Unpckhdq) };
                a.movdqu_load(0, q(Role::Qs0)); a.movdqu_load(1, q(Role::Qs1)); a.movdqa(2, 0);
                a.px(lo, 0, 1); a.px(hi, 2, 1); a.movdqu_store(q(Role::Qs0), 0); a.movdqu_store(q(Role::Qs1), 2);
            }
            Kind::Vunzip { w } => {
                // each lane pair as one wide lane: sign-extend its low or high half, then pack without saturating
                let (left, right, pack, n) = if w == 8 { (PxShift::Sllw, PxShift::Sraw, Px::Packsswb, 8) } else { (PxShift::Slld, PxShift::Srad, Px::Packssdw, 16) };
                a.movdqu_load(0, q(Role::Qs0)); a.movdqu_load(1, q(Role::Qs1)); a.movdqa(2, 0); a.movdqa(3, 1);
                for x in [0, 1] { a.px_shift(left, x, n); }
                for x in 0..4 { a.px_shift(right, x, n); }
                a.px(pack, 0, 1); a.px(pack, 2, 3); a.movdqu_store(q(Role::Qs0), 0); a.movdqu_store(q(Role::Qs1), 2);
            }
            Kind::ZeroQ => { a.px(Px::Xor, 0, 0); a.movdqu_store(q(Role::Qa), 0); }
            Kind::MvQr => { a.movdqu_load(0, q(if o.has(Role::Qs) { Role::Qs } else { Role::Qx })); a.movdqu_store(q(if o.has(Role::Qu) { Role::Qu } else { Role::Qa }), 0); }
            Kind::Andq | Kind::Orq | Kind::Xorq => {
                a.movdqu_load(0, q(Role::Qx)); a.movdqu_load(1, q(Role::Qy));
                a.px(match p.kind { Kind::Andq => Px::And, Kind::Orq => Px::Or, _ => Px::Xor }, 0, 1); a.movdqu_store(q(Role::Qa), 0);
            }
            _ => unreachable!("not in `known`"),
        }
        if let Some((store, _, mode)) = access {
            if store { self.bump_version(4); }
            let a = &mut self.a;
            if mode != Mode::None {
                ld_ar(a, RAX, base);
                match mode {
                    Mode::Ip => add_imm(a, RAX, o.get(Role::Imm) as u32),
                    Mode::Xp => { ld_ar(a, RCX, o.get(Role::Ad) as u8); a.add(RAX, RCX); }
                    _ => add_imm(a, RAX, 16),
                }
                st_ar(a, base, RAX);
            }
        }
        true
    }
    /// A coprocessor instruction (single-precision FPU, PIE's FR pairs), emitted inline. False, with
    /// nothing emitted, for what the interpreter keeps. `slow` leads to `exec_stub`; it is taken
    /// before anything changes: coprocessor disabled, memory the TLB cannot reach, a NaN result.
    fn coprocessor(&mut self, i: &Insn, fast: bool, fma: bool, slow: Label) -> bool {
        use crate::pie::{extract, Kind, Mode, Role, OPS};
        use Op::*;
        let (r, s, t, imm) = (i.r, i.s, i.t, i.imm as u32);
        // FR numbers and address of a memory access: (store, registers, base AR, index, step)
        enum Step { None, Imm(u32), Reg(u8) }
        let access = match i.op {
            Lsi | Ssi => Some((i.op == Ssi, vec![t], s, Step::Imm(imm), Step::None)),
            Lsx | Ssx => Some((i.op == Ssx, vec![r], s, Step::Reg(t), Step::None)),
            Lsip | Ssip => Some((i.op == Ssip, vec![t], s, Step::None, Step::Imm(imm))),
            Lsxp | Ssxp => Some((i.op == Ssxp, vec![r], s, Step::None, Step::Reg(t))),
            Pie => {
                let p = &OPS[i.imm as usize];
                let (store, n, mode, roles) = match p.kind {
                    Kind::Ldf { n, mode } => (false, n, mode, [Role::Fu0, Role::Fu1, Role::Fu2, Role::Fu3]),
                    Kind::Stf { n, mode } => (true, n, mode, [Role::Fv0, Role::Fv1, Role::Fv2, Role::Fv3]),
                    _ => return self.vector(i, fast, slow),
                };
                let o = extract(i.raw, p);
                let step = match mode { Mode::Ip => Step::Imm(o.get(Role::Imm) as u32), Mode::Xp => Step::Reg(o.get(Role::Ad) as u8), _ => return false };
                Some((store, roles[..n as usize].iter().map(|&role| o.get(role) as u8).collect(), o.get(Role::As) as u8, Step::None, step))
            }
            _ => None,
        };
        let cp = if i.op == Pie { 1 << 3 } else { 1 };
        if let Some((store, regs, base, index, step)) = access {
            if !fast { return false; }
            let size = 4 * regs.len() as u32;
            self.a.test_mi8(mem(CPU, OFF_CPENABLE), cp); self.a.jcc(Cond::E, slow);
            ld_ar(&mut self.a, RSI, base);
            match index { Step::Imm(v) => add_imm(&mut self.a, RSI, v), Step::Reg(n) => { ld_ar(&mut self.a, RAX, n); self.a.add(RSI, RAX); } Step::None => {} }
            if size > 4 { self.a.alu_ri(Alu::And, RSI, !(size - 1)); }
            self.tlb_probe(size, slow);
            if store { self.store_check(size, slow); }
            for (k, &f) in regs.iter().enumerate() {
                let m = mem_idx(R8, R9, 0, 4 * k as i32);
                if store { self.a.load(RDX, fr(f)); self.a.store(m, RDX); } else { self.a.load(RDX, m); self.a.store(fr(f), RDX); }
            }
            if store { self.bump_version(regs.len() as u32); }
            let a = &mut self.a;
            match step {
                Step::Imm(v) => { ld_ar(a, RAX, base); add_imm(a, RAX, v); st_ar(a, base, RAX); }
                Step::Reg(n) => { ld_ar(a, RAX, base); ld_ar(a, RCX, n); a.add(RAX, RCX); st_ar(a, base, RAX); }
                Step::None => {}
            }
            return true;
        }
        let known = matches!(i.op, AddS | SubS | MulS | MkdadjS | FloatS | MovS | AddexpmS | AbsS | NegS | Rfr | Wfr | ConstS
            | Div0S | Nexp01S | Sqrt0S | AddexpS | DivnS | UnS | OeqS | UeqS | OltS | UltS | OleS | UleS | MovfS | MovtS)
            || fma && matches!(i.op, MaddS | MaddnS | MsubS);
        if !known { return false; }
        self.a.test_mi8(mem(CPU, OFF_CPENABLE), cp); self.a.jcc(Cond::E, slow);
        let a = &mut self.a;
        match i.op {
            AddS | SubS | MulS => { a.movss_load(0, fr(s)); a.ss(match i.op { AddS => Ss::Add, SubS => Ss::Sub, _ => Ss::Mul }, 0, fr(t)); self.st_fr(r, slow); }
            MkdadjS => { a.movss_load(0, fr(s)); a.ss(Ss::Div, 0, fr(r)); self.st_fr(r, slow); }
            // one rounding, as `mul_add`
            MaddS | MaddnS | MsubS => { a.movss_load(0, fr(r)); a.movss_load(1, fr(s)); a.vfma231ss(i.op == MsubS, 0, 1, fr(t)); self.st_fr(r, slow); }
            FloatS => {
                ld_ar(a, RAX, s); a.xorps(0, 0); a.cvtsi2ss(0, RAX);
                // dividing by 2^imm (imm < 16) is exact, and so is multiplying by its inverse
                if imm != 0 { a.mov_ri(RCX, (1.0 / (1u32 << imm) as f32).to_bits()); a.movd(1, RCX); a.mulss(0, 1); }
                a.movss_store(fr(r), 0);
            }
            MovS | AddexpmS => { a.load(RAX, fr(s)); a.store(fr(r), RAX); }
            AbsS => { a.load(RAX, fr(s)); a.alu_ri(Alu::And, RAX, 0x7fff_ffff); a.store(fr(r), RAX); }
            NegS => { a.load(RAX, fr(s)); a.alu_ri(Alu::Xor, RAX, 0x8000_0000); a.store(fr(r), RAX); }
            Rfr => { a.load(RAX, fr(s)); st_ar(a, r, RAX); }
            Wfr => { ld_ar(a, RAX, s); a.store(fr(r), RAX); }
            ConstS => { let v: f32 = match imm { 1 => 1.0, 2 => 2.0, 3 => 0.5, _ => 0.0 }; a.store_imm(fr(r), v.to_bits()); }
            UnS | OeqS | UeqS | OltS | UltS | OleS | UleS => {
                // ucomiss leaves CF = ZF = PF = 1 for unordered operands, so the ordered less-thans
                // compare t with s ("above" needs CF clear) and the unordered ones s with t
                let (x, y) = if matches!(i.op, OltS | OleS) { (t, s) } else { (s, t) };
                a.movss_load(0, fr(x)); a.ucomiss_m(0, fr(y));
                a.setcc(match i.op { UnS => Cond::P, OltS => Cond::A, OleS => Cond::Ae, UltS => Cond::B, UleS => Cond::Be, _ => Cond::E }, RAX);
                if i.op == OeqS { a.setcc(Cond::Np, RCX); a.alu(Alu::And, RAX, RCX); }
                a.movzx8(RAX, RAX); a.shift(Sh::Shl, RAX, r as u32);
                a.load(RCX, mem(CPU, OFF_BR)); a.alu_ri(Alu::And, RCX, !(1 << r)); a.alu(Alu::Or, RCX, RAX); a.store(mem(CPU, OFF_BR), RCX);
            }
            MovfS | MovtS => {
                let skip = a.label();
                a.load(RAX, mem(CPU, OFF_BR)); a.test_ri(RAX, 1 << t); a.jcc(if i.op == MovfS { Cond::Ne } else { Cond::E }, skip);
                a.load(RCX, fr(s)); a.store(fr(r), RCX); a.bind(skip);
            }
            _ => {}                                  // Div0S, Nexp01S, Sqrt0S, AddexpS, DivnS: no effect in `exec_insn` either
        }
        true
    }
    fn reload_after_helper(&mut self) { self.a.load(WB4, mem(CPU, OFF_WB)); self.a.shift(Sh::Shl, WB4, 2); }
    /// After an interpreter call: leave on a trap, on a pc other than `next` or on a bus break.
    fn after_exec(&mut self, next: u32) {
        let (tr, el) = (self.exit_trap, self.exit_left);
        self.a.test_ri(RAX, 1); self.a.jcc(Cond::Ne, tr);
        self.a.mov(FLAG, RAX); self.a.shift(Sh::Shr, FLAG, 1);
        self.reload_after_helper();
        self.a.alu_mi(Alu::Cmp, mem(CPU, OFF_PC), next); self.a.jcc(Cond::Ne, el);
        self.a.test(FLAG, FLAG); self.a.jcc(Cond::Ne, el);
    }
}

/// Compile one block. Fills `insns[i].off` with each instruction's byte offset from the body
/// start (the entry-point argument of `run`) and returns the code's offset in the cache.
pub fn compile(cc: &mut CodeCache, insns: &mut [BlockInsn], pc0: u32, fast: bool) -> Option<u32> {
    if cc.remaining() < MAX_BLOCK_CODE { return None; }
    let mut a = Asm::new();
    let (exit, exit_trap, exit_trap_pre, exit_left) = (a.label(), a.label(), a.label(), a.label());
    let body = a.label();
    // prologue: (cpu, bus, helpers, budget, entry, tlb) in rdi, rsi, rdx, ecx, r8d, r9; page versions on the stack
    for r in [RBX, RBP, R12, R13, R14, R15] { a.push(r); }
    a.alu_ri_q(Alu::Sub, RSP, FRAME);
    a.mov_q(CPU, RDI); a.mov_q(BUS, RSI); a.mov_q(HELP, RDX); a.mov(LEFT, RCX); a.store(mem(RSP, BUDGET_SLOT), RCX);
    a.mov_q(TLB, R9);
    a.load(WB4, mem(CPU, OFF_WB)); a.shift(Sh::Shl, WB4, 2);
    a.mov(R8, R8);                                   // zero-extend the entry offset
    a.lea_rip(RAX, body); a.alu_q(Alu::Add, RAX, R8); a.jmp_r(RAX);
    a.bind(body);
    let body_at = a.here();
    let (cut_ecx, left_ecx, loop_shared) = (a.label(), a.label(), a.label());
    let mut g = Gen { a, exit_trap, exit_trap_pre, exit_left, cut_ecx, left_ecx, loop_shared, stubs: Vec::new() };
    let fma = std::arch::is_x86_feature_detected!("fma");
    // windows already verified free within this block (reset when a helper or ENTRY may have rotated them)
    let mut checked_w: u32 = 0;

    let (mut pc, last_ix) = (pc0, insns.len().saturating_sub(1));
    for (ix, block_insn) in insns.iter_mut().enumerate() {
        let i = block_insn.insn;
        let max_ar = block_insn.max_ar;
        let next = pc.wrapping_add(i.len as u32);
        block_insn.off = (g.a.here() - body_at) as u32;
        // budget: cut before this instruction if none left
        let cut = g.cut_stub(pc);
        g.a.test(LEFT, LEFT); g.a.jcc(Cond::E, cut);
        // window overflow pre-check (exact decision in the helper); between two instructions of a
        // block only a helper or ENTRY, which rotates the window inline, can change windowstart or
        // windowbase, and both reset checked_w, so each frame count is verified once
        if max_ar >= 4 && (max_ar / 4) as u32 > checked_w {
            let w = (max_ar / 4) as u32;
            checked_w = w;
            let ovf = g.a.label(); let back = g.a.label();
            g.a.load(RAX, mem(CPU, OFF_WS)); g.a.mov(RCX, RAX); g.a.shift(Sh::Shl, RCX, 16); g.a.alu(Alu::Or, RAX, RCX);
            g.a.lea(RCX, mem(WB4, 4)); g.a.shift(Sh::Shr, RCX, 2);
            g.a.shift_cl(Sh::Shr, RAX); g.a.test_ri(RAX, (1 << w) - 1); g.a.jcc(Cond::Ne, ovf);
            g.a.bind(back);
            let (tp, mar) = (g.exit_trap_pre, max_ar as u32);
            g.stubs.push(Box::new(move |a: &mut Asm| {
                a.bind(ovf); a.mov_q(RDI, CPU); a.mov_ri(RSI, mar); a.mov_ri(RDX, pc);
                a.call_m(mem(HELP, H_OVERFLOW as i32)); a.test(RAX, RAX); a.jcc(Cond::Ne, tp); a.jmp(back);
            }));
        }
        g.a.alu_ri(Alu::Sub, LEFT, 1);

        // the instruction; `flag` = r10d holds "bus wants the block to end", if set
        let (r, s, t, imm, imm2) = (i.r, i.s, i.t, i.imm, i.imm2);
        let immu = imm as u32;
        let mut flag = false;
        let mut resume = None;                // where an `exec_stub` rejoins, behind the loop back-edge
        let mut fell_through = true;          // false for unconditional transfers and fallback (they handle pc themselves)
        let insn_ptr = (&raw const *block_insn) as u64;
        let a = &mut g.a;
        use Op::*;
        match i.op {
            Nop | NopN | Isync | Rsync | Esync | Dsync | Excw | Memw | Extw
            | Dpfr | Dpfw | Dpfro | Dpfwo | Dhwb | Dhwbi | Dhi | Dii | Ipf | Ihi | Iii | Ipfl | Ihu | Iiu | Dpfl | Dhu | Diu => {}
            Movi => { ar_idx(a, t); a.store_imm(ar_slot(), immu); }
            MoviN => { ar_idx(a, s); a.store_imm(ar_slot(), immu); }
            Mov | MovN => { ld_ar(a, RAX, s); st_ar(a, t, RAX); }
            Add | AddN => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.add(RAX, RCX); st_ar(a, r, RAX); }
            Sub => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.sub(RAX, RCX); st_ar(a, r, RAX); }
            Addi | Addmi => { ld_ar(a, RAX, s); add_imm(a, RAX, immu); st_ar(a, t, RAX); }
            AddiN => { ld_ar(a, RAX, s); add_imm(a, RAX, immu); st_ar(a, r, RAX); }
            Addx2 | Addx4 | Addx8 => { let sh = match i.op { Addx2 => 1, Addx4 => 2, _ => 3 }; ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.shift(Sh::Shl, RAX, sh); a.add(RAX, RCX); st_ar(a, r, RAX); }
            Subx2 | Subx4 | Subx8 => { let sh = match i.op { Subx2 => 1, Subx4 => 2, _ => 3 }; ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.shift(Sh::Shl, RAX, sh); a.sub(RAX, RCX); st_ar(a, r, RAX); }
            And => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.alu(Alu::And, RAX, RCX); st_ar(a, r, RAX); }
            Or => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.alu(Alu::Or, RAX, RCX); st_ar(a, r, RAX); }
            Xor => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.alu(Alu::Xor, RAX, RCX); st_ar(a, r, RAX); }
            Neg => { ld_ar(a, RAX, t); a.neg(RAX); st_ar(a, r, RAX); }
            // i32::MIN stays i32::MIN, as AArch64's cneg leaves it
            Abs => { ld_ar(a, RAX, t); a.mov(RCX, RAX); a.neg(RCX); a.test(RAX, RAX); a.cmov(Cond::S, RAX, RCX); st_ar(a, r, RAX); }
            Extui => {
                ld_ar(a, RAX, t);
                let (sh, w) = (immu & 31, imm2 as u32);
                a.shift(Sh::Shr, RAX, sh);
                if w < 32 && sh + w <= 32 { a.alu_ri(Alu::And, RAX, ((1u64 << w) - 1) as u32); }
                st_ar(a, r, RAX);
            }
            Sext => { ld_ar(a, RAX, s); let w = immu + 1; if w < 32 { a.shift(Sh::Shl, RAX, 32 - w); a.shift(Sh::Sar, RAX, 32 - w); } st_ar(a, r, RAX); }
            Slli => { ld_ar(a, RAX, s); a.shift(Sh::Shl, RAX, immu & 31); st_ar(a, r, RAX); }
            Srai => { ld_ar(a, RAX, t); a.shift(Sh::Sar, RAX, immu & 31); st_ar(a, r, RAX); }
            Srli => { ld_ar(a, RAX, t); a.shift(Sh::Shr, RAX, immu & 31); st_ar(a, r, RAX); }
            Ssr => { ld_ar(a, RAX, s); a.alu_ri(Alu::And, RAX, 31); a.store(mem(CPU, OFF_SAR), RAX); }
            Ssl => { ld_ar(a, RAX, s); a.alu_ri(Alu::And, RAX, 31); a.mov_ri(RCX, 32); a.sub(RCX, RAX); a.store(mem(CPU, OFF_SAR), RCX); }
            Ssa8l => { ld_ar(a, RAX, s); a.alu_ri(Alu::And, RAX, 3); a.shift(Sh::Shl, RAX, 3); a.store(mem(CPU, OFF_SAR), RAX); }
            Ssa8b => { ld_ar(a, RAX, s); a.alu_ri(Alu::And, RAX, 3); a.shift(Sh::Shl, RAX, 3); a.mov_ri(RCX, 32); a.sub(RCX, RAX); a.store(mem(CPU, OFF_SAR), RCX); }
            Ssai => { a.store_imm(mem(CPU, OFF_SAR), immu & 31); }
            // Variable shifts as AArch64 computes them: the amount masked to 5 bits by the shift
            // itself (lslv/lsrv/asrv and shl/shr/sar agree), the out-of-range case selected after.
            Sll => { ld_ar(a, RAX, s); a.load(RDX, mem(CPU, OFF_SAR)); a.mov_ri(RCX, 32); a.sub(RCX, RDX); a.alu_ri(Alu::And, RCX, 63); a.shift_cl(Sh::Shl, RAX); a.alu(Alu::Xor, RDX, RDX); a.alu_ri(Alu::Cmp, RCX, 32); a.cmov(Cond::Ae, RAX, RDX); st_ar(a, r, RAX); }
            Srl => { ld_ar(a, RAX, t); a.load(RCX, mem(CPU, OFF_SAR)); a.shift_cl(Sh::Shr, RAX); a.alu(Alu::Xor, RDX, RDX); a.alu_ri(Alu::Cmp, RCX, 32); a.cmov(Cond::Ae, RAX, RDX); st_ar(a, r, RAX); }
            Sra => { ld_ar(a, RAX, t); a.mov(RDX, RAX); a.shift(Sh::Sar, RDX, 31); a.load(RCX, mem(CPU, OFF_SAR)); a.shift_cl(Sh::Sar, RAX); a.alu_ri(Alu::Cmp, RCX, 32); a.cmov(Cond::Ae, RAX, RDX); st_ar(a, r, RAX); }
            Src => { ld_ar(a, RAX, s); ld_ar(a, RDX, t); a.load(RCX, mem(CPU, OFF_SAR)); a.alu_ri(Alu::And, RCX, 63); a.shift_q(Sh::Shl, RAX, 32); a.alu_q(Alu::Or, RAX, RDX); a.shift_cl_q(Sh::Shr, RAX); st_ar(a, r, RAX); }
            // bsr leaves ZF set and its destination undefined for 0: select -1, so 31 - it is 32
            Nsau => { ld_ar(a, RAX, s); a.mov_ri(RDX, u32::MAX); a.bsr(RAX, RAX); a.cmov(Cond::E, RAX, RDX); a.mov_ri(RCX, 31); a.sub(RCX, RAX); st_ar(a, t, RCX); }
            Min | Max | Minu | Maxu => {
                // keep s when the condition holds, as csel does
                let c = match i.op { Min => Cond::L, Max => Cond::G, Minu => Cond::B, _ => Cond::A };
                ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.cmp(RAX, RCX); a.cmov(c.invert(), RAX, RCX); st_ar(a, r, RAX);
            }
            Moveqz | Movnez | Movltz | Movgez => {
                let skip = a.label();
                ld_ar(a, RAX, t); a.test(RAX, RAX);
                a.jcc(match i.op { Moveqz => Cond::Ne, Movnez => Cond::E, Movltz => Cond::Ns, _ => Cond::S }, skip);
                ld_ar(a, RCX, s); st_ar(a, r, RCX); a.bind(skip);
            }
            Movf | Movt => {
                let skip = a.label();
                a.load(RAX, mem(CPU, OFF_BR)); a.test_ri(RAX, 1 << t);
                a.jcc(if i.op == Movf { Cond::Ne } else { Cond::E }, skip);
                ld_ar(a, RCX, s); st_ar(a, r, RCX); a.bind(skip);
            }
            Mull => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.imul(RAX, RCX); st_ar(a, r, RAX); }
            // 32-bit loads zero-extend: the 64-bit product of the zero- or sign-extended operands
            Muluh => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.imul_q(RAX, RCX); a.shift_q(Sh::Shr, RAX, 32); st_ar(a, r, RAX); }
            Mulsh => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.movsxd(RAX, RAX); a.movsxd(RCX, RCX); a.imul_q(RAX, RCX); a.shift_q(Sh::Shr, RAX, 32); st_ar(a, r, RAX); }
            Mul16u => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.movzx16(RAX, RAX); a.movzx16(RCX, RCX); a.imul(RAX, RCX); st_ar(a, r, RAX); }
            Mul16s => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.movsx16(RAX, RAX); a.movsx16(RCX, RCX); a.imul(RAX, RCX); st_ar(a, r, RAX); }
            // A zero divisor takes the interpreter, which raises IntegerDivideByZero. idiv faults
            // on i32::MIN / -1, so a divisor of -1 is answered without it: the quotient is the
            // wrapping negation and the remainder 0, what wrapping_div / wrapping_rem give.
            Quou | Quos | Remu | Rems => {
                let (slow, store) = (a.label(), a.label());
                ld_ar(a, RAX, s); ld_ar(a, RCX, t);
                a.test(RCX, RCX); a.jcc(Cond::E, slow);
                let res = if matches!(i.op, Quou | Quos) { RAX } else { RDX };
                if matches!(i.op, Quou | Remu) { a.alu(Alu::Xor, RDX, RDX); a.div(RCX); }
                else {
                    let divide = a.label();
                    a.alu_ri(Alu::Cmp, RCX, u32::MAX); a.jcc(Cond::Ne, divide);
                    if i.op == Quos { a.neg(RAX); } else { a.alu(Alu::Xor, RDX, RDX); }
                    a.jmp(store);
                    a.bind(divide); a.cdq(); a.idiv(RCX);
                }
                a.bind(store);
                st_ar(a, r, res);
                let (tr, el) = (g.exit_trap, g.exit_left);
                g.stubs.push(Box::new(move |a: &mut Asm| {
                    a.bind(slow);
                    call_exec(a, insn_ptr, pc, H_EXEC);
                    a.test_ri(RAX, 1); a.jcc(Cond::Ne, tr);
                    a.jmp(el);                                // cpu.pc is the interpreter's
                }));
            }
            Salt | Saltu => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.cmp(RAX, RCX); a.setcc(if i.op == Salt { Cond::L } else { Cond::B }, RAX); a.movzx8(RAX, RAX); st_ar(a, r, RAX); }

            // ---- loads and stores through the bus helpers
            L8ui | L16ui | L16si | L32i | L32iN | L32ai | L32e | L32r => {
                let (h, size) = match i.op { L8ui => (H_READ8, 1), L16ui | L16si => (H_READ16, 2), _ => (H_READ32, 4) };
                // address in esi (kept intact for the slow path)
                if i.op == L32r { a.mov_ri(RSI, immu); } else { ld_ar(a, RSI, s); add_imm(a, RSI, immu); }
                let (slow, done) = (a.label(), a.label());
                if fast {
                    g.tlb_probe(size, slow);                                   // r8 = entry base, r9d = offset
                    let a = &mut g.a;
                    let m = mem_idx(R8, R9, 0, 0);
                    match i.op { L8ui => a.load_u8(RAX, m), L16ui => a.load_u16(RAX, m), L16si => a.load_s16(RAX, m), _ => a.load(RAX, m) }
                    st_ar(a, t, RAX);
                    a.alu(Alu::Xor, FLAG, FLAG);
                    a.jmp(done);
                } else { a.jmp(slow); }
                flag = true;
                let (tr, op) = (g.exit_trap, i.op);
                g.stubs.push(Box::new(move |a: &mut Asm| {
                    a.bind(slow);
                    a.mov_q(RDI, BUS); a.mov_ri(RDX, pc);
                    a.call_m(mem(HELP, h as i32));
                    // rax: value in the low word, bit 32 = fault, bit 33 = the bus wants the block to end
                    let fault = a.label();
                    a.mov_q(RCX, RAX); a.shift_q(Sh::Shr, RCX, 32); a.test_ri(RCX, 1); a.jcc(Cond::Ne, fault);
                    a.mov(FLAG, RCX); a.shift(Sh::Shr, FLAG, 1);
                    if op == Op::L16si { a.movsx16(RAX, RAX); }
                    st_ar(a, t, RAX);
                    a.jmp(done);
                    a.bind(fault);                                          // recompute the address: nothing changed
                    a.mov_q(RDI, CPU); a.mov_ri(RSI, exc::LOAD_PROHIBITED);
                    if op == Op::L32r { a.mov_ri(RDX, immu); } else { ld_ar(a, RDX, s); add_imm(a, RDX, immu); }
                    a.mov_ri(RCX, pc);
                    a.mov_q(R8, BUS);
                    a.call_m(mem(HELP, H_RAISE_MEM as i32)); a.jmp(tr);
                }));
                g.a.bind(done);
            }
            S8i | S16i | S32i | S32iN | S32ri | S32e => {
                let (h, size) = match i.op { S8i => (H_WRITE8, 1), S16i => (H_WRITE16, 2), _ => (H_WRITE32, 4) };
                ld_ar(a, RSI, s); add_imm(a, RSI, immu);                    // esi = address, edx = value
                ld_ar(a, RDX, t);
                let (slow, done) = (a.label(), a.label());
                if fast {
                    g.tlb_probe(size, slow);                                   // r8 = entry base, r9d = offset, rax = entry
                    g.store_check(size, slow);
                    let m = mem_idx(R8, R9, 0, 0);
                    match i.op { S8i => g.a.store8(m, RDX), S16i => g.a.store16(m, RDX), _ => g.a.store(m, RDX) }
                    g.bump_version(1);
                    let a = &mut g.a;
                    a.alu(Alu::Xor, FLAG, FLAG);
                    a.jmp(done);
                } else { a.jmp(slow); }
                flag = true;
                let tr = g.exit_trap;
                g.stubs.push(Box::new(move |a: &mut Asm| {
                    a.bind(slow);
                    a.mov_q(RDI, BUS); a.mov_ri(RCX, pc);
                    a.call_m(mem(HELP, h as i32));
                    // eax: bit 0 = fault, bit 1 = block must end
                    let fault = a.label();
                    a.test_ri(RAX, 1); a.jcc(Cond::Ne, fault);
                    a.mov(FLAG, RAX); a.shift(Sh::Shr, FLAG, 1);
                    a.jmp(done);
                    a.bind(fault);
                    a.mov_q(RDI, CPU); a.mov_ri(RSI, exc::STORE_PROHIBITED);
                    ld_ar(a, RDX, s); add_imm(a, RDX, immu);
                    a.mov_ri(RCX, pc);
                    a.mov_q(R8, BUS);
                    a.call_m(mem(HELP, H_RAISE_MEM as i32)); a.jmp(tr);
                }));
                g.a.bind(done);
            }

            // ---- control transfers
            J => { let tk = g.left_stub(immu); g.a.jmp(tk); fell_through = false; }
            Jx | Ret | RetN => { ld_ar(a, RCX, if i.op == Jx { s } else { 0 }); a.jmp(g.left_ecx); fell_through = false; }
            Call0 | Callx0 => {
                if i.op == Call0 { a.mov_ri(RCX, immu); } else { ld_ar(a, RCX, s); }
                ar_idx(a, 0); a.store_imm(ar_slot(), next); a.jmp(g.left_ecx); fell_through = false;
            }
            Call4 | Call8 | Call12 | Callx4 | Callx8 | Callx12 => {
                let n = match i.op { Call4 | Callx4 => 1u32, Call8 | Callx8 => 2, _ => 3 };
                let slow = a.label();
                a.load(RAX, mem(CPU, OFF_PS)); a.test_ri(RAX, ps::WOE); a.jcc(Cond::E, slow);
                if matches!(i.op, Callx4 | Callx8 | Callx12) { ld_ar(a, RCX, s); } else { a.mov_ri(RCX, immu); }
                a.alu_ri(Alu::And, RAX, !ps::CALLINC_MASK); a.alu_ri(Alu::Or, RAX, n << ps::CALLINC_SHIFT); a.store(mem(CPU, OFF_PS), RAX);
                ar_idx(a, (n * 4) as u8); a.store_imm(ar_slot(), n << 30 | next & 0x3fff_ffff);
                a.jmp(g.left_ecx);
                let resume = g.exit_left;                 // only a trap comes back from there
                g.exec_stub(slow, resume, insn_ptr, pc, next, H_EXEC);
                fell_through = false;
            }
            Entry if s <= 3 => {
                let (slow, res) = (a.label(), a.label());
                a.load(RAX, mem(CPU, OFF_PS)); a.test_ri(RAX, ps::WOE); a.jcc(Cond::E, slow);
                ld_ar(a, RDX, s); add_imm(a, RDX, immu.wrapping_neg());
                a.alu_ri(Alu::And, RAX, ps::CALLINC_MASK); a.shift(Sh::Shr, RAX, ps::CALLINC_SHIFT);
                a.load(RCX, mem(CPU, OFF_WB)); a.add(RCX, RAX); a.alu_ri(Alu::And, RCX, 15); a.store(mem(CPU, OFF_WB), RCX);
                a.mov(WB4, RCX); a.shift(Sh::Shl, WB4, 2);
                a.mov_ri(RAX, 1); a.shift_cl(Sh::Shl, RAX); a.load(RCX, mem(CPU, OFF_WS)); a.alu(Alu::Or, RAX, RCX); a.store(mem(CPU, OFF_WS), RAX);
                st_ar(a, s, RDX);
                checked_w = 0;
                resume = Some(res);
                g.exec_stub(slow, res, insn_ptr, pc, next, H_EXEC);
            }
            Loop | Loopnez | Loopgtz => {
                ld_ar(a, RAX, s); a.lea(RCX, mem(RAX, -1)); a.store(mem(CPU, OFF_LCOUNT), RCX);
                a.store_imm(mem(CPU, OFF_LBEG), next); a.store_imm(mem(CPU, OFF_LEND), immu);
                if i.op != Loop {
                    let skip = g.left_stub(immu);
                    g.a.test(RAX, RAX); g.a.jcc(if i.op == Loopnez { Cond::E } else { Cond::Le }, skip);
                }
            }
            Beqz | BeqzN | Bnez | BnezN | Bltz | Bgez | Beqi | Bnei | Blti | Bgei | Bltui | Bgeui
            | Bnone | Bany | Ball | Bnall | Beq | Bne | Blt | Bge | Bltu | Bgeu | Bbc | Bbs | Bbci | Bbsi | Bf | Bt => {
                let tk = g.left_stub(immu);
                let a = &mut g.a;
                match i.op {
                    Beqz | BeqzN => { ld_ar(a, RAX, s); a.test(RAX, RAX); a.jcc(Cond::E, tk); }
                    Bnez | BnezN => { ld_ar(a, RAX, s); a.test(RAX, RAX); a.jcc(Cond::Ne, tk); }
                    Bltz => { ld_ar(a, RAX, s); a.test(RAX, RAX); a.jcc(Cond::S, tk); }
                    Bgez => { ld_ar(a, RAX, s); a.test(RAX, RAX); a.jcc(Cond::Ns, tk); }
                    Beqi | Bnei | Blti | Bgei | Bltui | Bgeui => {
                        let c = match i.op { Beqi => Cond::E, Bnei => Cond::Ne, Blti => Cond::L, Bgei => Cond::Ge, Bltui => Cond::B, _ => Cond::Ae };
                        ld_ar(a, RAX, s); a.alu_ri(Alu::Cmp, RAX, imm2 as u32); a.jcc(c, tk);
                    }
                    Bnone | Bany => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.test(RAX, RCX); a.jcc(if i.op == Bnone { Cond::E } else { Cond::Ne }, tk); }
                    // t & !s: zero when every bit of t is set in s
                    Ball | Bnall => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.not(RAX); a.alu(Alu::And, RAX, RCX); a.jcc(if i.op == Ball { Cond::E } else { Cond::Ne }, tk); }
                    Beq | Bne | Blt | Bge | Bltu | Bgeu => {
                        let c = match i.op { Beq => Cond::E, Bne => Cond::Ne, Blt => Cond::L, Bge => Cond::Ge, Bltu => Cond::B, _ => Cond::Ae };
                        ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.cmp(RAX, RCX); a.jcc(c, tk);
                    }
                    // bt takes the bit number mod 32, as the instruction does
                    Bbc | Bbs => { ld_ar(a, RAX, s); ld_ar(a, RCX, t); a.bt(RAX, RCX); a.jcc(if i.op == Bbc { Cond::Ae } else { Cond::B }, tk); }
                    Bbci | Bbsi => { ld_ar(a, RAX, s); a.test_ri(RAX, 1 << (imm2 as u32 & 31)); a.jcc(if i.op == Bbci { Cond::E } else { Cond::Ne }, tk); }
                    _ => { a.load(RAX, mem(CPU, OFF_BR)); a.test_ri(RAX, 1 << (s as u32 & 31)); a.jcc(if i.op == Bf { Cond::E } else { Cond::Ne }, tk); }
                }
            }

            // The hit path rotates the window but leaves WB4 stale (no reload_after_helper): only
            // the fall-off tail may follow `done`, because RETW ends the decoded block
            // (block::ends_block). tests/jit_retw.rs fails if it stops doing so.
            Retw | RetwN => {
                debug_assert!(ix == last_ix, "windowed returns must terminate the block");
                let (slow, done) = (a.label(), a.label());
                a.load(RAX, mem(CPU, OFF_PS)); a.test_ri(RAX, crate::state::ps::WOE); a.jcc(Cond::E, slow);
                ld_ar(a, RCX, 0); a.mov(RDX, RCX); a.shift(Sh::Shr, RDX, 30); a.test(RDX, RDX); a.jcc(Cond::E, slow);
                a.load(RSI, mem(CPU, OFF_WB)); a.mov(RDI, RSI); a.sub(RDI, RDX); a.alu_ri(Alu::And, RDI, 15);
                a.load(R8, mem(CPU, OFF_WS)); a.bt(R8, RDI); a.jcc(Cond::Ae, slow);
                a.btr(R8, RSI); a.store(mem(CPU, OFF_WS), R8);
                a.store(mem(CPU, OFF_WB), RDI);
                a.alu_ri(Alu::And, RAX, !crate::state::ps::CALLINC_MASK);
                a.mov(R9, RDX); a.shift(Sh::Shl, R9, crate::state::ps::CALLINC_SHIFT); a.alu(Alu::Or, RAX, R9); a.store(mem(CPU, OFF_PS), RAX);
                a.alu_ri(Alu::And, RCX, 0x3fff_ffff); if pc & 0xc000_0000 != 0 { a.alu_ri(Alu::Or, RCX, pc & 0xc000_0000); }
                a.store(mem(CPU, OFF_PC), RCX); a.alu_ri(Alu::Cmp, RCX, next); a.jcc(Cond::Ne, g.exit_left);
                a.jmp(done);
                a.bind(slow);
                call_exec(a, insn_ptr, pc, H_EXEC);
                g.after_exec(next);
                g.a.bind(done); fell_through = false; checked_w = 0;
            }

            // ---- the rest: coprocessor instructions the emitter knows, else the interpreter
            _ => 'done: {
                let (slow, res) = (a.label(), a.label());
                let helper = exec_helper(&i);
                if g.coprocessor(&i, fast, fma, slow) {
                    resume = Some(res);
                    g.exec_stub(slow, res, insn_ptr, pc, next, helper);
                    break 'done;
                }
                let a = &mut g.a;
                call_exec(a, insn_ptr, pc, helper);
                g.after_exec(next);
                fell_through = false;
                checked_w = 0;
            }
        }

        // zero-overhead loop back-edge on fall-through (out of line: next is rarely lend), then
        // the bus's request to stop
        if fell_through {
            let (chk, cont, ls) = (g.a.label(), g.a.label(), g.loop_shared);
            g.a.alu_mi(Alu::Cmp, mem(CPU, OFF_LEND), next); g.a.jcc(Cond::E, chk);
            g.a.bind(cont);
            g.stubs.push(Box::new(move |a: &mut Asm| {
                a.bind(chk); a.alu_mi(Alu::Cmp, mem(CPU, OFF_LCOUNT), 0); a.jcc(Cond::Ne, ls); a.jmp(cont);
            }));
            if flag { let nx = g.left_stub(next); g.a.test(FLAG, FLAG); g.a.jcc(Cond::Ne, nx); }
        }
        if let Some(res) = resume { g.a.bind(res); }
        pc = next;
    }
    // fell off the end of the block
    let a = &mut g.a;
    a.store_imm(mem(CPU, OFF_PC), pc); a.mov_ri(RAX, EXIT_END); a.jmp(exit);

    // shared exits
    a.bind(exit_trap); a.mov_ri(RAX, EXIT_TRAP); a.jmp(exit);
    a.bind(exit_trap_pre); a.mov_ri(RAX, EXIT_TRAP_PRE); a.jmp(exit);
    a.bind(exit_left); a.mov_ri(RAX, EXIT_LEFT); a.jmp(exit);
    a.bind(loop_shared);                                             // lcount != 0 and next == lend
    a.alu_mi(Alu::Sub, mem(CPU, OFF_LCOUNT), 1);
    a.load(RCX, mem(CPU, OFF_LBEG));
    a.bind(left_ecx); a.store(mem(CPU, OFF_PC), RCX); a.mov_ri(RAX, EXIT_LEFT); a.jmp(exit);
    a.bind(cut_ecx); a.store(mem(CPU, OFF_PC), RCX); a.mov_ri(RAX, EXIT_CUT);
    a.bind(exit);
    a.load(RCX, mem(RSP, BUDGET_SLOT)); a.sub(RCX, LEFT); a.shift(Sh::Shl, RAX, 16); a.alu(Alu::Or, RAX, RCX);
    a.alu_ri_q(Alu::Add, RSP, FRAME);
    for r in [R15, R14, R13, R12, RBP, RBX] { a.pop(r); }
    a.ret();
    for s in std::mem::take(&mut g.stubs) { s(&mut g.a); }
    let code = g.a.finish();
    cc.write(&code)
}
