# summarize.py LOG...: one row per probe case (baud, thr, h3, en, n, gap, mode) with, over the runs: the number of
# TOUT rises seen, the first rise in bit times after the last byte reached the FIFO (min..max), and the FIFO count then.
import re, sys, collections
for path in sys.argv[1:]:
    rows = collections.OrderedDict()
    head = ""
    for line in open(path, errors="replace"):
        if line.startswith("PROBE"): head = line.strip()
        if not line.startswith("R "): continue
        kv = dict(re.findall(r"(\S+?)=(\[[^\]]*\]|\S+)", line[2:]))
        key = (kv["case"], kv["baud"], kv["thr"], kv["h3"], kv["en"], kv["n"], kv["gap"], kv["mode"])
        first = [int(x) for x in kv["tout@lastrx"].strip("[]").split(",") if x]
        fifo = [int(x) for x in kv["tout_fifo"].strip("[]").split(",") if x]
        r = rows.setdefault(key, {"ntout": [], "first": [], "fifo": [], "end": []})
        r["ntout"].append(int(kv["ntout"])); r["end"].append(kv["end_cnt"])
        if first: r["first"].append(first[0] / 100); r["fifo"].append(fifo[0])
    print(f"## {path}\n{head}\n")
    print("| case | baud | thr | h3 | en | bytes | gap | mode | TOUT rises (per run) | first TOUT after last byte, bit times | FIFO at first TOUT |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    for k, r in rows.items():
        f = r["first"]
        rng = f"{min(f):.2f}..{max(f):.2f}" if f else "none"
        print(f"| {' | '.join(k)} | {','.join(map(str, r['ntout']))} | {rng} | {','.join(map(str, sorted(set(r['fifo'])))) or '-'} |")
    print()
