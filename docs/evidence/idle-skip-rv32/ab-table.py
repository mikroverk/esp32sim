"""ab-table.py FILE...: medians of `ab.sh` output, as the README's table; checks that both builds printed the same."""
import re, sys, statistics as st, collections
d = collections.defaultdict(dict); out = collections.defaultdict(set)
for path in sys.argv[1:]:
    for l in open(path):
        m = re.match(r'(\d+) (\S+) (\d+)s (main|branch) user=(\S+) (.*)', l)
        if m: d[m[2], m[3]].setdefault(int(m[1]), {})[m[4]] = float(m[5]); out[m[2], m[3]].add(m[6])
print('| Workload | Seconds | main median | branch median | Change | Branch slower |\n| --- | --- | --- | --- | --- | --- |')
for (w, s), pairs in d.items():
    a = [p['main'] for p in pairs.values()]; b = [p['branch'] for p in pairs.values()]
    assert len(a) == len(b) >= 7 and len(out[w, s]) == 1, (w, out[w, s])
    x, y = st.median(a), st.median(b)
    print(f"| `{w}` | {s} | {x:.2f} | {y:.2f} | {100*(y/x-1):+.1f} % | {sum(j > i for i, j in zip(a, b))}/{len(a)} |")
