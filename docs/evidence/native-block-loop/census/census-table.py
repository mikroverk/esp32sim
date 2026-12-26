#!/usr/bin/env python3
"""census-table.py FILE...: tables from the dispatch census (docs: dispatch_census.rs in dispatch-census.patch)."""
import sys, os
def load(p):
    n, h = {}, {}
    for l in open(p):
        k, v = l.rstrip('\n').split(' ', 1)
        if k.startswith(('hist.', 'chain.')): h[k] = {a.rsplit(':', 1)[0]: int(a.rsplit(':', 1)[1]) for a in v.split()}
        else: n[k] = int(v)
    return n, h
R = {os.path.basename(p)[:-4]: load(p) for p in sys.argv[1:]}
def table(title, rows):
    print(f'\n## {title}\n| | ' + ' | '.join(R) + ' |\n|---|' + '---:|' * len(R))
    for name, f in rows: print(f'| {name} | ' + ' | '.join(f(*R[w]) for w in R) + ' |')
pct = lambda a, b: f'{100*a/b:.1f}%' if b else '-'
D = lambda n: n['dispatches']
def q(h, f):
    t = sum(h.values()); s = 0
    for k in sorted(h, key=int):
        s += h[k]
        if s >= f * t: return k
table('Dispatches', [
    ('guest insns, M', lambda n, h: f"{n['instructions']/1e6:.1f}"),
    ('dispatches, M', lambda n, h: f"{D(n)/1e6:.1f}"),
    ('insns per dispatch', lambda n, h: f"{n['instructions']/D(n):.2f}"),
    ('median / p90', lambda n, h: f"{q(h['hist.insns_per_dispatch'],.5)} / {q(h['hist.insns_per_dispatch'],.9)}"),
    *[(f'{a}-{b} insns', lambda n, h, a=a, b=b: pct(sum(v for k, v in h['hist.insns_per_dispatch'].items() if a <= int(k) <= b), D(n))) for a, b in ((1, 1), (2, 3), (4, 7), (8, 15), (16, 32))],
    ('busy rounds, M', lambda n, h: f"{n['rounds']/1e6:.2f}"), ('dispatches per busy round', lambda n, h: f"{D(n)/n['rounds']:.1f}"),
    ('found: slot / resume / victim / built', lambda n, h: ' / '.join(pct(n.get('found.'+x, 0), D(n)) for x in ('slot', 'resume', 'victim', 'built'))),
    ('not compiled', lambda n, h: pct(n.get('not_compiled', 0), D(n))),
    ('timer limits', lambda n, h: f"{n.get('timer.limited',0)} ({100*n.get('timer.limited',0)/D(n):.4f}%)"),
    ('CCOMPARE <= 64 cycles off', lambda n, h: f"{100*(h['hist.ccompare_distance']['<=32']+h['hist.ccompare_distance']['<=64'])/D(n):.4f}%"),
])
G = [('taken branch', ('branch.taken',)), ('branch not taken', ('branch.not_taken',)), ('jump J', ('jump',)), ('CALLn', ('call',)), ('CALLXn', ('callx',)), ('RETW', ('retw',)), ('RET', ('ret',)), ('JX', ('jx',)), ('LOOP setup', ('loop_setup',)), ('loop back-edge', ('loop_back.end', 'loop_back.mid')),
     ('RFWO/RFWU', ('rfwo_rfwu',)), ('WSR/RSIL/RFE/...', 'special.'), ('exact-state insn next', ('split.exact_state_insn',)), ('bloom, real hook next', ('split.hook',)), ('bloom, false', ('split.bloom_false',)), ('32-insn length', ('split.max_len',)), ('fetch fault next', ('split.fetch',)),
     ('budget (quantum)', ('cut.budget',)), ('CCOMPARE', ('cut.timer',)), ('interrupt lines dirty', ('lines_dirty.mid',)), ('window exception', ('trap.window',)), ('other trap', 'trap.'), ('pc moved by helper', ('moved_pc.mid',))]
def end(n, ks):
    if isinstance(ks, str): return sum(v for k, v in n.items() if k.startswith('end.' + ks) and k != 'end.trap.window')
    return sum(n.get('end.' + k, 0) for k in ks)
table('Why a dispatch ended', [(g, lambda n, h, ks=ks: pct(end(n, ks), D(n))) for g, ks in G] + [('sum', lambda n, h: pct(sum(end(n, ks) for _, ks in G), D(n)))])
E = lambda n, *k: sum(n.get('edge.' + x, 0) for x in k)
kinds = ('static', 'dynamic', 'cut', 'other')
table('Edges to the next dispatch in the same round (share of dispatches)', [
    ('static target', lambda n, h: pct(E(n, 'static'), D(n))), ('dynamic target', lambda n, h: pct(E(n, 'dynamic'), D(n))), ('dynamic, same target as last time', lambda n, h: pct(E(n, 'dynamic.same_target'), E(n, 'dynamic'))),
    ('free: nothing for Rust to do', lambda n, h: pct(sum(E(n, k + '.free') for k in kinds), D(n))), ('... static', lambda n, h: pct(E(n, 'static.free'), D(n))), ('... dynamic', lambda n, h: pct(E(n, 'dynamic.free'), D(n))),
    *[(f'stopped: {s}', lambda n, h, s=s: pct(sum(E(n, f'{k}.stop.{s}') for k in kinds), D(n))) for s in ('lines_dirty', 'irq_pending', 'not_decoded', 'not_compiled', 'hook', 'bloom_false')],
    ('free edge, target needs exact CCOUNT', lambda n, h: pct(sum(E(n, k + '.exact_head') for k in kinds), D(n))), ('target longer than the budget left', lambda n, h: pct(sum(E(n, k + '.short_of_budget') for k in kinds), D(n))),
    ('static edge leaves its 4 KiB page', lambda n, h: pct(E(n, 'static.other_4k_page'), E(n, 'static'))), ('static edge to itself', lambda n, h: pct(E(n, 'static.self'), E(n, 'static')))])
def runs(h):
    c = {int(k): v for k, v in h.items() if int(k) > 0}; return sum(c.values())
table('Dispatches left if edges are followed (share of now)', [(k[6:].replace('_', ' '), lambda n, h, k=k: pct(runs(h[k]), D(n))) for k in next(iter(R.values()))[1] if k.startswith('chain.')])
