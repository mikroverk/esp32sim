"""prof-table.py FILE.sample...: share of self time by function from macOS `sample` reports (the threads that sleep are left out)."""
import re, sys
for path in sys.argv[1:]:
    text = open(path).read()
    top = text.split('Sort by top of stack', 1)[1].split('Binary Images', 1)[0]
    rows = []
    for line in top.splitlines()[1:]:
        m = re.match(r'\s+(\S.*?)\s+\(in ([^)]*)\).*?\s(\d+)\s*$', line)
        if m and not re.search(r'psynch|semwait|kevent|read_nocancel|__workq|mach_msg', m[1]): rows.append((m[1], int(m[3])))
    total = sum(n for _, n in rows)
    def short(s):
        parts = re.findall(r'(?<=\d)([a-z_][a-z_0-9]*?)(?=(?:NtB|B\d|Cs|Kb|E|$|INt))', s)
        for k in ['refresh_irq', 'next_deadline', 'run_unmodeled', 'after_round', 'present_irqs', 'deliver_board_events', 'pending_work', 'net_step', 'periph_write', 'refresh_tick_budget', 'tick_impl', 'exec_insn']:
            if k in s: return ('bus ' if 'bus6SocBus' in s and k in ('next_deadline',) else '') + k
        if 'Bus4tick' in s: return 'bus tick'
        if '6Device4tick' in s or '3Rmt4tick' in s or 'RmtDma4tick' in s: return re.search(r'periph\d+([a-z_]+)', s)[1] + ' tick'
        if '4Core3run' in s: return 'Core::run'
        return s[-30:]
    acc = {}
    for s, n in rows: acc[short(s)] = acc.get(short(s), 0) + n
    print(path.split('/')[-1].removesuffix('.sample'), total, ', '.join(f'{k} {100*n/total:.0f} %' for k, n in sorted(acc.items(), key=lambda x: -x[1])[:9]))
