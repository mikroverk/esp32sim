#!/usr/bin/env python3
"""table.py [--samples] FILE...: medians of bench.py's output, or of a samples file, per CPU model and workload.

Every arm is compared with `main` of the same jobs: the change of the median user time, and in how many pairs of one round
it was slower. `# <CPU model>` starts a job. --samples prints the user times alone, a line per job, workload and
arm in round order: the form kept here. A run that failed or did other work than the first one is counted."""
import collections, re, statistics as S, sys
args = sys.argv[1:]; samples = "--samples" in args
t, jobs, bad, raw, n, cpu = collections.defaultdict(dict), [], 0, 0, -1, None
for f in (a for a in args if a != "--samples"):
    for l in open(f):
        w = l.split()
        if l.startswith("# ") and "exit nonzero" not in l:
            n += 1; cpu = re.sub(r"\(R\)|\(TM\)| \d+-Core Processor| CPU @.*", "", l[2:]).strip(); jobs.append(cpu)
        elif len(w) > 5 and w[1].isdigit() and w[3].startswith("user="):      # bench.py's line
            raw += 1; bad += "DIFFERS" in l or " rc=0 " not in l
            t[cpu, w[0], w[2]][n, int(w[1])] = float(w[3][5:])
        elif len(w) > 2 and re.fullmatch(r"[\d.]+", w[2]):                    # workload, arm, times
            for r, v in enumerate(w[2:]): t[cpu, w[0], w[1]][n, r + 1] = float(v)
if samples:
    for j, c in enumerate(jobs):
        print(f"# {c}")
        for (cc, wl, a), v in t.items():
            r = [v[k] for k in sorted(v) if k[0] == j]
            if r: print(wl, a, *(f"{x:.3f}" for x in r))
    sys.exit()
arms = list(dict.fromkeys(a for _, _, a in t))
print(f"{sum(map(len, t.values()))} runs" + (f", {bad} of {raw} with another result or a failure" if raw else ""))
for cpu in sorted(set(jobs)):
    print(f"\n{cpu} ({jobs.count(cpu)} jobs)\n\n| workload | main s | " + " | ".join(a for a in arms if a != "main") + " |\n|" + "---|" * (len(arms) + 1))
    for wl in dict.fromkeys(w for c, w, _ in t if c == cpu):
        m = t[cpu, wl, "main"]; row = [f"{S.median(m.values()):.2f}"]
        for a in arms:
            if a == "main": continue
            v = t[cpu, wl, a]; both = [k for k in v if k in m]    # an arm may be in some of the jobs only
            if not both: row.append("-"); continue
            row.append(f"{(S.median(v[k] for k in both) / S.median(m[k] for k in both) - 1) * 100:+.1f}% ({sum(v[k] > m[k] for k in both)}/{len(both)})")
        print(f"| {wl} | " + " | ".join(row) + " |")
