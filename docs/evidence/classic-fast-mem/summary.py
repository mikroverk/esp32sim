#!/usr/bin/env python3
"""summary.py BASE FILE...: medians per workload and tag against BASE, slower pairs, and whether the guest's work is identical."""
import collections, re, statistics as st, sys
base = sys.argv[1]; d = collections.defaultdict(lambda: collections.defaultdict(dict)); work = collections.defaultdict(set)
for f in sys.argv[2:]:
    for l in open(f):
        m = re.match(r'(\d+) load=\S+ (\S+) (\S+) user=(\S+) hinsns=(\d+) hcycles=(\d+) \| (.*)', l)
        if m: d[m[2]][m[3]][(f, m[1])] = (float(m[4]), int(m[5]), int(m[6])); work[m[2]].add(m[7])
for w, t in d.items():
    for tag, v in t.items():
        med = [st.median(x[i] for x in v.values()) for i in range(3)]
        if tag == base: b, bm = v, med; print(f'{w:15} {tag:8} user {med[0]:.2f}s hinsns {med[1]/1e9:.2f}G cycles {med[2]/1e9:.2f}G   work identical: {len(work[w]) == 1}')
    for tag, v in t.items():
        if tag == base: continue
        med = [st.median(x[i] for x in v.values()) for i in range(3)]; k = [k for k in v if k in b]
        print(f'{"":15} {tag:8} user {med[0]:.2f}s ({100*(med[0]/bm[0]-1):+.1f}%) hinsns {100*(med[1]/bm[1]-1):+.1f}% cycles {100*(med[2]/bm[2]-1):+.1f}%   slower {sum(v[i][0] > b[i][0] for i in k)}/{len(k)} (cycles {sum(v[i][2] > b[i][2] for i in k)}/{len(k)})')
