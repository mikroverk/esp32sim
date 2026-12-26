#!/usr/bin/env python3
"""pairs-ci.py ROUNDS "BIN ..." WORKLOAD:SECONDS...: alternating runs, one at a time, the order rotated each round.
User CPU time from wait4 (microseconds; a hosted runner has no hardware counters). Needs the variables of wl.sh
(classic-fast-mem), $WL (its path) and binaries in bin/NAME/. One line per run: round, workload, binary, user and system
seconds, the stop line, SHA-256 prefixes of the console and the [irq] table."""
import hashlib, os, re, subprocess, sys, tempfile
rounds, bins, loads = int(sys.argv[1]), sys.argv[2].split(), [w.split(':') for w in sys.argv[3:]]
cmd = {w: subprocess.check_output(['bash', os.environ['WL'], w], text=True).split() for w, _ in loads}
def run(w, s, b):
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        p = subprocess.Popen([f'bin/{b}/{cmd[w][0]}', *cmd[w][1:], '--max-seconds', s, '--no-dump'], stdin=subprocess.DEVNULL, stdout=out, stderr=err)
        _, st, ru = os.wait4(p.pid, 0); p.returncode = st
        out.seek(0); err.seek(0); o, e = out.read(), err.read().decode(errors='replace')
    if st: sys.exit(f'{w} {b}: status {st}\n{e[-2000:]}')
    stop = re.sub(r' in [0-9.]+s wall = [0-9.]+ Minsn/s', '', re.search(r'stop: .*', e).group(0))
    irq = re.search(r'^\[irq\].*?(?=^$|\Z)', e, re.M | re.S)
    h = lambda x: hashlib.sha256(x).hexdigest()[:12]
    return f'user={ru.ru_utime:.4f} sys={ru.ru_stime:.4f} | {stop} | console={h(o)} irq={h(irq.group(0).encode() if irq else b"")}'
for r in range(rounds):
    for w, s in loads:
        for j in range(len(bins)):
            b = bins[(j + r) % len(bins)]
            print(r, w, b, run(w, s, b), flush=True)
