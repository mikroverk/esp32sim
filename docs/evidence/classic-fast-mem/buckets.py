#!/usr/bin/env python3
"""buckets.py PROFILE.json.gz...: CPU share by what generated code hands back. A sample goes to the first
bucket on its stack from the leaf (outer, non-inlined symbols); an address in no library is JIT code."""
import bisect, collections, gzip, json, sys
B = [('mem helper', ('h_read', 'h_write')), ('H_EXEC', ('h_exec', 'h_pie')), ('overflow helper', ('h_overflow',)), ('decode/compile', ('decode_block', 'native::compile')),
     ('dispatch', ('run_block', 'as emu_core::core::Core>::run', 'step_blocks', 'victim_lookup')), ('hook test', ('intercept', 'function_hook')),
     ('irq refresh', ('refresh_irq', 'all_cpu_lines')), ('device tick', ('Bus>::tick', 'after_round', 'periph', 'flush_ticks')), ('round loop', ('run_unmodeled',))]
for path in sys.argv[1:]:
    p = json.load(gzip.open(path)); sy = json.load(open(path.replace('.json.gz', '.json.syms.json')))
    st = sy['string_table']; tabs = {d['debug_name']: ([s['rva'] for s in d['symbol_table']], [st[s['symbol']] for s in d['symbol_table']]) for d in sy['data']}
    t = max(p['threads'], key=lambda t: t['samples']['length']); fr, fn, sk, rt = t['frameTable'], t['funcTable'], t['stackTable'], t['resourceTable']
    def name(f):
        r = fn['resource'][fr['func'][f]]; lib = rt['lib'][r] if r is not None and r >= 0 else None
        if lib is None: return None
        k = tabs.get(p['libs'][lib]['debugName'])
        if not k: return p['libs'][lib]['name']
        i = bisect.bisect_right(k[0], fr['address'][f]) - 1; return k[1][i] if i >= 0 else '?'
    c = collections.Counter(); leaf = collections.Counter(); n = 0
    for s in t['samples']['stack']:
        if s is None: continue
        n += 1; first = True; b = None
        while s is not None and b is None:
            nm = name(sk['frame'][s])
            if first: leaf[nm or 'JIT'] += 1; first = False
            if nm is None: b = 'JIT code'
            else: b = next((k for k, keys in B if any(x in nm for x in keys)), None)
            s = sk['prefix'][s]
        c[b or 'other'] += 1
    print(f"{path.split('/')[-1].split('.')[0]} ({n}):", ', '.join(f'{k} {100*v/n:.1f}%' for k, v in c.most_common()))
    print('   leaves:', ', '.join(f'{k[-60:]} {100*v/n:.1f}%' for k, v in leaf.most_common(7)))
