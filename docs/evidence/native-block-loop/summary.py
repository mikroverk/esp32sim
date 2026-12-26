#!/usr/bin/env python3
"""summary.py PAIRS.txt [BASE]: per workload and binary, medians against BASE (default: the first seen), how many rounds it was slower, and whether counts, console and [irq] match."""
import collections, re, statistics as st, sys
v = collections.defaultdict(dict); fp = collections.defaultdict(set); order = []
for l in open(sys.argv[1]):
    m = re.match(r'(\d+) load=\S+ (\S+) (\S+) user=(\S+) hinsns=(\d+) hcycles=(\d+) \| (.*)', l)
    if not m: print('?', l.strip()); continue
    r, w, b, u, i, c, rest = m.groups(); v[w, b][int(r)] = (float(u), int(i), int(c)); fp[w].add(rest)
    if b not in order: order.append(b)
base = sys.argv[2] if len(sys.argv) > 2 else order[0]
for w in dict.fromkeys(k[0] for k in v):
    print(f'{w}: guest result', 'identical in every run' if len(fp[w]) == 1 else f'DIFFERS: {fp[w]}')
    for b in order:
        d, o = v.get((w, b)), v[w, base]
        if not d: continue
        rel = lambda j: 100 * (st.median(d[r][j] / o[r][j] for r in d if r in o) - 1)
        print(f"  {b:14} user {st.median(x[0] for x in d.values()):6.2f} s {rel(0):+6.1f}%   host insns {rel(1):+6.1f}%   cycles {rel(2):+6.1f}%   slower in {sum(d[r][2] > o[r][2] for r in d if r in o)}/{len(d)} (cycles)")
