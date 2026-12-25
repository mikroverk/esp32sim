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
use super::x64::{mem, mem_idx, Alu, Asm, Cond, Label, Mem, Reg, Sh, R10, R11, R12, R13, R14, R15, R8, R9, RAX, RBP, RBX, RCX, RDI, RDX, RSI, RSP};
use crate::block::BlockInsn;
use crate::bus::{TlbEntry, TLB_ENTRIES, TLB_INDEX_SHIFT, TLB_XOR_SHIFT, VPAGE_SHIFT};
use crate::decode::Op;
use crate::state::{exc, Cpu};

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
    // windows already verified free within this block (reset when a helper may have rotated them)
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
        // window overflow pre-check (exact decision in the helper); windowstart cannot change
        // between two instructions of a block unless a helper ran, so each frame count is
        // verified once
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
            L8ui | L16ui | L16si | L32i | L32iN | L32ai | L32r => {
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
            S8i | S16i | S32i | S32iN | S32ri => {
                let (h, size) = match i.op { S8i => (H_WRITE8, 1), S16i => (H_WRITE16, 2), _ => (H_WRITE32, 4) };
                ld_ar(a, RSI, s); add_imm(a, RSI, immu);                    // esi = address, edx = value
                ld_ar(a, RDX, t);
                let (slow, done) = (a.label(), a.label());
                if fast {
                    g.tlb_probe(size, slow);                                   // r8 = entry base, r9d = offset, rax = entry
                    let a = &mut g.a;
                    a.load_u16(RCX, mem(RAX, TLB_WRITABLE)); a.test(RCX, RCX); a.jcc(Cond::E, slow);
                    // stay on the fast path only when the write-version bump touches one page
                    // and not its first three bytes (an instruction may straddle into it)
                    a.mov(RCX, R9); a.alu_ri(Alu::And, RCX, (1 << VPAGE_SHIFT) - 1); a.alu_ri(Alu::Sub, RCX, emu_core::bus::PREV_PAGE_BYTES);
                    a.alu_ri(Alu::Cmp, RCX, (1 << VPAGE_SHIFT) - emu_core::bus::PREV_PAGE_BYTES - size); a.jcc(Cond::A, slow);
                    let m = mem_idx(R8, R9, 0, 0);
                    match i.op { S8i => a.store8(m, RDX), S16i => a.store16(m, RDX), _ => a.store(m, RDX) }
                    // Retain unconditional native version bumps; watched-code gating is
                    // used by the WASM backend.
                    a.load(RCX, mem(RAX, TLB_VBASE)); a.mov(R11, R9); a.shift(Sh::Shr, R11, VPAGE_SHIFT); a.add(RCX, R11);
                    a.load_q(RAX, mem(RSP, PVER_ARG)); a.inc_m(mem_idx(RAX, RCX, 2, 0));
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

            // ---- everything else: the interpreter
            _ => {
                call_exec(a, insn_ptr, pc, exec_helper(&i));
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
