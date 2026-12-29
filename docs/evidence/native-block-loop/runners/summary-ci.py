#!/usr/bin/env python3
"""summary-ci.py BASE:BIN[,BASE:BIN...] FILE...: median of the per-round user-time ratios BIN / BASE, its quartiles, and the
rounds in which BIN was slower; whether the guest results agree over all files."""
import collections, re, statistics as st, sys
v = {}; fp = collections.defaultdict(set); loads = []
for f in sys.argv[2:]:
    for l in open(f):
        m = re.match(r'(\d+) (\S+) (\S+) user=(\S+) sys=\S+ \| (.*)', l)
        if not m: continue
        r, w, b, u, rest = m.groups(); v[f, r, w, b] = float(u); fp[w].add(rest)
        if w not in loads: loads.append(w)
for w in loads: print(f'{w}: guest result', 'identical in every run' if len(fp[w]) == 1 else f'DIFFERS: {fp[w]}')
for pair in sys.argv[1].split(','):
    a, b = pair.split(':'); print(f'\n| {b} against {a} | user s | change | quartiles | slower |\n|---|---:|---:|---:|---:|')
    for w in loads:
        q = [(v[k], v[k[0], k[1], w, b]) for k in v if k[2:] == (w, a) and (k[0], k[1], w, b) in v]
        if not q: continue
        d = [100 * (y / x - 1) for x, y in q]; lo, mid, hi = st.quantiles(d, n=4) if len(d) > 1 else d * 3
        print(f'| {w} | {st.median(x for x, _ in q):.2f} -> {st.median(y for _, y in q):.2f} | {mid:+.1f} % | {lo:+.1f} to {hi:+.1f} | {sum(x > 0 for x in d)}/{len(d)} |')
