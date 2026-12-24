#!/usr/bin/env python3
"""census-table.py DIR: summary of the census outputs in DIR (both cores together)."""
import re, sys, collections, pathlib
MEMOPS = {'L8ui','L16ui','L16si','L32i','L32iN','L32r','L32ai','S8i','S16i','S32i','S32iN','S32ri'}
top = int(sys.argv[2]) if len(sys.argv) > 2 else 15
for chip in ('classic', 's3'):
    for wl in ('crypto', 'http', 'gatt', 'busy'):
        t = (pathlib.Path(sys.argv[1]) / f'{chip}-{wl}-census.err').read_text()
        tot = collections.Counter(); ops = {k: collections.Counter() for k in ('h_exec', 'interp', 'run', 'last')}; mem = collections.Counter(); sr = collections.Counter(); ov = [0, 0]; ex = [0] * 5
        for l in t.splitlines():
            if not l.startswith('[census]'): continue
            if 'native-dispatched' in l:
                for k, v in re.findall(r'([a-z_-]+)=(\d+)', l): tot[k] += int(v)
                ex = [a + int(b) for a, b in zip(ex, re.search(r'trap_pre\)=\[([^]]*)', l)[1].split(','))]
                ov = [a + int(b) for a, b in zip(ov, re.search(r'yes\)=\[([^]]*)', l)[1].split(','))]
            elif m := re.match(r'\[census\] (h_exec|interp|run|last) core=\d n=(\d+) op=(\S+)', l): ops[m[1]][m[3]] += int(m[2])
            elif m := re.match(r'\[census\] mem core=\d n=(\d+) (read|write)\d+ region=(\S+)', l): mem[m[2] + ' ' + m[3]] += int(m[1])
            elif m := re.match(r'\[census\] sr n=(\d+) (\S+ \d+)', l): sr[m[2]] += int(m[1])
        n = tot['native-dispatched'] + tot['interp']; hx = tot['h_exec']; mh = tot['mem-helpers']; mi = sum(v for k, v in ops['run'].items() if k in MEMOPS)
        p = lambda x: f'{100 * x / n:.2f}%'
        print(f"\n## {chip}-{wl}: {n/1e6:.1f} M insns; inline {p(n - hx - tot['interp'] - mh)}, memory helper {p(mh)} ({100*mh/max(mi,1):.1f}% of {p(mi)} loads/stores), H_EXEC {p(hx)}, block interpreter {p(tot['interp'])}; {n/tot['dispatches']:.2f} insns/dispatch; overflow helper {p(sum(ov))} (taken {p(ov[1])}); exits end/left/trap/cut/trap_pre {[f'{100*e/sum(ex):.1f}%' for e in ex]}")
        print('H_EXEC:', ', '.join(f'{k} {p(v)}' for k, v in ops['h_exec'].most_common(top)))
        print('SR:', ', '.join(f'{k} {p(v)}' for k, v in sr.most_common(8)))
        print('mem helpers:', ', '.join(f'{k} {100*v/max(mh,1):.1f}%' for k, v in mem.most_common(8)))
        print('interp:', ', '.join(f'{k} {v}' for k, v in ops['interp'].most_common(5)) or 'none')
