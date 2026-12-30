#!/usr/bin/env python3
"""split-perf.py BINARY ROUNDS PERF_DATA: CPU split of leaf samples (perf, x86-64), the same buckets as split.py; addr2line -i."""
import collections, re, subprocess, sys
binary, rounds, data = sys.argv[1], float(sys.argv[2]), sys.argv[3]
src = open(__file__.replace('split-perf', 'split')).read(); exec(src[src.index("B = [('decode"):src.index("c = collections")].replace("('mem helper', r'h_read|h_write')", "('mem helper', r'h_read|h_write|load|store|SocBus::memory')"))
raw = subprocess.run(['perf', 'script', '-i', data, '-G', '-F', 'ip,sym,symoff,dso,period', '--show-mmap-events'], capture_output=True, text=True).stdout
base = None; ips = []
for l in raw.splitlines():
    if 'PERF_RECORD_MMAP' in l:
        m = re.search(r'\[(0x[0-9a-f]+)\((0x[0-9a-f]+)\) @ (0x[0-9a-f]+|0) .* r-xp (\S+)', l)
        if m and m[4].endswith('/esp32sim'): base = (int(m[1], 16), int(m[2], 16), int(m[3], 16))
        continue
    m = re.match(r'\s*(\d+)\s+([0-9a-f]+)\s+(.*)', l)
    if m: ips.append((int(m[1]), int(m[2], 16), m[3]))
hdr = subprocess.run(['readelf', '-lW', binary], capture_output=True, text=True).stdout
seg = [tuple(int(x, 16) for x in re.findall(r'0x[0-9a-f]+', l)[:3]) for l in hdr.splitlines() if 'LOAD' in l and 'R E' in l][0]
def va(ip): return ip - base[0] + base[2] - seg[0] + seg[1]
mine = sorted({va(ip) for _, ip, _ in ips if base[0] <= ip < base[0] + base[1]})
o = subprocess.run(['addr2line', '-aifCe', binary], input='\n'.join(hex(a) for a in mine), capture_output=True, text=True).stdout; inl = {}; cur = None
for l in o.splitlines():
    if re.match(r'0x[0-9a-f]+$', l): cur = inl.setdefault(int(l, 16), [])
    else: cur.append(l)
c = collections.Counter(); tot = 0; oth = collections.Counter()
for per, ip, rest in ips:
    tot += per
    if base[0] <= ip < base[0] + base[1]:
        fs = inl[va(ip)][0::2]; b = next((k for x in fs for k, r in B if r.search(x)), None)
        if not b: oth[fs[-1][:80]] += per
    else: b = 'guest code (JIT)' if '//anon' in rest or 'unknown' in rest or 'memfd' in rest else 'libc'
    c[b or 'other'] += per
print(f"{data.split('/')[-1]}: {len(ips)} samples, {tot/1e9:.2f} G cycles, {tot/rounds:.0f} cycles per busy round")
for k, v in c.most_common(): print(f'  {k:30} {100*v/tot:5.1f}%  {v/rounds:6.1f} cycles/round')
print('   other:', [(k, f'{100*v/tot:.1f}%') for k, v in oth.most_common(4)])
