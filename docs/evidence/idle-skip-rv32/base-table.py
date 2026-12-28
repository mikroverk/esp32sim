"""base-table.py FILE: medians of `base.sh` output: host CPU ms per emulated second between the two lengths."""
import re, sys, statistics as st, collections
d = collections.defaultdict(lambda: collections.defaultdict(list))
for l in open(sys.argv[1]):
    m = re.match(r'\d+ (\S+) seconds=(\d+) user=(\S+)', l)
    if m: d[m[1]][int(m[2])].append(float(m[3]))
for w, by in d.items():
    (a, x), (b, y) = sorted(by.items())
    assert len(x) == len(y)
    print(f"{w}: {1000 * (st.median(y) - st.median(x)) / (b - a):.0f} ms, {len(x)} runs each")
