#!/usr/bin/env python3
"""split.py DSYM ROUNDS PROFILE.json.gz: CPU split of a samply profile by innermost known inline frame (atos -i).
ROUNDS (busy rounds of the run, from the census) turns shares into host ns per round."""
import collections, gzip, json, re, subprocess, sys
dsym, rounds, path = sys.argv[1], float(sys.argv[2]), sys.argv[3]
p = json.load(gzip.open(path)); t = max(p['threads'], key=lambda t: t['samples']['length']); fr, fn, sk, rt = t['frameTable'], t['funcTable'], t['stackTable'], t['resourceTable']
def lib(f):
    r = fn['resource'][fr['func'][f]]; l = rt['lib'][r] if r is not None and r >= 0 else None
    return None if l is None else p['libs'][l]['name']
stacks = [s for s in t['samples']['stack'] if s is not None]
need = set(); seen = set()
for s in stacks:
    while s is not None and s not in seen:
        seen.add(s); f = sk['frame'][s]
        if lib(f) == 'esp32sim': need.add(fr['address'][f])
        s = sk['prefix'][s]
need = sorted(need); inl = {}
def sym(xs):
    o = subprocess.run(['atos', '-i', '-o', dsym, '-l', '0x100000000'] + [hex(0x100000000 + a) for a in xs], capture_output=True, text=True).stdout.rstrip('\n').split('\n\n')
    if len(o) == len(xs):
        for a, block in zip(xs, o): inl[a] = [re.sub(r' \(in [^)]*\)', '', l) for l in block.strip().split('\n')]
    elif len(xs) == 1: inl[xs[0]] = o
    else: sym(xs[:len(xs) // 2]); sym(xs[len(xs) // 2:])
if need: sym(need)
# first match from the leaf outwards wins
B = [('decode/compile', r'decode_block|jit::(host::|native::)?compile|fn warm'), ('wifi: NAT/net step', r'net_step|::nat::'), ('wifi: air/MAC step', r'wifi_step|wifi::'), ('ble hook', r'intercept|vhci|::ble::'),
     ('registers (mem helper)', r'periph_read|periph_write'), ('mem helper', r'h_read|h_write'), ('h_exec', r'h_exec|h_overflow|h_pie|h_raise'),
     ('tick: i2s/rmt/gpio flush', r'i2s_step|flush_rmt|flush_gpio|deliver_board'), ('tick: timer groups', r'timers::|ClassicTimer'), ('tick: uart', r'[Uu]art'), ('tick: ledc/rmt', r'ledc|rmt|Ledc|Rmt'),
     ('tick: rest', r'Bus>::tick|SocBus as .*tick|Peripherals::tick|Dispatch|ClockTree'),
     ('irq refresh', r'refresh_irq|present_irqs|all_cpu_lines|source_status'), ('script/web/pacing/observers', r'after_round_rest|observe_round|apply_script|observe_idle'), ('console drain', r'drain_console'),
     ('idle budget/advance', r'idle_budget|idle_advance|next_deadline|cycles_until|idle_chunk|idle_skip'),
     ('after_round rest', r'after_round'), ('block dispatch', r'run_block|core::Core>::run|run_decoded|retire|block::|step_blocks|finish_step|observe_execution|timer_limit'), ('round loop', r'run_unmodeled')]
B = [(k, re.compile(r)) for k, r in B]
c = collections.Counter(); lines = collections.Counter()
for s in stacks:
    b = None; first = True
    while s is not None and b is None:
        f = sk['frame'][s]; l = lib(f)
        if l is None: b = 'guest code (JIT)' if first else b
        elif l == 'esp32sim':
            for x in inl[fr['address'][f]]:
                b = next((k for k, r in B if r.search(x)), None)
                if b: break
            if first and b in ('round loop', 'after_round rest', 'tick: rest', 'block dispatch'):
                m = re.search(r'\((\w+\.rs):(\d+)\)', inl[fr['address'][f]][0]); lines[(b, m and f'{m[1]}:{m[2]}')] += 1
        first = False; s = sk['prefix'][s]
    c[b or 'other'] += 1
n = len(stacks); dt = p['meta']['interval'] * 1e6
print(f"{path.split('/')[-1].split('.')[0]}: {n} samples, {n*dt/1e9:.2f} s, {n*dt/rounds:.0f} ns per busy round")
for k, v in c.most_common(): print(f'  {k:30} {100*v/n:5.1f}%  {v*dt/rounds:6.1f} ns/round')
if len(sys.argv) > 4:
    for (b, l), v in lines.most_common(int(sys.argv[4])): print(f'     {b:18} {l:22} {100*v/n:4.1f}%')
