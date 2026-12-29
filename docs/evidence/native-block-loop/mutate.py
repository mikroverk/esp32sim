#!/usr/bin/env python3
"""mutate.py TREE: drop each exit condition of `run_blocks` in TREE (a scratch copy), run the tests that cover it,
restore the file. A test that never ends is stopped after 100 s and counts as a failure."""
import os, pathlib, re, signal, subprocess, sys
tree = pathlib.Path(sys.argv[1]); p = tree / 'xtensa-lx7/src/block.rs'; src = p.read_text()
at = src.index('pub fn run_blocks'); end = src.index('\n}\n', at); body = src[at:end]
muts = [
 ('none', '', ''),
 ('a trap does not end the run', 'trap.is_some() || ', ''),
 ('block_break ignored', ' || bus.block_break()', ''),
 ('a deferred access ignored', ' || bus.deferred()', ''),
 ('a sleeping core ignored', ' || cpu.waiting', ''),
 ('stub and probe addresses ignored', 'cpu.boundary_bloom & pc_bit(cpu.pc) != 0', 'false'),
 ('block observers ignored', 'cpu.blocks.observed || ', ''),
 ('approximate timing ignored', ' || cpu.approximate_timing', ''),
 ('priced control flow ignored', ' || cpu.price_control', ''),
]
suites = [['-p', 'xtensa-lx7', '--test', 'block_loop', '--test', 'pricing'], ['-p', 'xtensa-lx7', '--test', 'jit_differential', 'consecutive'],
          ['-p', 'esp32s3', '--test', 'approximate_timing', '--test', 'virtual_stops', '--test', 'machine']]
for name, old, new in muts:
    assert name == 'none' or body.count(old) == 1, (name, body.count(old))
    p.write_text(src[:at] + (body.replace(old, new) if old else body) + src[end:]); failed = []
    try:
        for s in suites:
            subprocess.run(['cargo', 'test', '--release', '-j', '3', '--no-run', *s], cwd=tree, check=True, capture_output=True)
            r = subprocess.Popen(['cargo', 'test', '--release', '-j', '3', '--no-fail-fast', *s], cwd=tree, env=os.environ | {'ESP32SIM_VQ_NATIVE': '1'},
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
            try: out, _ = r.communicate(timeout=100)
            except subprocess.TimeoutExpired: os.killpg(r.pid, signal.SIGKILL); out, _ = r.communicate(); failed.append('a test never ends in ' + s[1])
            failed += re.findall(r'^test (\S+) \.\.\. FAILED', out, re.M)
    finally: p.write_text(src)
    print(f'{name}: ' + (', '.join(failed) if failed else 'all pass'), flush=True)
