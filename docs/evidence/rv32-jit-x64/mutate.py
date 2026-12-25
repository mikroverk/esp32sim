#!/usr/bin/env python3
"""mutate.py WORKTREE WORK: deliberate faults in riscv-rv32/src/jit/x64.rs, each against blocks_differential
(x86_64-apple-darwin under Rosetta 2, or the host on Linux x86-64). Killed = the tests fail, crash or hang."""
import os, platform, shutil, subprocess, sys, concurrent.futures as F
src, work = sys.argv[1:3]
M = [
 ("div by -1 through idiv", "a.alu_ri(Alu::Cmp, RCX, u32::MAX); a.jcc(Cond::E, minus); ", ""),
 ("div by 0 gives 0", "if div { a.mov_ri(RAX, u32::MAX); }", "if div { a.mov_ri(RAX, 0); }"),
 ("rem by -1 keeps the dividend", "else { a.mov_ri(RAX, 0) } a.jmp(end);", "a.jmp(end);"),
 ("rem returns the quotient", "if !div { a.mov(RAX, RDX); }", ""),
 ("clz of 0", "a.mov_ri(RCX, 63);", "a.mov_ri(RCX, 31);"),
 ("ctz of 0", "a.mov_ri(RCX, 32);", "a.mov_ri(RCX, 31);"),
 ("maxu signed", "Maxu => Cond::B", "Maxu => Cond::L"),
 ("sltiu signed", "Sltiu => { a.alu_ri(Alu::Cmp, RAX, imm); set(a, Cond::B)", "Sltiu => { a.alu_ri(Alu::Cmp, RAX, imm); set(a, Cond::L)"),
 ("bltu signed", "Op::Bltu => Cond::B", "Op::Bltu => Cond::L"),
 ("sext.b zero-extends", "a.movsx8(RAX, RAX)", "a.movzx8(RAX, RAX)"),
 ("mulhu sign-extends", "Mulhu => { ld(a, RCX, i.rs2);", "Mulhu => { ld(a, RCX, i.rs2); a.movsxd(RCX, RCX);"),
 ("jalr links first", "            ld(a, RAX, i.rs1);\n            if imm", "            st_imm(a, next, i.rd); ld(a, RAX, i.rs1);\n            if imm"),
 ("load that stops loses its value", "if let Why::Load { rd, .. } = e.why { st(&mut a, RAX, rd); }", ""),
 ("a trap's pc overwritten", "a.jcc(Cond::E, trap);", ""),
 ("one page's version checked", "let n = if b.vidx[0] == b.vidx[1] { 1 } else { 2 };", "let n = 1;"),
 ("no budget test in a transition", "a.alu_ri(Alu::Cmp, REM, b.insns.len() as u32); a.jcc(Cond::B, out);", ""),
 ("no version test in a transition", "a.jcc(Cond::B, out);\n        check_versions(a, b, out);", "a.jcc(Cond::B, out);"),
 ("no stale test after a store", "check_versions(a, b, stale);\n                    exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(Some(next)) });", "exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(Some(next)) });"),
 ("no stale test after h_exec", "check_versions(a, b, stale);\n                    exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(None) });", "exits.push(Exit { at: stale, k, pc, pend: p, why: Why::Stale(None) });"),
 ("an exit's counters dropped", "flush(&mut a, &mut e.pend);", ""),
 ("an exit counts one less", "a.alu_ri(Alu::Add, RAX, e.k + 1);", "a.alu_ri(Alu::Add, RAX, e.k);"),
 ("an exit's last pc missing", "        set_last(&mut a, e.pc);\n", ""),
 ("budget not reduced", "a.alu_ri(Alu::Sub, REM, n as u32);", ""),
 ("retired not counted", "(offset_of!(Cpu, retired_count), p.retired)", "(offset_of!(Cpu, retired_count), 0)"),
]
target = [] if platform.system() == "Linux" else ["--target", "x86_64-apple-darwin"]
text = open(f"{src}/riscv-rv32/src/jit/x64.rs").read()
def tree(n):
    d = f"{work}/tree{n}"
    if not os.path.exists(d):
        os.makedirs(d); subprocess.run(f"git -C {src} archive HEAD | tar -x -C {d}", shell=True, check=True)
    return d
def run(n, muts):
    d = tree(n); out = []
    for name, a, b in muts:
        assert text.count(a) == 1, (name, text.count(a))
        open(f"{d}/riscv-rv32/src/jit/x64.rs", "w").write(text.replace(a, b))
        env = dict(os.environ, RV_BLOCK_SEEDS="40", CARGO_TERM_COLOR="never")
        cmd = ["cargo", "test", "--release", "-q", "-j", "2", "-p", "riscv-rv32", "--test", "blocks_differential"] + target
        c = subprocess.run(cmd + ["--no-run"], cwd=d, env=env, capture_output=True, text=True)
        if c.returncode: r = "DOES NOT BUILD " + c.stderr[-300:]
        else:
            try:
                t = subprocess.run(cmd + ["--", "--test-threads=2"], cwd=d, env=env, capture_output=True, text=True, timeout=240)
                fails = [l.split()[1] for l in t.stdout.splitlines() if l.startswith("test ") and "FAILED" in l] or [l.strip() for l in t.stdout.splitlines() if l.startswith("    ") and "::" not in l and l.strip().replace("_", "").isalpha()]
                sig = "signal" if "signal" in t.stderr else ""
                r = "SURVIVED" if t.returncode == 0 else f"killed {sig} {' '.join(sorted(set(fails)))}"
            except subprocess.TimeoutExpired: r = "killed (hang)"
        out.append(f"{name}: {r}"); print(out[-1], flush=True)
    return out
for name, a, b in M: assert text.count(a) == 1, (name, text.count(a))
W = 2
with F.ThreadPoolExecutor(W) as ex: list(ex.map(lambda n: run(n, M[n::W]), range(W)))
