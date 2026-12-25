#!/usr/bin/env python3
"""analyze.py PROFILE.json.gz BINARY: share of samply samples spent in the machine's hook test.
Every stack address in BINARY is resolved with its inline frames (`atos -i`, `c++filt`). A sample
counts as "lookup" when, walking from the leaf, a hook-test frame (the slice binary search, the machine's `hooked`, the soc's function_hook, the BLE
intercept, std's HashMap/SipHash) appears before the first `Machine::step_blocks`/`step_core` frame,
with no CPU execution frame (`Core::run`, `exec_insn`) in between. Prints the share of all samples
(JIT code included, which has no symbols) and the top leaf functions."""
import gzip, json, subprocess, sys, collections, re
prof, binary = sys.argv[1], sys.argv[2]
p = json.load(gzip.open(prof))
t = p['threads'][0]
ft, st, rt = t['frameTable'], t['stackTable'], t['resourceTable']
func_res = t['funcTable']['resource']; libs = p['libs']; base = binary.split('/')[-1]
def mine(f):
    r = func_res[ft['func'][f]]
    return r is not None and r >= 0 and rt['lib'][r] is not None and libs[rt['lib'][r]]['name'] == base
w = t['samples'].get('weight') or [1] * t['samples']['length']
addrs = set(); samples = collections.Counter()
for s, wt in zip(t['samples']['stack'], w):
    if s is None: continue
    samples[s] += wt
    while s is not None:
        f = st['frame'][s]
        if mine(f): addrs.add(ft['address'][f])
        s = st['prefix'][s]
addrs = sorted(addrs)
names = {}
for k in range(0, len(addrs), 4000):
    chunk = addrs[k:k + 4000]
    out = subprocess.run(['atos', '-i', '-o', binary, '-l', '0x100000000'] + [hex(0x100000000 + a) for a in chunk], capture_output=True, text=True).stdout
    out = subprocess.run(['c++filt'], input=out, capture_output=True, text=True).stdout
    blocks = out.strip('\n').split('\n\n')
    assert len(blocks) == len(chunk), (len(blocks), len(chunk))
    for a, b in zip(chunk, blocks): names[a] = [re.sub(r' \(in [^)]*\).*', '', l) for l in b.split('\n')]
hook = re.compile(r'binary_search|ble::vhci::hit|esp32c6::ble::hit|Machine<[^>]*>>::hooked|function_hook|ble::intercept|vhci::intercept|core::hash::sip|hash_one|build_hasher|hashbrown::|HashMap<')
step = re.compile(r'Machine<[^>]*>>::(step_blocks|step_core)|Machine>::(step_blocks|step_core)')
cpu = re.compile(r'Core>::run|as emu_core::core::Core>::run|exec::exec_insn|block::run')
total = sum(samples.values()); look = 0; tops = collections.Counter(); native = 0
for s, wt in samples.items():
    chain = []; leafmine = None; x = s
    while x is not None:
        f = st['frame'][x]
        if mine(f):
            if leafmine is None: leafmine = len(chain) == 0
            chain += names[ft['address'][f]]
        else: chain.append('?')
        x = st['prefix'][x]
    if chain and chain[0] != '?': native += wt; tops[re.sub(r'<[^<>]*>', '', chain[0])[:100]] += wt
    hi = next((i for i, n in enumerate(chain) if hook.search(n)), None)
    sj = next((i for i, n in enumerate(chain) if step.search(n)), None)
    if hi is not None and sj is not None and hi < sj and not any(cpu.search(n) for n in chain[hi:sj]): look += wt
print(f'samples={total} leaf-in-binary={native} hook-test={look} ({100*look/total:.2f}% of all samples)')
for c, n in tops.most_common(int(sys.argv[3]) if len(sys.argv) > 3 else 15): print(f'  {n:6d} {100*n/total:5.2f}%  {c}')
