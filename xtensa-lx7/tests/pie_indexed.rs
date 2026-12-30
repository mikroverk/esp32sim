//! ESP32-S3 TRM v1.8 sections 1.8.37/1.8.38: EE.LDXQ.32 and EE.STXQ.32, the indexed vector
//! word accesses. Operands, alignment and lane order follow the TRM "Operation" pseudo-code:
//! an unsigned 16-bit lane of Qs, scaled by four, added to `as` with 32-bit wrapping, and the
//! effective address aligned to a word; one 32-bit lane of Qu/Qv is replaced or stored.
use xtensa_lx7::state::exc;
use xtensa_lx7::{decode, pie, pie_timing, step, Bus, Cpu, Fault, FlatRam, Op, Trap};

const PC: u32 = 0x4037_0000;
const DATA: u32 = 0x3fc9_0000;

/// Independent encoder from the TRM bit layout: qu/qv at 16..18 or 20..22, qs split over
/// 14..15 and bit 0, `as` at 4..7, sel4 at 24 and 19, sel8 at 23 and 12..13.
fn word(op_value: u32, v: u32, vpos: u32, qs: u32, as_: u32, sel4: u32, sel8: u32) -> u32 {
    op_value
        | (v & 7) << vpos
        | (qs & 3) << 14 | (qs >> 2)
        | (as_ & 15) << 4
        | (sel4 & 1) << 19 | (sel4 >> 1) << 24
        | (sel8 & 1) << 23 | (sel8 >> 1) << 12
}
fn ldxq(qu: u32, qs: u32, as_: u32, sel4: u32, sel8: u32) -> u32 { word(0xe070_0d0e, qu, 16, qs, as_, sel4, sel8) }
fn stxq(qv: u32, qs: u32, as_: u32, sel4: u32, sel8: u32) -> u32 { word(0xe600_000e, qv, 20, qs, as_, sel4, sel8) }

fn ql(ans: [u16; 8]) -> u128 {
    let mut bytes = [0u8; 16];
    for (dst, value) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(ans) { dst.copy_from_slice(&value.to_le_bytes()); }
    u128::from_le_bytes(bytes)
}

fn cpu() -> Cpu {
    let mut c = Cpu::new(0);
    c.pc = PC; c.ps = 0; c.cpenable = 1 << 3;
    c
}

/// Plain memory with one 32-bit access per instruction: any other width or an extra access
/// fails the test rather than silently splitting an indexed access.
struct WordBus { ram: Vec<u8>, base: u32, reads: Vec<u32>, writes: Vec<(u32, u32)>, fail: bool }
impl WordBus {
    fn new(base: u32, len: usize) -> Self {
        // The oracle is the memory contents itself: byte j holds (j * 7 + 3) as u8.
        Self { ram: (0..len).map(|j| (j as u32 * 7 + 3) as u8).collect(), base, reads: Vec::new(), writes: Vec::new(), fail: false }
    }
    fn offset(&self, a: u32) -> Option<usize> {
        let o = a.checked_sub(self.base)? as usize;
        (o + 4 <= self.ram.len()).then_some(o)
    }
    fn expected(&self, o: usize) -> u32 { u32::from_le_bytes(self.ram[o..o + 4].try_into().unwrap()) }
}
impl Bus for WordBus {
    fn note_code_page(&mut self, _: u32) {}
    fn read8(&mut self, _: u32) -> Result<u8, Fault> { panic!("indexed access is one word") }
    fn read16(&mut self, _: u32) -> Result<u16, Fault> { panic!("indexed access is one word") }
    fn read32(&mut self, a: u32) -> Result<u32, Fault> {
        self.reads.push(a);
        if self.fail { return Err(Fault::Unmapped); }
        match self.offset(a) { Some(o) => Ok(u32::from_le_bytes(self.ram[o..o + 4].try_into().unwrap())), None => Err(Fault::Unmapped) }
    }
    fn write8(&mut self, _: u32, _: u8) -> Result<(), Fault> { panic!("indexed access is one word") }
    fn write16(&mut self, _: u32, _: u16) -> Result<(), Fault> { panic!("indexed access is one word") }
    fn write32(&mut self, a: u32, v: u32) -> Result<(), Fault> {
        self.writes.push((a, v));
        if self.fail { return Err(Fault::Prohibited); }
        match self.offset(a) { Some(o) => { self.ram[o..o + 4].copy_from_slice(&v.to_le_bytes()); Ok(()) }, None => Err(Fault::Unmapped) }
    }
    fn fetch(&mut self, _: u32) -> Result<[u8; 4], Fault> { panic!("direct PIE execution does not fetch") }
}

const INDICES: [u16; 8] = [0, 1, 3, 31, 0x7fff, 0x8000, 0xfffe, 0xffff];

#[test]
fn indexed_load_decodes_with_two_distinct_selectors() {
    // xtensa-esp32s3-elf-as (esp-14.2.0), bytes 4e 3d 72 e0.
    let raw = 0xe072_3d4e_u32;
    assert_eq!(ldxq(2, 0, 4, 0, 6), raw);
    let insn = decode(PC, raw.to_le_bytes());
    assert_eq!((insn.op, insn.len, insn.imm2), (Op::Pie, 4, 4));
    assert_eq!(pie::format(raw, insn.imm as usize), "ee.ldxq.32\tq2, q0, a4, 0, 6");

    let load = pie_timing::insn_effects(&insn);
    let store = pie_timing::insn_effects(&decode(PC, stxq(2, 0, 4, 0, 6).to_le_bytes()));
    assert_eq!((load.reads, load.writes), (0b101, 0b100));
    assert_eq!((store.reads, store.writes), (0b101, 0));

    let (mut c, mut ram) = (cpu(), FlatRam::new(PC, 0x100));
    ram.mem[..4].copy_from_slice(&raw.to_le_bytes());
    c.qr[0] = 1 << 96; c.qr[2] = u128::MAX; c.set_ar(4, PC + 0x40);
    ram.mem[0x44..0x48].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
    step(&mut c, &mut ram).unwrap();
    assert_eq!(c.pc, PC + 4);
    // Only lane 0 changes; sel8 = 6 indexes PC + 0x44 with the base left alone.
    assert_eq!(c.qr[2], (u128::MAX << 32) | 0x1234_5678);
    assert_eq!(c.get_ar(4), PC + 0x40, "an indexed access does not advance as");
}

#[test]
fn every_selector_loads_one_unsigned_indexed_lane_and_keeps_the_rest() {
    let source = ql(INDICES);
    let mut bus = WordBus::new(DATA, 0x40000);
    for qu in 0..8 { for qs in 0..8 { for sel4 in 0..4 { for sel8 in 0..8 { for low in 0..4 {
        let insn = decode(PC, ldxq(qu, qs, 15, sel4, sel8).to_le_bytes());
        let mut c = cpu();
        c.qr = [0x0123_4567_89ab_cdef_fedc_ba98_7654_3210; 8]; c.qr[qs as usize] = source;
        c.set_ar(15, DATA + low); c.sar = 0x2a; c.accx = [0x1234, 0x567];
        let before = c.qr;
        // Unsigned 16-bit lane, scaled by four, added with wrapping, then aligned.
        let address = (DATA + low).wrapping_add(u32::from(INDICES[sel8 as usize]) * 4) & !3;
        bus.reads.clear();
        let expected = bus.expected((address - DATA) as usize);
        pie::exec(&mut c, &mut bus, &insn).unwrap();
        let mut want = before;
        let shift = 32 * sel4;
        want[qu as usize] = (before[qu as usize] & !(u128::from(u32::MAX) << shift)) | u128::from(expected) << shift;
        assert_eq!(c.qr, want, "qu={qu} qs={qs} sel4={sel4} sel8={sel8} low={low}");
        assert_eq!(bus.reads, [address]);
        assert!(bus.writes.is_empty());
        assert_eq!((c.get_ar(15), c.sar, c.accx), (DATA + low, 0x2a, [0x1234, 0x567]));
        assert_eq!(insn.imm2, 15, "operand scan still covers a15");
    } } } } }
}

#[test]
fn every_selector_stores_one_lane_at_an_aligned_indexed_address() {
    let indices = ql(INDICES);
    let mut bus = WordBus::new(DATA, 0x40000);
    for qv in 0..8 { for qs in 0..8 { for sel4 in 0..4 { for sel8 in 0..8 { for low in 0..4 {
        let insn = decode(PC, stxq(qv, qs, 15, sel4, sel8).to_le_bytes());
        assert_eq!(pie::format(insn.raw, insn.imm as usize), format!("ee.stxq.32\tq{qv}, q{qs}, a15, {sel4}, {sel8}"));
        let mut c = cpu();
        c.qr = [0xdead_beef_0123_4567_89ab_cdef_fedc_ba98; 8]; c.qr[qs as usize] = indices;
        c.set_ar(15, DATA + low);
        let before = c.qr;
        let address = (DATA + low).wrapping_add(u32::from(INDICES[sel8 as usize]) * 4) & !3;
        bus.writes.clear();
        let expected = ((before[qv as usize] >> (32 * sel4)) & u128::from(u32::MAX)) as u32;
        pie::exec(&mut c, &mut bus, &insn).unwrap();
        assert_eq!(bus.writes, [(address, expected)]);
        assert!(bus.reads.is_empty());
        assert_eq!(c.qr, before, "a store changes no Q register");
        assert_eq!(c.get_ar(15), DATA + low);
    } } } } }
}

#[test]
fn index_lane_three_is_bits_63_to_48_and_the_address_wraps() {
    // The TRM's lane-3 line prints [63:47]. With eight 16-bit segments bit 48 is the
    // low bit of lane 3 and bit 47 belongs to lane 2.
    let mut c = cpu(); c.qr[0] = 1 << 63; c.set_ar(4, DATA + 3);
    let mut bus = WordBus::new(DATA, 0x30000);
    pie::exec(&mut c, &mut bus, &decode(PC, ldxq(2, 0, 4, 0, 3).to_le_bytes())).unwrap();
    assert_eq!(bus.reads, [DATA + 0x8000 * 4]);

    let mut c = cpu(); c.qr[0] = 1 << 47; c.set_ar(4, DATA);
    let mut bus = WordBus::new(DATA, 0x100);
    pie::exec(&mut c, &mut bus, &decode(PC, ldxq(2, 0, 4, 0, 3).to_le_bytes())).unwrap();
    assert_eq!(bus.reads, [DATA], "bit 47 is inside lane 2, not lane 3");

    let mut c = cpu(); c.qr[0] = 8; c.set_ar(4, 0xffff_fff3);
    let mut bus = WordBus::new(0, 0x1000);
    pie::exec(&mut c, &mut bus, &decode(PC, ldxq(2, 0, 4, 3, 0).to_le_bytes())).unwrap();
    assert_eq!(bus.reads, [0x10], "32-bit address addition wraps");
}

#[test]
fn a_fault_keeps_aliased_operands_for_retry_and_reports_the_aligned_address() {
    let mut c = cpu(); c.qr[2] = u128::MAX; c.set_ar(4, DATA + 3);
    let before = c.qr;
    let insn = decode(PC, ldxq(2, 2, 4, 3, 6).to_le_bytes());
    // The source is all ones, so lane 6 is 0xffff and the index reaches 256 KiB past the base.
    let address = (DATA + 3).wrapping_add(0xffff * 4) & !3;
    let mut bus = WordBus::new(DATA, 0x40000); bus.fail = true;
    assert_eq!(pie::exec(&mut c, &mut bus, &insn), Err(Trap::Exception(exc::LOAD_PROHIBITED)));
    assert_eq!((c.excvaddr, c.epc[1]), (address, PC));
    assert_eq!(c.qr, before); assert_eq!(c.get_ar(4), DATA + 3);
    bus.fail = false;
    pie::exec(&mut c, &mut bus, &insn).unwrap();
    let expected = u128::from(bus.expected((address - DATA) as usize));
    assert_eq!(c.qr[2], (u128::MAX >> 32) | (expected << 96));

    let mut c = cpu(); c.qr[5] = u128::MAX; c.set_ar(4, DATA + 3);
    let before = c.qr;
    let insn = decode(PC, stxq(5, 0, 4, 1, 7).to_le_bytes());
    let mut bus = WordBus::new(DATA, 0x100); bus.fail = true;
    assert_eq!(pie::exec(&mut c, &mut bus, &insn), Err(Trap::Exception(exc::STORE_PROHIBITED)));
    assert_eq!(c.qr, before);
}

#[test]
fn disabled_cp3_traps_before_any_memory_effect() {
    for raw in [0xe072_3d4e_u32, stxq(0, 0, 4, 0, 0)] {
        let mut c = cpu(); c.cpenable = 0; c.qr = [u128::MAX; 8];
        let before = c.qr;
        let mut bus = WordBus::new(DATA, 0x100);
        assert_eq!(pie::exec(&mut c, &mut bus, &decode(PC, raw.to_le_bytes())),
                   Err(Trap::Exception(exc::COPROCESSOR0_DISABLED + 3)));
        assert!(bus.reads.is_empty() && bus.writes.is_empty());
        assert_eq!(c.qr, before);
    }
}
