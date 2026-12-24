#!/usr/bin/env python3
"""mutate.py REPO: apply each mutation of the chips' exact hook test to the tree, run the tests that
cover it (esp-soc `vhci::tests`, the classic ESP32's `ble::tests::machine_`, the C6's `hooks_are_`),
restore. Prints one line per mutation: killed (a test failed, which ones) or SURVIVED."""
import subprocess, sys, pathlib
repo = pathlib.Path(sys.argv[1])
V = 'esp-soc/src/ble/vhci.rs'; C6 = 'esp32c6/src/ble.rs'
SORT = '        next.hooks = next.kinds.keys().copied().collect();\n        next.hooks.sort_unstable();\n'
muts = [
    ('VHCI: hooks left unsorted', V, SORT, '        next.hooks = next.kinds.keys().copied().collect();\n'),
    ('VHCI: one hook left out', V, SORT, '        next.hooks = next.kinds.keys().copied().skip(1).collect();\n        next.hooks.sort_unstable();\n'),
    ('VHCI: intercept tests pc & !3', V, 'bus.ble().hooks.binary_search(&cpu.pc()).is_ok()', 'bus.ble().hooks.binary_search(&(cpu.pc() & !3)).is_ok()'),
    ('VHCI: no exact test (map only, as on main)', V, 'bus.ble().hooks.binary_search(&cpu.pc()).is_ok() && hit(', 'hit('),
    ('C6: hooks left unsorted', C6, SORT, '        next.hooks = next.kinds.keys().copied().collect();\n'),
    ('C6: one hook left out', C6, SORT, '        next.hooks = next.kinds.keys().copied().skip(1).collect();\n        next.hooks.sort_unstable();\n'),
    ('C6: intercept tests pc & !3', C6, 'bus.ble.hooks.binary_search(&cpu.pc).is_ok()', 'bus.ble.hooks.binary_search(&(cpu.pc & !3)).is_ok()'),
    ('C6: no exact test (map only, as on main)', C6, 'bus.ble.hooks.binary_search(&cpu.pc).is_ok() && hit(', 'hit('),
]
tests = [['-p', 'esp-soc', '--lib', '--', 'vhci::tests'], ['-p', 'esp32', '--lib', '--', 'ble::tests::machine_'], ['-p', 'esp32c6', '--lib', '--', 'ble::tests::hooks_are_']]
for name, f, old, new in muts:
    p = repo / f; src = p.read_text()
    assert src.count(old) == 1, (name, src.count(old))
    p.write_text(src.replace(old, new))
    failed, build = [], False
    try:
        for t in tests:
            r = subprocess.run(['nice', '-n', '19', 'cargo', 'test', '--release', '-j', '2'] + t[:-2] + ['--', '--test-threads=2', t[-1]], cwd=repo, capture_output=True, text=True)
            build |= 'error[' in r.stderr
            failed += [l.split()[1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
    finally:
        p.write_text(src)
    print(f"{'BUILD ERROR' if build else ('killed' if failed else 'SURVIVED')}: {name}" + (f" ({', '.join(failed)})" if failed else ''), flush=True)
