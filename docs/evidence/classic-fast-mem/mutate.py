#!/usr/bin/env python3
"""mutate.py REPO: apply each mutation of the classic fast_mem to REPO, run its tests, restore the file."""
import pathlib, subprocess, sys
repo = pathlib.Path(sys.argv[1]); F = 'esp32/src/fast_mem.rs'; B = 'esp32/src/bus.rs'; S = 'esp32/src/soc.rs'
muts = [
 ('dirty lines keep the entries', F, 'if self.irq_dirty { NOTHING.as_ptr() } else { self.fast_map.0.as_ptr() }', '{ self.fast_map.0.as_ptr() }'),
 ('MMU write does not republish', B, 'if cpu == 0 { self.publish_flash_page(n); }', ''),
 ('invalid entry keeps its page', F, 'self.fast_map.0[tlb_index(addr)] = TlbEntry::EMPTY;', ''),
 ('flash resize does not republish', S, 'self.publish_flash();', ''),
 ('flash published writable', F, 'self.fast_map.map(addr, addr + PAGE as u32, base, false)', 'self.fast_map.map(addr, addr + PAGE as u32, base, true)'),
 ('mask ROM published writable', F, 'self.irom.as_mut_ptr(), false', 'self.irom.as_mut_ptr(), true'),
 ('DRAM base off by the ROM prefix', F, 'self.dram[(bus::DRAM_LOW - bus::ROM_DRAM_LOW) as usize..]', 'self.dram[0..]'),
 ('version of the RTC FAST data window', F, 'vbase: SocBus::version_page(at) as u32', 'vbase: (at.wrapping_sub(0x3f40_0000) >> 8).min(0x10020)'),
 ('entry end past its region', F, '.min(hi);', ';'),
 ('no RTC FAST data window', F, 'for lo in [bus::RTC_FAST_D, bus::RTC_FAST_I]', 'for lo in [bus::RTC_FAST_I]'),
 ('APP table republishes', B, 'if cpu == 0 { self.publish_flash_page(n); }', 'self.publish_flash_page(n); if cpu == 1 { if let Some(a) = Self::mmu_address(n) { self.fast_map = crate::fast_mem::FastMap::new(); let _ = a; } }'),
]
for name, f, old, new in muts:
    p = repo / f; src = p.read_text(); assert src.count(old) == 1, (name, src.count(old)); p.write_text(src.replace(old, new))
    try: r = subprocess.run(['nice', '-n', '5', 'cargo', 'test', '--release', '-j', '4', '-p', 'esp32', '--lib', 'fast_mem'], cwd=repo, capture_output=True, text=True)
    finally: p.write_text(src)
    failed = [l.split()[1].split('::')[-1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
    print('BUILD ERROR' if 'error[' in r.stderr else ('killed' if r.returncode else 'SURVIVED') + f': {name} ({", ".join(failed) or r.stderr.strip().splitlines()[-1][:80]})', flush=True)
