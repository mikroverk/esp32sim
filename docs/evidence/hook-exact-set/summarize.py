#!/usr/bin/env python3
"""summarize.py CAMPAIGN.txt: per workload, the median user CPU of main and branch, the change, the
pairs in which the branch was slower, the median paired difference and whether every run's counts
and hashes (instructions, exceptions, interrupts, console, [irq] table, [ble] lines) are identical."""
import sys, re, statistics, collections
runs = collections.defaultdict(lambda: collections.defaultdict(dict)); outs = collections.defaultdict(set); loads = []
for line in open(sys.argv[1]):
    m = re.match(r'(\d+) (\S+) load=(\S+) \S+ (main|branch) user=(\S+) \| (.*)', line)
    if not m: continue
    r, spec, load, tag, user, rest = m.groups()
    runs[spec][tag][int(r)] = float(user); outs[spec].add(rest); loads.append(float(load))
print('| Workload | Emulated s | main median | branch median | Change | Branch slower | Median paired diff | Outputs identical |')
print('| --- | --- | --- | --- | --- | --- | --- | --- |')
for spec, d in runs.items():
    name, secs = spec.split(':')
    pairs = sorted(set(d['main']) & set(d['branch']))
    a, b = statistics.median(d['main'].values()), statistics.median(d['branch'].values())
    diff = statistics.median(d['branch'][r] - d['main'][r] for r in pairs)
    slower = sum(d['branch'][r] > d['main'][r] for r in pairs)
    print(f"| {name} | {secs} | {a:.3f} | {b:.3f} | {100 * (b / a - 1):+.1f}% | {slower}/{len(pairs)} | {diff:+.3f} | {'yes' if len(outs[spec]) == 1 else 'NO'} |")
print(f'\n1-minute load average before each run: {min(loads):.2f} to {max(loads):.2f}, median {statistics.median(loads):.2f}')
