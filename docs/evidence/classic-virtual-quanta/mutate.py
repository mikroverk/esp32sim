#!/usr/bin/env python3
"""mutate.py REPO [NAME...]: apply each mutation to REPO (a scratch copy), run the tests that must catch it, restore the file."""
import pathlib, subprocess, sys
root = pathlib.Path(sys.argv[1])
V, L, X = ['-p', 'esp32', '--test', 'virtual_quanta'], ['-p', 'esp32', '--lib', 'ble'], ['-p', 'xtensa-lx7', '--lib', '--test', 'jit_deferral']
M = [
 ('no run-ahead bound', 'esp-soc/src/machine.rs', 'let deadline = self.bus.run_ahead_limit();', 'let deadline = 1u64 << 40;', V),
 ('bus cycles taken for CPU cycles (limits)', 'esp-soc/src/machine.rs', '|at: u64| self.bus.cpu_cycles_for_bus(at.saturating_sub(now))', '|at: u64| at.saturating_sub(now)', V),
 ('no peer wake bound', 'esp-soc/src/machine.rs', 'k = k.min(wake / self.quantum);', 'let _ = wake;', V),
 ('no script bound', 'esp-soc/src/machine.rs', 'k = k.min(until(*at).div_ceil(self.quantum)); }\n        if self.web', 'let _ = at; }\n        if self.web', V),
 ('no display-push bound', 'esp-soc/src/machine.rs', 'if self.web.is_some() { k = k.min(until(', 'if false { k = k.min(until(', V),
 ('no console-drain bound', 'esp-soc/src/machine.rs', '            .min((0x1_0000 - (n & 0xffff)).div_ceil(self.quantum));\n        for', ';\n        for', V),
 ('real-time pacing allowed', 'esp-soc/src/machine.rs', '        if self.rt.enabled { return 1; }\n        let deadline', '        let deadline', V),
 ('function probes allowed', 'esp-soc/src/machine.rs', 'self.fn_probes.is_empty() && ', '', V),
 ('observers allowed', 'esp-soc/src/machine.rs', 'can_defer && blocks && !slow_path && self.probes.0 == 0', 'can_defer && blocks && !slow_path', V),
 ('refusal off in the bus', 'esp32/src/bus.rs', '    fn defer_access(&mut self, addr: u32) -> bool {\n        if self.deferring() &&', '    fn defer_access(&mut self, addr: u32) -> bool {\n        if false && self.deferring() &&', V),
 ('AHB alias not deferred', 'esp32/src/bus.rs', ' || (AHB_LOW - 4..AHB_HIGH + 4).contains(&addr)', '', V),
 ('untimed devices ignored', 'esp32/src/soc.rs', 'p.untimed_device() || ', '', V),
 ('Wi-Fi time ignored', 'esp32/src/soc.rs', 'if p.wifi_air() {\n            let due', 'if false {\n            let due', V),
 ('pending Wi-Fi TX ignored', 'esp32/src/soc.rs', ' || !p.wifi.tx_pending.is_empty()', '', V),
 ('UART board without a deadline ignored', 'esp32/src/soc.rs', ' || self.board.uses_uart_pins() && self.board.next_deadline().is_none()', '', V),
 ('next PWM duty ignored', 'esp32/src/soc.rs', 'p.cycles_until_duty().map_or(u64::MAX, |n| self.cpu_cycles_for_bus(n))', 'u64::MAX', V),
 ('board not shown a new duty', 'esp32/src/soc.rs', 'p.ledc.new_duty || ', '', V),
 ('board bytes before the devices\' time', 'esp32/src/bus.rs', 'if self.pins_active { self.deliver_board_inputs(); }\n        let irq_changed', 'if self.pins_active { self.deliver_board_inputs(); for input in self.board.uart_rx(self.cycles) { self.periph.uart_pin_input(&input); self.irq_dirty = true; } }\n        let irq_changed', V),
 ('hook runs inside a run', 'esp32/src/soc.rs', 'if bus.deferring() && bus.ble', 'if false && bus.ble', L),
 ('stopped hook costs an instruction', 'esp-soc/src/machine.rs', '(u32::from(!self.bus.deferred()), None)', '(1, None)', L),
 ('byte accesses not asked', 'xtensa-lx7/src/exec.rs', '.or_else(|| narrow_access(cpu, i))', '', X),
 ('refusal raises a guest exception', 'xtensa-lx7/src/jit/host.rs', '    if bus.refuses_deferred() && bus.deferred() { return; }\n', '', X),
 ('no guard before a fallback instruction', 'xtensa-lx7/src/jit/host.rs', 'if bus.refuses_deferred() && crate::exec::defer_instruction(cpu, bus, &i.insn) { cpu.pc = pc; return 1; }', '', X),
 ('refused instruction counted', 'xtensa-lx7/src/block.rs', '        done -= 1;\n', '', X),
]
only = sys.argv[2:]
for name, f, a, b, t in M:
    if only and not any(o in name for o in only): continue
    p = root / f; s = p.read_text(); assert s.count(a) == 1, (name, s.count(a)); p.write_text(s.replace(a, b))
    r = subprocess.run(['nice', '-n', '10', 'cargo', 'test', '-j', '2', '--release', '--no-fail-fast', *t], cwd=root, capture_output=True, text=True, timeout=1200)
    p.write_text(s); failed = [l.split()[1] for l in r.stdout.splitlines() if l.endswith('FAILED') and l.startswith('test ')]
    ran = sum(int(l.split()[3]) + int(l.split()[5]) for l in r.stdout.splitlines() if l.startswith('test result'))
    assert ran or 'could not compile' in r.stderr, (name, 'no test ran')
    print(f"{'caught' if failed else ('BUILD ERROR' if 'error' in r.stderr and 'could not compile' in r.stderr else 'SURVIVED')}: {name}: {', '.join(x.split('::')[-1] for x in failed[:4])}", flush=True)
