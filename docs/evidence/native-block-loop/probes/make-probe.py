#!/usr/bin/env python3
"""make-probe.py TREE: throwaway probes in one tree, each compiled in only when its environment variable is set at
build time (P_EVENT, P_EXACT, P_LOOP, P_GATES, P_CHAIN). Upper-bound estimates, not proposals: no observers, no pricing."""
import sys, os
os.chdir(sys.argv[1])
def sub(p, a, b, n=1):
    s = open(p).read(); assert a in s, (p, a); open(p, 'w').write(s.replace(a, b, n))
S, X, B, J, H = 'xtensa-lx7/src/state.rs', 'xtensa-lx7/src/exec.rs', 'xtensa-lx7/src/block.rs', 'xtensa-lx7/src/jit/mod.rs', 'xtensa-lx7/src/jit/host.rs'
sub('xtensa-lx7/src/lib.rs', 'pub mod block;', '''pub mod block;
pub const P_EVENT: bool = option_env!("P_EVENT").is_some();
pub const P_EXACT: bool = option_env!("P_EXACT").is_some();
pub const P_LOOP: bool = option_env!("P_LOOP").is_some();
pub const P_GATES: bool = option_env!("P_GATES").is_some();
pub const P_CHAIN: bool = option_env!("P_CHAIN").is_some();''')
# --- P_EVENT: the WASM build's nearest-deadline cache on native
W = '#[cfg(target_arch = "wasm32")]\n'
sub(S, '    ' + W + '    pub event_at: u32,', '    pub event_at: u32,')
sub(S, '            ' + W + '            event_at: u32::MAX,', '            event_at: u32::MAX,')
sub(S, '        ' + W + '        self.refresh_event();', '        self.refresh_event();')
sub(X, '        ' + W + '        if self.event_at.wrapping_sub(before) >= cycles', '        if crate::P_EVENT && self.event_at.wrapping_sub(before) >= cycles')
sub(X, '        ' + W + '        self.refresh_event();\n    }', '        if crate::P_EVENT { self.refresh_event(); }\n    }')
sub(X, '    ' + W + '    pub fn refresh_event', '    pub fn refresh_event')
sub(X, '        ' + W + '        if n == sr::CCOUNT', '        if crate::P_EVENT) && (n == sr::CCOUNT'.replace('P_EVENT) && (', 'P_EVENT && (') if False else '        if n == sr::CCOUNT')
sub(B, '''    #[cfg(not(target_arch = "wasm32"))]
    for i in 0..3 {''', '''    if !crate::P_EVENT { for i in 0..3 {''')
sub(B, '''        if d != 0 && d < limit { limit = d; }
    }
    // event-s1''', '''        if d != 0 && d < limit { limit = d; }
    } }
    // event-s1''')
sub(B, '''so one distance.
    #[cfg(target_arch = "wasm32")]
    {''', '''so one distance.
    if crate::P_EVENT {''')
# --- P_EXACT: cut blocks at the exact hook pcs (the block half of #537)
sub(S, '    pub boundary_bloom: u64,', '    pub boundary_bloom: u64,\n    pub boundary_pcs: Vec<u32>,')
sub(S, 'boundary_bloom: 0,', 'boundary_bloom: 0, boundary_pcs: Vec::new(),')
sub('emu-core/src/core.rs', '    fn set_boundaries(&mut self, _bloom: u64) {}', '    fn set_boundaries(&mut self, _bloom: u64) {}\n    fn set_pcs(&mut self, _pcs: &[u32]) {}')
sub('xtensa-lx7/src/core.rs', '    fn set_block_observation', '    fn set_pcs(&mut self, pcs: &[u32]) { if self.boundary_pcs != pcs { self.blocks.flush(); self.boundary_pcs = pcs.to_vec(); } }\n    fn set_block_observation')
sub('esp-soc/src/machine.rs', '''        for c in &mut self.cores {
            c.set_boundaries(self.stub_bloom | self.probe_bloom);''', '''        let mut pcs: Vec<u32> = self.stubs.keys().chain(S::function_hooks(&self.bus)).chain(self.fn_probes.keys()).copied().collect();
        pcs.sort_unstable();
        for c in &mut self.cores {
            c.set_pcs(&pcs);
            c.set_boundaries(self.stub_bloom | self.probe_bloom);''')
sub(B, 'if n > 0 && (must_start_block(&i) || cpu.boundary_bloom & pc_bit(pc) != 0) { break; }', 'if n > 0 && (must_start_block(&i) || stops_at(cpu, pc)) { break; }')
sub(B, '/// Decode a block starting at `pc0`', '''#[inline(always)]
fn stops_at(cpu: &Cpu, pc: u32) -> bool { cpu.boundary_bloom & pc_bit(pc) != 0 && (!crate::P_EXACT || cpu.boundary_pcs.binary_search(&pc).is_ok()) }

/// Decode a block starting at `pc0`''')
# --- P_LOOP: consecutive blocks inside Core::run
sub(B, '''    let result = run_block_profiled(cpu, bus, budget);
''', '''    if crate::P_LOOP {
        let mut used = 0;
        loop {
            let (u, t) = run_block_inner(cpu, bus, budget - used);
            used += u;
            if t.is_some() || used >= budget || bus.block_break() || cpu.waiting || stops_at(cpu, cpu.pc) { return (used, t); }
        }
    }
    let result = run_block_profiled(cpu, bus, budget);
''')
# --- P_GATES: no entry tests but "has code"
sub(B, 'if !observed_timing && !native_deferred && code != crate::jit::NONE', 'if (crate::P_GATES && code != crate::jit::NONE) || !observed_timing && !native_deferred && code != crate::jit::NONE')
# --- P_CHAIN: AArch64 only; every edge goes through a lookup in generated code
sub(B, 'struct Entry { pc: u32,', '#[repr(C)]\npub(crate) struct Entry { pub pc: u32,')
sub(B, 'start: u32, n: u16,', 'start: u32, pub n: u16,'); sub(B, ' chain: bool,', ' pub chain: u16,'); sub(B, 'vidx: [u32; 2], ver: [u32; 2], code: u32 }\nconst _', 'pub vidx: [u32; 2], pub ver: [u32; 2], pub code: u32 }\nconst _')
sub(B, 'n: 0, chain: false,', 'n: 0, chain: 0,')
sub(B, 'let chain = !must_start_block(&cpu.blocks.arena[start as usize].insn);', 'let chain = (!must_start_block(&cpu.blocks.arena[start as usize].insn) && !stops_at(cpu, pc0)) as u16;')
sub(S, '    pub boundary_pcs: Vec<u32>,', '    pub boundary_pcs: Vec<u32>,\n    pub chain_entries: *const u8, pub chain_code: *const u8, pub chain_on: u32,')
sub(S, 'boundary_pcs: Vec::new(),', 'boundary_pcs: Vec::new(), chain_entries: std::ptr::null(), chain_code: std::ptr::null(), chain_on: 0,')
sub(S, 'impl Cpu {', 'unsafe impl Send for Cpu {}\nunsafe impl Sync for Cpu {}\nimpl Cpu {')
sub(B, '    let limit = timer_limit(cpu, (end - k).min(budget));', '    let limit = if crate::P_CHAIN { timer_limit(cpu, budget.min(0xffff)) } else { timer_limit(cpu, (end - k).min(budget)) };')
sub(B, '            let helpers = crate::jit::Helpers::shared::<B>();\n            // SAFETY: `code` and `entry` identify published', '''            if crate::P_CHAIN { cpu.chain_entries = cpu.blocks.entries.as_ptr() as *const u8; cpu.chain_code = cpu.blocks.code.as_ref().unwrap().entry_point(0); cpu.chain_on = !bus.block_break() as u32; }
            let helpers = crate::jit::Helpers::shared::<B>();
            // SAFETY: `code` and `entry` identify published''')
sub(J, '        // prologue\n', '''        // P_CHAIN: word 1 is the entry from another block: only LOFF and WB4 differ
        if crate::P_CHAIN { let pro = a.label(); a.b(pro); a.ldr(WB4, CPU, OFF_WB); a.lsl_imm(WB4, WB4, 2); a.mov32(9, pc0); a.sub(LOFF, LEND, 9); a.b(body); a.bind(pro); }
        // prologue
''')
sub(J, 'let (cut_w9, left_w9, loop_shared) = (a.label(), a.label(), a.label());', '''let (cut_w9, left_w9, loop_shared) = (a.label(), a.label(), a.label());
        let (chain_w9, dirty_w9, loop_dirty) = (a.label(), a.label(), a.label());
        let last_op = insns[insns.len() - 1].insn.op;
        let calm = crate::P_CHAIN && !matches!(last_op, Op::Wsr | Op::Xsr | Op::Rsil | Op::Rfe | Op::Rfi | Op::Rfwo | Op::Rfwu | Op::Rfde | Op::Rfue | Op::Rfme | Op::Waiti | Op::Ill | Op::IllN | Op::Break | Op::BreakN | Op::Syscall | Op::Simcall | Op::Isync | Op::Excw | Op::Rotw);''')
# dirty exits never chain; clean "pc moved" exits do
sub(J, '                    g.a.str(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10); g.a.b_cond(Cond::Ne, g.exit_left);\n                    g.a.b(done);', '''                    g.a.str(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10); g.a.b_cond(Cond::Ne, if calm { chain_w9 } else { g.exit_left });
                    g.a.b(done);''')
sub(J, '''                    g.reload_after_helper(); g.a.ldr(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10);
                    g.a.b_cond(Cond::Ne, g.exit_left); g.a.cbnz(12, g.exit_left);''', '''                    g.reload_after_helper(); if calm { g.a.cbnz(12, g.exit_left); } g.a.ldr(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10);
                    g.a.b_cond(Cond::Ne, if calm { chain_w9 } else { g.exit_left }); g.a.cbnz(12, g.exit_left);''')
sub(J, '''                    g.reload_after_helper();
                    g.a.ldr(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10);
                    let el = g.exit_left;
                    g.a.b_cond(Cond::Ne, el);''', '''                    g.reload_after_helper();
                    let el = g.exit_left;
                    if calm { g.a.cbnz(12, el); }
                    g.a.ldr(9, CPU, OFF_PC); g.a.mov32(10, next); g.a.cmp(9, 10);
                    g.a.b_cond(Cond::Ne, if calm { chain_w9 } else { el });''')
sub(J, '                let ls = g.loop_shared; g.a.b(ls);', '                if let (true, Some(f)) = (calm, flag) { g.a.cbnz(f, loop_dirty); }\n                let ls = g.loop_shared; g.a.b(ls);')
sub(J, 'if let Some(f) = flag { let nx = g.left_stub(next); g.a.cbnz(f, nx); }', 'if let Some(f) = flag { let nx = if calm { let l = g.a.label(); g.stubs.push(Box::new(move |a: &mut Asm| { a.bind(l); a.mov32(9, next); a.b(dirty_w9); })); l } else { g.left_stub(next) }; g.a.cbnz(f, nx); }')
sub(J, '        g.set_pc(pc); g.a.movz(0, EXIT_END, 0); g.a.b(exit);', '        if calm { g.a.mov32(9, pc); g.a.b(chain_w9); } else { g.set_pc(pc); g.a.movz(0, EXIT_END, 0); g.a.b(exit); }')
sub(J, '        g.a.bind(left_w9); g.a.str(9, CPU, OFF_PC);', '''        if calm {
            g.a.bind(left_w9); g.a.bind(chain_w9);
            use crate::block::Entry; use std::mem::offset_of;
            const E: u32 = std::mem::size_of::<Entry>().trailing_zeros();
            g.a.str(9, CPU, OFF_PC);
            g.a.cbz(LEFT, dirty_w9);
            g.a.ldr(10, CPU, offset_of!(Cpu, chain_on) as u32); g.a.cbz(10, dirty_w9);
            g.a.lsr_imm(10, 9, 1); g.a.eor_lsr(10, 10, 9, 16); g.a.and_mask(10, 10, 17, 0);
            g.a.ldr_x(11, CPU, offset_of!(Cpu, chain_entries) as u32); g.a.add_x_lsl(11, 11, 10, E);
            g.a.ldr(12, 11, offset_of!(Entry, pc) as u32); g.a.cmp(12, 9); g.a.b_cond(Cond::Ne, dirty_w9);
            g.a.ldrh(12, 11, offset_of!(Entry, chain) as u32); g.a.cbz(12, dirty_w9);
            g.a.ldrh(12, 11, offset_of!(Entry, n) as u32); g.a.cmp(LEFT, 12); g.a.b_cond(Cond::Lo, dirty_w9);
            for v in 0..2 { g.a.ldr(12, 11, offset_of!(Entry, vidx) as u32 + 4 * v); g.a.ldr_idx(12, PVER, 12); g.a.ldr(13, 11, offset_of!(Entry, ver) as u32 + 4 * v); g.a.cmp(12, 13); g.a.b_cond(Cond::Ne, dirty_w9); }
            g.a.ldr(12, 11, offset_of!(Entry, code) as u32); g.a.add_imm(13, 12, 1); g.a.cbz(13, dirty_w9);
            g.a.ldr_x(13, CPU, offset_of!(Cpu, chain_code) as u32); g.a.add_x(13, 13, 12); g.a.add_imm_x(13, 13, 4); g.a.br(13);
            g.a.bind(loop_dirty);
            g.a.ldr(9, CPU, OFF_LCOUNT); g.a.sub_imm(9, 9, 1); g.a.str(9, CPU, OFF_LCOUNT); g.a.ldr(9, CPU, OFF_LBEG);
            g.a.bind(dirty_w9);
        } else { g.a.bind(left_w9); g.a.bind(chain_w9); g.a.bind(loop_dirty); g.a.bind(dirty_w9); }
        g.a.str(9, CPU, OFF_PC);''')
