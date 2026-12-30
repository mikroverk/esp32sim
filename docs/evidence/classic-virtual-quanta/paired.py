#!/usr/bin/env python3
"""paired.py BASE FILE...: per workload and tag the median over the rounds of (tag / BASE - 1) of user CPU, host cycles and host
instructions, with the quartiles of user CPU and the number of slower rounds; a round's runs are neighbours in time."""
import collections, re, statistics as st, sys
base, d, work = sys.argv[1], collections.defaultdict(dict), collections.defaultdict(set)
for f in sys.argv[2:]:
    for l in open(f):
        m = re.match(r'(\d+) load=\S+ (\S+) (\S+) user=(\S+) hinsns=(\d+) hcycles=(\d+) \| (.*)', l)
        if m: d[m[2], f, m[1]][m[3]] = (float(m[4]), int(m[6]), int(m[5])); work[m[2]].add(m[7])
for w in work:
    rounds = [v for k, v in d.items() if k[0] == w and base in v]
    for t in sorted({t for v in rounds for t in v} - {base}):
        r = [[v[t][i] / v[base][i] - 1 for i in range(3)] for v in rounds if t in v]
        u, c, h = ([x[i] for x in r] for i in range(3)); q = st.quantiles(u, n=4) if len(u) > 1 else [u[0]] * 3
        print(f'{w:18} {t:7} user {st.median(u):+6.1%} (quartiles {q[0]:+.1%} {q[2]:+.1%})  cycles {st.median(c):+6.1%}  host insns {st.median(h):+5.1%}  slower {sum(x > 0 for x in u)}/{len(u)}  same work {len(work[w]) == 1}')
