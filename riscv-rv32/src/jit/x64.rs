//! x86-64 code generation for regions: the AArch64 emitter (`mod a64` in `jit.rs`) construct by
//! construct, with the same exits, helpers and results, so the block interpreter stays the oracle.
//!
//! Register plan (System V callee-saved, kept across helper calls):
//!   rbx = &Cpu, r14 = &Bus, r15 = &Helpers, r12 = &Ctx, r13 = the code versions (`Ctx::pv`),
//!   ebp = budget left at the current block's start.
//! That is all six, one fewer than AArch64 uses: the instructions done before the current block are
//! the initial budget (kept at [rsp + BUDGET]) less ebp, worked out where the region is left.
//! Scratch: rax, rcx, rdx. x1..x31 live in the Cpu; versions, counters and constants are operands
//! in memory or immediates.
use super::*;
use super::host::{H_EXEC, H_LOAD, H_STORE};
use crate::block::may_write;
use emu_core::jit_x64::{mem, mem_idx, Alu, Asm, Cond, Label, Mem, Reg, Sh as Shift, R12, R13, R14, R15, R8, R9, RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP};
use std::mem::offset_of;

const CPU: Reg = RBX;
const BUS: Reg = R14;
const HLP: Reg = R15;
const CTX: Reg = R12;
const PV: Reg = R13;
const REM: Reg = RBP;
const PUSHED: [Reg; 6] = [RBX, RBP, R12, R13, R14, R15];
/// Six pushes and the return address leave rsp 8 mod 16; this frame realigns it for calls. It
/// holds `h_store`'s seventh argument, at [rsp], and the initial budget.
const FRAME: i32 = 24;
const BUDGET: i32 = 8;

const OFF_PC: i32 = offset_of!(Cpu, pc) as i32;

fn x(r: u8) -> Mem { mem(CPU, offset_of!(Cpu, x) as i32 + 4 * r as i32) }
/// (keeps the flags, x0 included)
fn ld(a: &mut Asm, d: Reg, r: u8) { if r == 0 { a.mov_ri(d, 0) } else { a.load(d, x(r)) } }
fn st(a: &mut Asm, s: Reg, r: u8) { if r != 0 { a.store(x(r), s) } }
fn st_imm(a: &mut Asm, v: u32, r: u8) { if r != 0 { a.store_imm(x(r), v) } }
/// `op d, x[r]`
fn alu_x(a: &mut Asm, op: Alu, d: Reg, r: u8) { if r == 0 { a.alu_ri(op, d, 0) } else { a.alu_rm(op, d, x(r)) } }
fn set_pc(a: &mut Asm, v: u32) { a.store_imm(mem(CPU, OFF_PC), v); }
fn set_last(a: &mut Asm, v: u32) { a.store_imm(mem(CTX, offset_of!(Ctx, last_pc) as i32), v); }

fn flush(a: &mut Asm, p: &mut Pending) {
    for (off, d) in [(offset_of!(Cpu, insn_count), p.insns), (offset_of!(Cpu, cycle_count), p.insns), (offset_of!(Cpu, retired_count), p.retired)] {
        if d != 0 { a.alu_mi_q(Alu::Add, mem(CPU, off as i32), d as i32); }
    }
    *p = Pending::default();
}
/// The arguments every helper starts with.
fn helper_args(a: &mut Asm) { a.mov_q(RDI, CPU); a.mov_q(RSI, BUS); a.mov_q(RDX, CTX); }
fn call_helper(a: &mut Asm, off: u32) { a.call_m(mem(HLP, off as i32)); }
/// eax = instructions used before the current block (its high half zero: `END`)
fn done(a: &mut Asm) { a.load(RAX, mem(RSP, BUDGET)); a.sub(RAX, REM); }

/// An early exit after instruction `k` of a block, out of line.
struct Exit { at: Label, k: u32, pc: u32, pend: Pending, why: Why }
#[derive(Clone, Copy)]
enum Why {
    /// after a load: the status in ecx, the value in eax for `rd` unless it trapped
    Load { rd: u8, next: u32 },
    /// after a store: the status in eax
    Store { next: u32 },
    /// after `h_exec`, which set the pc: the status in eax
    Exec,
    /// the block's code moved: `LEAVE`, the pc still to be set unless `h_exec` did
    Stale(Option<u32>),
}

/// Leave the region with END: the pc, the last instruction's pc, the instructions used.
fn leave(a: &mut Asm, pc: u32, last: u32, epilogue: Label) { set_pc(a, pc); set_last(a, last); done(a); a.jmp(epilogue); }

/// Branch to `fail` unless block `b`'s code versions still hold.
fn check_versions(a: &mut Asm, b: &RBlock, fail: Label) {
    let n = if b.vidx[0] == b.vidx[1] { 1 } else { 2 };
    for v in 0..n { a.alu_mi(Alu::Cmp, mem(PV, 4 * b.vidx[v] as i32), b.ver[v]); a.jcc(Cond::Ne, fail); }
}

/// The region's code and, per block, the byte offset of its entry.
pub(super) fn emit(r: &Region, tables: &[Box<[Insn]>]) -> Option<(Vec<u8>, Vec<usize>)> {
    // a version's byte offset must fit a displacement
    if r.blocks.iter().any(|b| b.vidx.iter().any(|&v| v >= 1 << 29)) { return None; }
    let mut a = Asm::new();
    let epilogue = a.label();
    let labels: Vec<Label> = r.blocks.iter().map(|_| a.label()).collect();
    // one entry per block: the prologue, then on to the block
    // (cpu, bus, helpers, ctx, budget) in rdi, rsi, rdx, rcx, r8d
    let mut entries = Vec::with_capacity(r.blocks.len());
    for &l in &labels {
        entries.push(a.here());
        for p in PUSHED { a.push(p); }
        a.alu_ri_q(Alu::Sub, RSP, FRAME);
        a.mov_q(CPU, RDI); a.mov_q(BUS, RSI); a.mov_q(HLP, RDX); a.mov_q(CTX, RCX); a.mov(REM, R8);
        a.store(mem(RSP, BUDGET), R8);
        a.load_q(PV, mem(CTX, offset_of!(Ctx, pv) as i32));
        a.jmp(l);
    }
    let mut exits: Vec<Exit> = Vec::new();
    for (bi, b) in r.blocks.iter().enumerate() {
        a.bind(labels[bi]);
        block(&mut a, r, b, &tables[bi], &labels, &mut exits, epilogue);
    }
    for mut e in exits {
        a.bind(e.at);
        flush(&mut a, &mut e.pend);
        set_last(&mut a, e.pc);
        // the status to ecx; a trap has set the pc itself, and loaded nothing
        match e.why {
            Why::Load { next, .. } | Why::Store { next } => {
                if let Why::Store { .. } = e.why { a.mov(RCX, RAX); }
                let trap = a.label();
                a.alu_ri(Alu::Cmp, RCX, TRAP); a.jcc(Cond::E, trap);
                if let Why::Load { rd, .. } = e.why { st(&mut a, RAX, rd); }
                set_pc(&mut a, next);
                a.bind(trap);
            }
            Why::Exec => a.mov(RCX, RAX),
            Why::Stale(next) => { if let Some(n) = next { set_pc(&mut a, n); } a.mov_ri(RCX, LEAVE); }
        }
        a.shift_q(Shift::Shl, RCX, 32);
        done(&mut a); a.alu_ri(Alu::Add, RAX, e.k + 1);
        a.alu_q(Alu::Or, RAX, RCX);
        a.jmp(epilogue);
    }
    a.bind(epilogue);
    a.alu_ri_q(Alu::Add, RSP, FRAME);
    for p in PUSHED.into_iter().rev() { a.pop(p); }
    a.ret();
    Some((a.finish(), entries))
}

fn block(a: &mut Asm, r: &Region, b: &RBlock, table: &[Insn], labels: &[Label], exits: &mut Vec<Exit>, epilogue: Label) {
    let mut p = Pending::default();
    let mut pc = b.pc;
    let n = b.insns.len();
    for (k, i) in b.insns.iter().enumerate() {
        let next = pc.wrapping_add(i.len as u32);
        let more = k + 1 < n;
        let k = k as u32;
        match kind(i.op) {
            Kind::Native => { p.insns += 1; p.retired += 1; native(a, i, pc, next); }
            Kind::Load(w) => {
                p.insns += 1;
                address(a, i);
                helper_args(a); a.mov_ri(R8, pc); a.mov_ri(R9, w);
                call_helper(a, H_LOAD);
                a.mov_q(RCX, RAX); a.shift_q(Shift::Shr, RCX, 32);
                let out = a.label();
                a.jcc(Cond::Ne, out);
                exits.push(Exit { at: out, k, pc, pend: p, why: Why::Load { rd: i.rd, next } });
                st(a, RAX, i.rd);
            }
            Kind::Store(w) => {
                p.insns += 1;
                address(a, i);
                ld(a, R8, i.rs2);
                helper_args(a); a.mov_ri(R9, pc); a.store_imm(mem(RSP, 0), w);
                call_helper(a, H_STORE);
                let out = a.label();
                a.test(RAX, RAX); a.jcc(Cond::Ne, out);
                exits.push(Exit { at: out, k, pc, pend: p, why: Why::Store { next } });
                if more {
                    // the rest of this block may be stale
                    let stale = a.label();
                    check_versions(a, b, stale);
                    exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(Some(next)) });
                }
            }
            Kind::Exec => {
                p.insns += 1;
                flush(a, &mut p);
                set_pc(a, pc);
                helper_args(a); a.mov_ri_q(RCX, table.as_ptr().wrapping_add(k as usize) as u64); a.mov_ri(R8, pc);
                call_helper(a, H_EXEC);
                let out = a.label();
                a.test(RAX, RAX); a.jcc(Cond::Ne, out);
                exits.push(Exit { at: out, k, pc, pend: p, why: Why::Exec });
                if more && may_write(i.op) {
                    let stale = a.label();
                    check_versions(a, b, stale);
                    exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(None) });
                }
            }
        }
        pc = next;
    }
    // the block ran whole
    flush(a, &mut p);
    a.alu_ri(Alu::Sub, REM, n as u32);
    let last = b.last_pc();
    match b.succ {
        Succ::Gone => { set_last(a, last); done(a); a.jmp(epilogue); }
        Succ::To(t) => transition(a, r, t, last, labels, epilogue),
        Succ::Branch { op, rs1, rs2, taken, not } => {
            ld(a, RAX, rs1); alu_x(a, Alu::Cmp, RAX, rs2);
            let c = match op { Op::Beq => Cond::E, Op::Bne => Cond::Ne, Op::Blt => Cond::L, Op::Bge => Cond::Ge, Op::Bltu => Cond::B, _ => Cond::Ae };
            let t_label = a.label();
            a.jcc(c, t_label);
            transition(a, r, not, last, labels, epilogue);
            a.bind(t_label);
            transition(a, r, taken, last, labels, epilogue);
        }
    }
}

/// ecx = the address a load or store accesses.
fn address(a: &mut Asm, i: &Insn) { ld(a, RCX, i.rs1); if i.imm != 0 { a.alu_ri(Alu::Add, RCX, i.imm as u32); } }

/// Go on to the block at `t`: inside the region when the dispatch loop would run it whole
/// from the same lookup, else leave with the pc at `t`.
fn transition(a: &mut Asm, r: &Region, t: u32, last: u32, labels: &[Label], epilogue: Label) {
    if let Some(m) = r.target(t) {
        let b = &r.blocks[m];
        let out = a.label();
        a.alu_ri(Alu::Cmp, REM, b.insns.len() as u32); a.jcc(Cond::B, out);
        check_versions(a, b, out);
        a.jmp(labels[m]);
        a.bind(out);
    }
    leave(a, t, last, epilogue);
}

/// Host code for a native instruction at `pc` (a conditional branch is the block's end, see
/// `block`; `jal` writes its link here, `jalr` its link and the pc). The result goes through eax.
fn native(a: &mut Asm, i: &Insn, pc: u32, next: u32) {
    use Op::*;
    let imm = i.imm as u32;
    match i.op {
        Fence | Beq | Bne | Blt | Bge | Bltu | Bgeu => return,
        Jal => { st_imm(a, next, i.rd); return; }
        Jalr => {
            // the target first: rd may be rs1
            ld(a, RAX, i.rs1);
            if imm != 0 { a.alu_ri(Alu::Add, RAX, imm); }
            a.alu_ri(Alu::And, RAX, !1);
            st_imm(a, next, i.rd);
            a.store(mem(CPU, OFF_PC), RAX);
            return;
        }
        // the rest only writes rd: nothing to do for x0
        _ if i.rd == 0 => return,
        Lui => { st_imm(a, imm, i.rd); return; }
        Auipc => { st_imm(a, pc.wrapping_add(imm), i.rd); return; }
        _ => {}
    }
    // every other instruction reads rs1
    ld(a, RAX, i.rs1);
    let set = |a: &mut Asm, c: Cond| { a.setcc(c, RAX); a.movzx8(RAX, RAX); };
    match i.op {
        Addi => if imm != 0 { a.alu_ri(Alu::Add, RAX, imm) },
        Slti => { a.alu_ri(Alu::Cmp, RAX, imm); set(a, Cond::L); }
        Sltiu => { a.alu_ri(Alu::Cmp, RAX, imm); set(a, Cond::B); }
        Xori => a.alu_ri(Alu::Xor, RAX, imm),
        Ori => a.alu_ri(Alu::Or, RAX, imm),
        Andi => a.alu_ri(Alu::And, RAX, imm),
        Slli => a.shift(Shift::Shl, RAX, imm & 31),
        Srli => a.shift(Shift::Shr, RAX, imm & 31),
        Srai => a.shift(Shift::Sar, RAX, imm & 31),
        Rori => a.shift(Shift::Ror, RAX, imm & 31),
        Add => alu_x(a, Alu::Add, RAX, i.rs2),
        Sub => alu_x(a, Alu::Sub, RAX, i.rs2),
        Xor => alu_x(a, Alu::Xor, RAX, i.rs2),
        Or => alu_x(a, Alu::Or, RAX, i.rs2),
        And => alu_x(a, Alu::And, RAX, i.rs2),
        Slt => { alu_x(a, Alu::Cmp, RAX, i.rs2); set(a, Cond::L); }
        Sltu => { alu_x(a, Alu::Cmp, RAX, i.rs2); set(a, Cond::B); }
        // a shift or rotate by cl takes its count modulo 32, as RISC-V does
        Sll | Srl | Sra | Rol | Ror => {
            ld(a, RCX, i.rs2);
            a.shift_cl(match i.op { Sll => Shift::Shl, Srl => Shift::Shr, Sra => Shift::Sar, Rol => Shift::Rol, _ => Shift::Ror }, RAX);
        }
        Mul => { ld(a, RCX, i.rs2); a.imul(RAX, RCX); }
        Mulh => { ld(a, RCX, i.rs2); a.movsxd(RAX, RAX); a.movsxd(RCX, RCX); a.imul_q(RAX, RCX); a.shift_q(Shift::Shr, RAX, 32); }
        // 32-bit loads and moves zero the upper halves, and the product fits 64 bits
        Mulhu => { ld(a, RCX, i.rs2); a.imul_q(RAX, RCX); a.shift_q(Shift::Shr, RAX, 32); }
        // `div` and `idiv` fault on a zero divisor, `idiv` on i32::MIN / -1 too: RISC-V's results
        // for a zero divisor (all ones; the dividend) and for -1 (-a, which wraps; 0) without them
        Div | Divu | Rem | Remu => {
            ld(a, RCX, i.rs2);
            let (div, signed) = (matches!(i.op, Div | Divu), matches!(i.op, Div | Rem));
            let (zero, minus, end) = (a.label(), a.label(), a.label());
            a.test(RCX, RCX); a.jcc(Cond::E, zero);
            if signed { a.alu_ri(Alu::Cmp, RCX, u32::MAX); a.jcc(Cond::E, minus); a.cdq(); a.idiv(RCX); }
            else { a.alu(Alu::Xor, RDX, RDX); a.div(RCX); }
            if !div { a.mov(RAX, RDX); }
            a.jmp(end);
            a.bind(minus);
            if signed { if div { a.neg(RAX) } else { a.mov_ri(RAX, 0) } a.jmp(end); }
            a.bind(zero);
            if div { a.mov_ri(RAX, u32::MAX); }
            a.bind(end);
        }
        Sh1add | Sh2add | Sh3add => {
            ld(a, RCX, i.rs2);
            a.lea(RAX, mem_idx(RCX, RAX, match i.op { Sh1add => 1, Sh2add => 2, _ => 3 }, 0));
        }
        Andn => { ld(a, RCX, i.rs2); a.not(RCX); a.alu(Alu::And, RAX, RCX); }
        Orn => { ld(a, RCX, i.rs2); a.not(RCX); a.alu(Alu::Or, RAX, RCX); }
        Xnor => { alu_x(a, Alu::Xor, RAX, i.rs2); a.not(RAX); }
        // `bsr` and `bsf` leave no result for 0, only ZF: 63 ^ 31 and 32 give RISC-V's 32
        Clz => { a.mov_ri(RCX, 63); a.bsr(RAX, RAX); a.cmov(Cond::E, RAX, RCX); a.alu_ri(Alu::Xor, RAX, 31); }
        Ctz => { a.mov_ri(RCX, 32); a.bsf(RAX, RAX); a.cmov(Cond::E, RAX, RCX); }
        Max | Maxu | Min | Minu => {
            ld(a, RCX, i.rs2); a.cmp(RAX, RCX);
            a.cmov(match i.op { Max => Cond::L, Maxu => Cond::B, Min => Cond::G, _ => Cond::A }, RAX, RCX);
        }
        SextB => a.movsx8(RAX, RAX),
        SextH => a.movsx16(RAX, RAX),
        ZextH => a.movzx16(RAX, RAX),
        Rev8 => a.bswap(RAX),
        // the bit number is taken modulo 32 too
        Bclr => { ld(a, RCX, i.rs2); a.btr(RAX, RCX); }
        Binv => { ld(a, RCX, i.rs2); a.btc(RAX, RCX); }
        Bset => { ld(a, RCX, i.rs2); a.bts(RAX, RCX); }
        Bext => { ld(a, RCX, i.rs2); a.shift_cl(Shift::Shr, RAX); a.alu_ri(Alu::And, RAX, 1); }
        Bclri => a.alu_ri(Alu::And, RAX, !(1 << (imm & 31))),
        Binvi => a.alu_ri(Alu::Xor, RAX, 1 << (imm & 31)),
        Bseti => a.alu_ri(Alu::Or, RAX, 1 << (imm & 31)),
        Bexti => { a.shift(Shift::Shr, RAX, imm & 31); a.alu_ri(Alu::And, RAX, 1); }
        _ => unreachable!("not a native instruction: {:?}", i.op),
    }
    st(a, RAX, i.rd);
}
