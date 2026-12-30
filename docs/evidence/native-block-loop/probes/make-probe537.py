#!/usr/bin/env python3
"""make-probe537.py TREE: make-probe.py's P_EVENT, P_LOOP and P_CHAIN on a tree with PR #537 merged (it has the exact
cutting), with P_CHAIN on x86-64. Throwaway estimates: no observers, no pricing."""
import sys, os
os.chdir(sys.argv[1])
def sub(p, a, b, n=1):
    s = open(p).read(); assert a in s, (p, a); open(p, 'w').write(s.replace(a, b, n))
S, X, B, J = 'xtensa-lx7/src/state.rs', 'xtensa-lx7/src/exec.rs', 'xtensa-lx7/src/block.rs', 'xtensa-lx7/src/jit/x64.rs'
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'make-probe.py')).read()
def part(a, b): return src[src.index(a):src.index(b)]
exec(part("sub('xtensa-lx7/src/lib.rs'", '# --- P_EXACT'))
exec(part('# --- P_LOOP', '# --- P_GATES').replace('stops_at(cpu, cpu.pc)', 'cuts_block(cpu, cpu.pc)'))
# the shared half of P_CHAIN, block.rs and state.rs
shared = part("sub(B, 'struct Entry { pc: u32,'", "sub(J, '        // prologue")
exec(shared.replace('stops_at(cpu, pc0)', 'cuts_block(cpu, pc0)'))
# x86-64: byte 0 `jmp prologue` (5 bytes), byte 5 the entry from another block: only WB4 differs
sub(J, '    for r in [RBX, RBP, R12, R13, R14, R15] { a.push(r); }', '''    if crate::P_CHAIN {
        let pro = a.label(); a.jmp(pro); assert!(a.here() == 5);
        a.load(WB4, mem(CPU, OFF_WB)); a.shift(Sh::Shl, WB4, 2); a.jmp(body); a.bind(pro);
    }
    for r in [RBX, RBP, R12, R13, R14, R15] { a.push(r); }''')
sub(J, '    let mut g = Gen { a, exit_trap,', '''    let (chain_ecx, dirty_ecx, loop_dirty) = (a.label(), a.label(), a.label());
    let last_op = insns[insns.len() - 1].insn.op;
    let calm = crate::P_CHAIN && !matches!(last_op, Op::Wsr | Op::Xsr | Op::Rsil | Op::Rfe | Op::Rfi | Op::Rfwo | Op::Rfwu | Op::Rfde | Op::Rfue | Op::Rfme | Op::Waiti | Op::Ill | Op::IllN | Op::Break | Op::BreakN | Op::Syscall | Op::Simcall | Op::Isync | Op::Excw | Op::Rotw);
    let mut g = Gen { a, exit_trap,''')
sub(J, 'a.store(mem(CPU, OFF_PC), RCX); a.alu_ri(Alu::Cmp, RCX, next); a.jcc(Cond::Ne, g.exit_left);', 'a.store(mem(CPU, OFF_PC), RCX); a.alu_ri(Alu::Cmp, RCX, next); a.jcc(Cond::Ne, if calm { chain_ecx } else { g.exit_left });')
# interpreter calls that moved the pc: dirty ones leave, clean ones chain
s = open(J).read(); a = 'g.after_exec(next);'; assert s.count(a) == 2
s = s.replace(a, 'g.after_exec(next, calm.then_some(chain_ecx));')
s = s.replace('fn after_exec(&mut self, next: u32) {', 'fn after_exec(&mut self, next: u32, chain: Option<Label>) {')
a = '        self.a.alu_mi(Alu::Cmp, mem(CPU, OFF_PC), next); self.a.jcc(Cond::Ne, el);\n        self.a.test(FLAG, FLAG); self.a.jcc(Cond::Ne, el);'
assert a in s
s = s.replace(a, '''        if let Some(ch) = chain {
            self.a.test(FLAG, FLAG); self.a.jcc(Cond::Ne, el);
            self.a.load(RCX, mem(CPU, OFF_PC)); self.a.alu_ri(Alu::Cmp, RCX, next); self.a.jcc(Cond::Ne, ch);
            return;
        }
''' + a)
open(J, 'w').write(s)
sub(J, 'a.bind(chk); a.alu_mi(Alu::Cmp, mem(CPU, OFF_LCOUNT), 0); a.jcc(Cond::Ne, ls); a.jmp(cont);',
       'a.bind(chk); a.alu_mi(Alu::Cmp, mem(CPU, OFF_LCOUNT), 0); a.jcc(Cond::E, cont);\n                if calm && flag { a.test(FLAG, FLAG); a.jcc(Cond::Ne, loop_dirty); }\n                a.jmp(ls);')
sub(J, 'if flag { let nx = g.left_stub(next);', '''if flag {
                let nx = if calm { let l = g.a.label(); g.stubs.push(Box::new(move |a: &mut Asm| { a.bind(l); a.mov_ri(RCX, next); a.jmp(dirty_ecx); })); l } else { g.left_stub(next) };''')
sub(J, '    a.store_imm(mem(CPU, OFF_PC), pc); a.mov_ri(RAX, EXIT_END); a.jmp(exit);', '    if calm { a.mov_ri(RCX, pc); a.jmp(chain_ecx); } else { a.store_imm(mem(CPU, OFF_PC), pc); a.mov_ri(RAX, EXIT_END); a.jmp(exit); }')
sub(J, '    a.bind(left_ecx); a.store(mem(CPU, OFF_PC), RCX);', '''    a.bind(left_ecx); a.bind(chain_ecx);
    if calm {
        use crate::block::Entry; use std::mem::offset_of;
        const E: u32 = std::mem::size_of::<Entry>().trailing_zeros();
        let f = |o: usize| mem(RDX, o as i32);
        a.test(LEFT, LEFT); a.jcc(Cond::E, dirty_ecx);
        a.alu_mi(Alu::Cmp, mem(CPU, offset_of!(Cpu, chain_on) as i32), 0); a.jcc(Cond::E, dirty_ecx);
        a.mov(RAX, RCX); a.shift(Sh::Shr, RAX, 1); a.mov(RDX, RCX); a.shift(Sh::Shr, RDX, 16); a.alu(Alu::Xor, RDX, RAX); a.alu_ri(Alu::And, RDX, (1 << 17) - 1);
        a.shift_q(Sh::Shl, RDX, E); a.load_q(RAX, mem(CPU, offset_of!(Cpu, chain_entries) as i32)); a.alu_q(Alu::Add, RDX, RAX);
        a.load(RAX, f(offset_of!(Entry, pc))); a.cmp(RAX, RCX); a.jcc(Cond::Ne, dirty_ecx);
        a.load_u16(RAX, f(offset_of!(Entry, chain))); a.test(RAX, RAX); a.jcc(Cond::E, dirty_ecx);
        a.load_u16(RAX, f(offset_of!(Entry, n))); a.cmp(LEFT, RAX); a.jcc(Cond::B, dirty_ecx);
        a.load_q(RSI, mem(RSP, PVER_ARG));
        for v in 0..2 { a.load(RAX, f(offset_of!(Entry, vidx) + 4 * v)); a.load(RAX, mem_idx(RSI, RAX, 2, 0)); a.load(RDI, f(offset_of!(Entry, ver) + 4 * v)); a.cmp(RAX, RDI); a.jcc(Cond::Ne, dirty_ecx); }
        a.load(RAX, f(offset_of!(Entry, code))); a.alu_ri(Alu::Cmp, RAX, NONE); a.jcc(Cond::E, dirty_ecx);
        a.store(mem(CPU, OFF_PC), RCX);
        a.load_q(RSI, mem(CPU, offset_of!(Cpu, chain_code) as i32)); a.lea_q(RAX, mem_idx(RSI, RAX, 0, 5)); a.jmp_r(RAX);
        a.bind(loop_dirty);
        a.alu_mi(Alu::Sub, mem(CPU, OFF_LCOUNT), 1); a.load(RCX, mem(CPU, OFF_LBEG));
    } else { a.bind(loop_dirty); }
    a.bind(dirty_ecx);
    a.store(mem(CPU, OFF_PC), RCX);''')
