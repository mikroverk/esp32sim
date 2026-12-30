//! EX133: a bus that refuses device registers while a run over several quanta is on
//! (`Bus::refuses_deferred`). Compiled code and the interpreter both stop in front of the access with
//! nothing changed, at any place in a block, and make it when the run is over.
use xtensa_lx7::block::run_block;
use xtensa_lx7::{Bus, Core as _, Cpu, Fault, FlatRam};

const CODE: u32 = 0x4008_0000;
const DEV: u32 = 0x3ff4_4000;

struct Refusing { ram: FlatRam, dev: FlatRam, armed: bool, stopped: bool, accesses: u32 }
impl Refusing {
    fn device(&mut self, a: u32) -> Result<bool, Fault> {
        if a & !0xfff != DEV { return Ok(false); }
        if self.armed { self.stopped = true; return Err(Fault::Prohibited); }
        self.accesses += 1;
        Ok(true)
    }
}
impl Bus for Refusing {
    fn note_code_page(&mut self, _: u32) {}
    fn read8(&mut self, a: u32) -> Result<u8, Fault> { if self.device(a)? { self.dev.read8(a) } else { self.ram.read8(a) } }
    fn read16(&mut self, a: u32) -> Result<u16, Fault> { if self.device(a)? { self.dev.read16(a) } else { self.ram.read16(a) } }
    fn read32(&mut self, a: u32) -> Result<u32, Fault> { if self.device(a)? { self.dev.read32(a) } else { self.ram.read32(a) } }
    fn write8(&mut self, a: u32, v: u8) -> Result<(), Fault> { if self.device(a)? { self.dev.write8(a, v) } else { self.ram.write8(a, v) } }
    fn write16(&mut self, a: u32, v: u16) -> Result<(), Fault> { if self.device(a)? { self.dev.write16(a, v) } else { self.ram.write16(a, v) } }
    fn write32(&mut self, a: u32, v: u32) -> Result<(), Fault> { if self.device(a)? { self.dev.write32(a, v) } else { self.ram.write32(a, v) } }
    fn fetch(&mut self, pc: u32) -> Result<[u8; 4], Fault> { self.ram.fetch(pc) }
    fn page_versions(&self) -> &[u32] { self.ram.page_versions() }
    fn defer_armed(&self) -> bool { self.armed }
    fn defer_access(&mut self, a: u32) -> bool { if self.armed && a & !0xfff == DEV { self.stopped = true; true } else { false } }
    fn refuses_deferred(&self) -> bool { true }
    fn deferred(&self) -> bool { self.stopped }
}

type State = (u32, u64, u32, u32, u32, Vec<u32>, Vec<u32>, u32);
fn state(c: &Cpu) -> State { (c.pc, c.insn_count, c.ccount, c.ps, c.lcount, c.ar.to_vec(), c.epc.to_vec(), c.exccause) }

#[test]
fn a_refused_access_changes_nothing_and_runs_later() {
    // op a6, a4, 0 (stores: a6 to a4), then l32i.n / s32i.n, s32c1i, l32e / s32e (-64 from a4 + 64), ldinc mw0, a4
    let ops: [(&str, &[u8]); 13] = [
        ("l8ui", &[0x62, 0x04, 0]), ("l16ui", &[0x62, 0x14, 0]), ("l16si", &[0x62, 0x94, 0]), ("l32i", &[0x62, 0x24, 0]), ("l32ai", &[0x62, 0xb4, 0]),
        ("s8i", &[0x62, 0x44, 0]), ("s16i", &[0x62, 0x54, 0]), ("s32i", &[0x62, 0x64, 0]), ("s32ri", &[0x62, 0xf4, 0]), ("s32c1i", &[0x62, 0xe4, 0]),
        ("l32i.n", &[0x68, 0x04]), ("s32i.n", &[0x69, 0x04]), ("ldinc", &[0x04, 0x04, 0x80]),
    ];
    for jit in [false, true] {
        for (name, op) in ops {
            for before in [0usize, 1, 7] {
                let run = |refused: bool| {
                    let mut bus = Refusing { ram: FlatRam::new(CODE, 256), dev: FlatRam::new(DEV, 0x1000), armed: false, stopped: false, accesses: 0 };
                    let code = [&[0x3d, 0xf0].repeat(before)[..], op, &[0x3d, 0xf0, 0x3d, 0xf0, 0x06, 0xff, 0xff]].concat();
                    bus.ram.mem[..code.len()].copy_from_slice(&code);
                    bus.dev.mem[..8].copy_from_slice(&[0x81, 0x92, 0xa3, 0xb4, 0xc5, 0xd6, 0xe7, 0xf8]);
                    let mut cpu = Cpu::new(0);
                    cpu.lx6 = true;
                    cpu.set_jit(jit);
                    cpu.blocks.set_jit_hot(0);
                    cpu.ps = 0;
                    cpu.pc = CODE;
                    cpu.set_ar(4, DEV);
                    cpu.set_ar(6, 0x1234_5678);
                    if refused {
                        let start = state(&cpu);
                        bus.armed = true;
                        let mut done = 0;
                        while !bus.stopped { let (n, trap) = run_block(&mut cpu, &mut bus, 64); assert_eq!(trap, None, "{name}"); done += n; }
                        assert_eq!(done as usize, before, "{name} jit {jit}: the access is not counted");
                        assert_eq!(state(&cpu), (CODE + 2 * before as u32, before as u64, start.2 + before as u32, start.3, start.4, start.5, start.6, start.7), "{name} jit {jit}");
                        assert_eq!(bus.accesses, 0);
                        (bus.armed, bus.stopped) = (false, false);
                    }
                    while cpu.insn_count < before as u64 + 3 {
                        let left = (before as u64 + 3 - cpu.insn_count) as u32;
                        let (_, trap) = run_block(&mut cpu, &mut bus, left);
                        assert_eq!(trap, None, "{name}");
                    }
                    if jit && xtensa_lx7::jit::AVAILABLE { assert!(cpu.blocks.jit_instructions > 0); }
                    (state(&cpu), bus.accesses, bus.dev.mem)
                };
                let (plain, refused) = (run(false), run(true));
                assert!(plain.1 > 0, "{name} reaches the device");
                assert_eq!(plain, refused, "{name} jit {jit} after {before}");
            }
        }
    }
}
