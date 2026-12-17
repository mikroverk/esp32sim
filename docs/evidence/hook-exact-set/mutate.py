#!/usr/bin/env python3
"""mutate.py REPO [classic]: apply each mutation of the hook set to the tree, run esp-soc's hook_set tests
(or, with `classic`, the classic ESP32's machine BLE tests), restore.
Prints one line per mutation: killed (a test failed) or SURVIVED."""
import subprocess, sys, pathlib
repo = pathlib.Path(sys.argv[1])
M = 'esp-soc/src/machine.rs'; MD = 'esp-soc/src/machine/modeled.rs'
EXACT = ' && self.hook_pcs.binary_search(&pc).is_ok() && self.hooked(core, pc) {'
muts = [
    ('no exact test on the block path', M, '// stubs and probes are block boundaries, so testing them at block start is exact\n        if (self.stub_bloom | self.probe_bloom) & pc_bit(pc) != 0 && !cpu.waiting()' + EXACT,
     '// stubs and probes are block boundaries, so testing them at block start is exact\n        if (self.stub_bloom | self.probe_bloom) & pc_bit(pc) != 0 && !cpu.waiting() && self.hooked(core, pc) {'),
    ('no exact test on the single-step path', M, 'answers false at a probe\'s pc that is not a hook\n        if (self.stub_bloom | self.probe_bloom) & pc_bit(pc) != 0 && !cpu.waiting()' + EXACT,
     'answers false at a probe\'s pc that is not a hook\n        if (self.stub_bloom | self.probe_bloom) & pc_bit(pc) != 0 && !cpu.waiting() && self.hooked(core, pc) {'),
    ('stub before the chip hook', M, '        if S::function_hook(cpu, &mut self.bus) { return true; }\n        if let Some(&ret) = self.stubs.get(&pc) { cpu.return_from_stub(&mut self.bus, ret); self.stub_hits += 1; return true; }',
     '        if let Some(&ret) = self.stubs.get(&pc) { cpu.return_from_stub(&mut self.bus, ret); self.stub_hits += 1; return true; }\n        if S::function_hook(cpu, &mut self.bus) { return true; }'),
    ('probe after the chip hook', M, '''        if let Some(name) = self.fn_probes.get(&pc) {
            let (args, ret) = (cpu.probe_args(&mut self.bus), cpu.return_address(&mut self.bus));
            eprintln!("[fn] i={} t={:.4}s c{} {}({}) ret={:#x}", cpu.insn_count(), self.bus.cycles() as f64 / S::CPU_HZ as f64, core, name, args, ret);
        }
        if S::function_hook(cpu, &mut self.bus) { return true; }''', '''        let hook = S::function_hook(cpu, &mut self.bus);
        if let Some(name) = self.fn_probes.get(&pc) {
            let (args, ret) = (cpu.probe_args(&mut self.bus), cpu.return_address(&mut self.bus));
            eprintln!("[fn] i={} t={:.4}s c{} {}({}) ret={:#x}", cpu.insn_count(), self.bus.cycles() as f64 / S::CPU_HZ as f64, core, name, args, ret);
        }
        if hook { return true; }'''),
    ('set never filled', M, '        self.hook_pcs.extend(', '        if false { self.hook_pcs.extend('),
    ('set not cleared before a rebuild', M, '        self.hook_pcs.clear();\n', ''),
    ('set without the chip hooks', M, 'self.hook_pcs.extend(self.stubs.keys().chain(S::function_hooks(&self.bus)).chain(', 'self.hook_pcs.extend(self.stubs.keys().chain('),
    ('set without the stubs', M, 'self.hook_pcs.extend(self.stubs.keys().chain(S::function_hooks(&self.bus))', 'self.hook_pcs.extend(S::function_hooks(&self.bus).iter()'),
    ('set without the probes', M, '.chain(self.fn_probes.keys()));', ');'),
    ('no rebuild in run_unmodeled', M, 'max_quantum) = if APPROXIMATE { self.approximate_jit_timing.unwrap() } else { (1, self.quantum as u32) };\n        self.rebuild_hooks();', 'max_quantum) = if APPROXIMATE { self.approximate_jit_timing.unwrap() } else { (1, self.quantum as u32) };'),
    ('no rebuild in run_until_cycle', M, '        self.refresh_irq();\n        self.rebuild_hooks();', '        self.refresh_irq();'),
    ('no rebuild in run_approximate_jit_frontiers', MD, 'let (cpi, quantum) = self.approximate_jit_timing.unwrap();\n        self.rebuild_hooks();', 'let (cpi, quantum) = self.approximate_jit_timing.unwrap();'),
]
for name, f, old, new in muts:
    p = repo / f; src = p.read_text()
    assert src.count(old) == 1, (name, src.count(old))
    if name == 'set never filled': new_src = src.replace(old, new).replace('.chain(self.fn_probes.keys()));', '.chain(self.fn_probes.keys())); }', 1)
    else: new_src = src.replace(old, new)
    p.write_text(new_src)
    try:
        cmd = ['-p', 'esp32', '--lib', '-j', '2', '--', '--test-threads=2', 'ble::tests::machine_'] if sys.argv[2:] == ['classic'] else ['-p', 'esp-soc', '--test', 'hook_set', '-j', '2', '--', '--test-threads=2']
        r = subprocess.run(['nice', '-n', '19', 'cargo', 'test', '--release'] + cmd, cwd=repo, capture_output=True, text=True)
    finally:
        p.write_text(src)
    failed = [l.split()[1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
    build = 'error[' in r.stderr
    print(f"{'killed' if r.returncode and not build else ('BUILD ERROR' if build else 'SURVIVED')}: {name}" + (f" ({', '.join(failed)})" if failed else ''), flush=True)
