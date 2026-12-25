#!/usr/bin/env python3
"""EX285: CPU time of RV32 workloads for several builds or settings, in alternating rounds.

  bench.py --roms DIR --fw DIR [--images DIR] --arm NAME=BIN[,VAR=VALUE][,--flag]... \
           [--workloads a,b] [--rounds N] [--scale F]

--fw is web/wasm/fw/public, --images the directory of ESP-IDF builds (README.md). The order of
the arms rotates every round. One line per run: workload, round, arm, user seconds, host
instructions (macOS; 0 elsewhere), exit status, emulated work (the instruction and interrupt counts of
the end-of-run report), SHA-256 prefixes of the console and of the report without the JIT's own
line, load average. Exits with 1 when two runs of a workload differ in emulated work."""
import argparse, hashlib, os, platform, re, resource, subprocess, sys, tempfile, time

p = argparse.ArgumentParser()
p.add_argument("--roms", required=True); p.add_argument("--fw", required=True); p.add_argument("--images")
p.add_argument("--arm", action="append", required=True); p.add_argument("--workloads")
p.add_argument("--print", action="store_true", help="print the first arm's command and stop"); p.add_argument("--rounds", type=int, default=5); p.add_argument("--scale", type=float, default=1.0)
a = p.parse_args()

ROM = {"c3": "esp32c3_rev3_rom.elf", "c6": "esp32c6_rev0_rom.elf", "p4": "esp32p4_rev0_rom.elf",
       "p4r3": "esp32p4_rev300_rom.elf", "s31": "esp32s31_rev0_rom.elf"}

def base(chip, rom=None):
    return ["--chip", chip, "--boot", "rom", "--rom", f"{a.roms}/{ROM[rom or chip]}", "--no-dump"]
def fw(boot, pt, app, mb=4):
    return ["--flash-mb", str(mb), "--bootloader", f"{a.fw}/{boot}", "--ptable", f"{a.fw}/{pt}", "--app", f"{a.fw}/{app}"]
def idf(d, app, mb=4):
    b = f"{a.images}/{d}/build"
    return ["--flash-mb", str(mb), "--bootloader", f"{b}/bootloader/bootloader.bin",
            "--ptable", f"{b}/partition_table/partition-table.bin", "--app", f"{b}/{app}.bin"]
def ble(chip, d):
    return base(chip) + idf(d, "gatt_server_demos") + ["--elf", f"{a.images}/{d}/build/gatt_server_demos.elf", "--ble"]
WIFI = ["--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none,epoch=1700000000"]

# name: (arguments, emulated seconds; None = run to the end of the benchmark)
W = {}
for c in ("c3", "c6", "p4"):
    W[f"{c}-hello"] = (base(c) + fw(f"{c}-hello-bootloader.bin", f"{c}-hello-ptable.bin", f"{c}-hello_world.bin", 2 if c == "p4" else 4), 30)
W["s31-mosaico"] = (base("s31") + fw("s31-mosaico-demo-bootloader.bin", "s31-mosaico-demo-ptable.bin", "s31-mosaico-demo.bin", 16) + ["--board", "mosaico"], 6)
if os.path.exists(f"{a.fw}/p4-scintilla-lcd35.bin"):   # tools/fetch-p4-firmware.sh
    W["p4-scintilla"] = (base("p4", "p4r3") + fw("p4-scintilla-lcd35-bootloader.bin", "p4-scintilla-lcd35-ptable.bin", "p4-scintilla-lcd35.bin", 16) + ["--board", "waveshare-p4-lcd35", "--psram-mb", "32"], 6)
for c in ("c3", "c6"):
    W[f"{c}-crypto-tls"] = (base(c) + fw(f"{c}-crypto-tls-bootloader.bin", f"{c}-crypto-tls-ptable.bin", f"{c}-crypto-tls.bin") + ["--wifi", "ssid=esp32sim,psk=esp32sim-pass", "--net", "none"], 10)
    W[f"{c}-wifi-station"] = (base(c) + fw(f"{c}-wifi-bootloader.bin", f"{c}-wifi-ptable.bin", f"{c}-wifi_station.bin") + WIFI, 10)
    W[f"{c}-station-hostfwd"] = (W[f"{c}-wifi-station"][0][:-2] + ["--net", "nat,epoch=1700000000", "--hostfwd", "tcp:127.0.0.1:18089-:80"], 10)
flood = os.path.join(tempfile.gettempdir(), "rv32-flood.txt")
with open(flood, "w") as f:   # one connection, then a 20-byte Write Command every 10 ms to the end of the run
    f.write("0.5 ble connect\n")
    for k in range(900): f.write(f"{1 + k / 100:.4f} ble write-cmd 0x002a {''.join(f'{(k + i) & 255:02x}' for i in range(20))}\n")
if a.images:
    for c in ("c3", "c6"):
        W[f"{c}-http"] = (base(c) + idf(f"http_request-esp32{c}", "http_request") + WIFI, 20)
        W[f"{c}-gatt"] = (ble(c, f"gatt_server-esp32{c}"), 30)
        W[f"{c}-gatt-flood"] = (ble(c, f"gatt_server-esp32{c}") + ["--script", flood], 10)
    for c in ("c3", "c6", "p4"):
        W[f"{c}-coremark"] = (base(c, "p4r3" if c == "p4" else None) + idf(f"coremark-esp32{c}", "coremark_bench") + ["--exit-on", "CPU frequency", "--max-seconds", "120"], None)

def arm(s):
    name, rest = s.split("=", 1); parts = rest.split(","); env, flags = {}, []
    for x in parts[1:]:
        if x.startswith("--"): flags.append(x)
        else: k, v = x.split("=", 1); env[k] = v
    return name, parts[0], env, flags
arms = [arm(s) for s in a.arm]
MAC = platform.system() == "Darwin"

bad = False
for wl in (a.workloads.split(",") if a.workloads else W):
    args, secs = W[wl]
    if secs: args = args + ["--max-seconds", f"{secs * a.scale:g}"]
    if a.print: print(" ".join([arms[0][1]] + args)); continue
    seen = None
    for r in range(a.rounds):
        for j in range(len(arms)):
            name, binary, env, flags = arms[(j + r) % len(arms)]
            cmd = [binary] + args + flags
            if MAC: cmd = ["/usr/bin/time", "-l"] + cmd
            e = {k: v for k, v in os.environ.items() if not k.startswith("RV32_JIT")}; e.update(env)
            load = os.getloadavg()[0]
            u0 = resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime
            res = subprocess.run(cmd, env=e, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            user = resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime - u0
            err = res.stderr.decode(errors="replace"); insns = 0
            if MAC:
                m = re.search(r"(\d+)\s+instructions retired", err); insns = int(m[1]) if m else 0
                err = re.split(r"\n +[\d.]+ real +[\d.]+ user", err)[0]
            # keep the guest's side of the report: not the host's speed, nor the block and JIT counts
            rep = re.sub(r" in \S+ wall = [\d.]+ Minsn/s", "", err)
            rep = "\n".join(l for l in rep.splitlines() if l and not l.startswith("[emu] blocks:"))
            m = re.search(r"(\d+) insns.*?(\d+) exceptions, (\d+) interrupts", rep)
            work = "insns={} exc={} irq={}".format(*m.groups()) if m else "none"
            # a build with idle-skip-rv32/census.patch also reports the instructions executed and a hash of every trap
            m = re.search(r"\[census\] executed (\[.*?\]).*?trap_hash (\w+)", rep)
            if m: work += f" executed={m[1].replace(' ', '')} traps={m[2]}"
            jit = re.search(r"jit: (\d+) compiled, (\d+) KB", err)
            jit = f"{jit[1]}/{jit[2]}KB" if jit else "-"
            out = hashlib.sha256(res.stdout).hexdigest()[:12]; reph = hashlib.sha256(rep.encode()).hexdigest()[:12]
            key = (res.returncode, work, out, reph)
            if seen is None: seen = key
            mark = "" if key == seen else " DIFFERS"
            bad |= key != seen
            print(f"{wl} {r + 1} {name} user={user:.3f} host_insns={insns} rc={res.returncode} jit={jit} {work} out={out} report={reph} load={load:.1f}{mark}", flush=True)
sys.exit(bad)
