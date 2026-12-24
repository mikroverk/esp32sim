//! Compiled loads and stores through the published table against the bus helpers and the block interpreter.
use super::*;
use esp_soc::SocBus as _;
use xtensa_lx7::{block::run_block, bus::Bus, Cpu, Trap};

const CODE: u32 = bus::IRAM_LOW + 0x4000;
const DRAM: u32 = 0x3ffb_0000;
const FLASH_D: u32 = bus::DBUS_LOW;
const MMU: u32 = 0x3ff1_0000;
/// Two whole pages of flash and half of a third.
const FLASH: usize = 2 * PAGE + PAGE / 2;
/// The RRI8 loads and stores (`op a3, a4, 0`): the `r` field, the access size and whether it stores.
const ACCESSES: [(u8, u32, bool); 7] = [(0, 1, false), (1, 2, false), (9, 2, false), (2, 4, false), (4, 1, true), (5, 2, true), (6, 4, true)];
const SELF: [u8; 3] = [0x06, 0xff, 0xff];   // j .

fn rri8(r: u8, t: u8, s: u8) -> [u8; 3] { [t << 4 | 2, r << 4 | s, 0] }
fn code(insns: &[[u8; 3]]) -> Vec<u8> { insns.concat() }

/// A bus with patterned memory: DBUS slots 0, 1 and 2 on flash pages 1, 0 and 2 (the half page), slot 3 past the
/// flash, IBUS slot 80 (0x4010_0000) on page 1, the other slots invalid.
fn bus() -> SocBus {
    let mut b = SocBus::new(FLASH, [0; 6]);
    for (seed, buf) in [&mut b.dram, &mut b.iram, &mut b.cache_ram, &mut b.irom, &mut b.drom, &mut b.rtc_fast, &mut b.rtc_slow, &mut b.flash].into_iter().enumerate() {
        for (i, v) in buf.iter_mut().enumerate() { *v = (i.wrapping_mul(0x9e37_79b1) >> 13) as u8 ^ seed as u8; }
    }
    for (slot, entry) in [(0, 1), (1, 0), (2, 2), (3, 3), (80, 1)] { b.write32(MMU + 4 * slot, entry).unwrap(); }
    b.irq_dirty = false;
    b
}
fn cpu(jit: bool) -> Cpu {
    let mut c = Cpu::new(0xcdcd);
    c.ps = 0;
    c.blocks.jit_enabled = jit;
    c.blocks.set_jit_hot(0);
    c
}
fn entries(b: &SocBus) -> Vec<TlbEntry> { b.fast_map.0.iter().filter(|e| e.hi > e.lo).copied().collect() }

/// Every published byte is the byte, the version page and the write permission the helpers use.
fn check(b: &mut SocBus) {
    for e in entries(b) {
        assert_eq!((e.lo & 255, tlb_index(e.lo), e.lo >> 16), (0, tlb_index(e.hi - 1), (e.hi - 1) >> 16), "{:#x}", e.lo);
        for at in (e.lo..e.hi).step_by(256).chain([e.hi - 1]) {
            let (buf, off, writable) = b.memory(at).unwrap_or_else(|| panic!("{at:#x} published but unmapped"));
            assert_eq!((e.base.wrapping_add((at - e.lo) as usize).cast_const(), e.writable != 0), (&raw const buf[off], writable), "{at:#x}");
            assert_eq!(e.vbase + ((at - e.lo) >> 8), SocBus::version_page(at) as u32, "{at:#x}");
        }
    }
}

#[test]
fn the_table_names_the_bytes_and_versions_the_helpers_use() {
    let mut b = bus();
    check(&mut b);
    let at = |b: &SocBus, a: u32| { let e = b.fast_map.0[tlb_index(a)]; a >= e.lo && a < e.hi };
    for a in [bus::DRAM_LOW, 0x3fff_ffff, bus::IRAM_LOW, 0x400b_ffff, 0x4000_0000, 0x4007_0000, 0x3ff9_0000, 0x3ff8_1fff, 0x400c_1fff, FLASH_D, FLASH_D + 0x1_ffff, 0x4010_0000] { assert!(at(&b, a), "{a:#x} published"); }
    // the half page, the slot past the flash, an invalid slot, RTC SLOW, PSRAM, registers, below DRAM
    for a in [FLASH_D + 0x2_0000, FLASH_D + 0x3_0000, FLASH_D + 0x4_0000, 0x5000_0000, 0x3f80_0000, 0x3ff4_0000, 0x6000_0000, bus::DRAM_LOW - 4, 0x3ff8_2000] { assert!(!at(&b, a), "{a:#x} not published"); }
    b.write32(MMU, 1 << 8).unwrap();
    assert!(!at(&b, FLASH_D), "an invalid entry withdraws its page");
    b.write32(0x3ff1_2000 + 4, 1 << 8).unwrap();
    assert!(at(&b, FLASH_D + 0x1_0000), "the APP table maps nothing in this model");
    b.set_flash_size(4 << 20);
    assert!(at(&b, FLASH_D + 0x2_0000));
    check(&mut b);
    b.reboot([0; 6]);
    check(&mut b);
}

/// One access at a time over every edge of every mapping and random addresses: the same registers, trap, versions,
/// fault record and memory with and without native code, and the inline path taken exactly where it may be.
#[test]
fn compiled_accesses_match_the_interpreter() {
    let mut sides = [(bus(), cpu(true)), (bus(), cpu(false))];
    for (b, _) in &mut sides {
        for (i, a) in ACCESSES.iter().enumerate() { b.load_bytes(CODE + 16 * i as u32, &code(&[rri8(a.0, 3, 4), SELF])).unwrap(); }
    }
    let mut at: Vec<u32> = entries(&sides[0].0).iter().flat_map(|e| [e.lo, e.lo + 256, e.lo + 0x1000, e.hi - 256, e.hi]).flat_map(|edge| (0..12).map(move |d| edge - 6 + d)).collect();
    at.extend([0x5000_0000, 0x5000_1ffe, 0x5000_2000, 0x3f80_0000, FLASH_D + 0x2_7ffe, FLASH_D + 0x3_0000, 0, u32::MAX - 1]);
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut next = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 16) as u32 };
    let all = entries(&sides[0].0);
    for _ in 0..4000 { let e = all[next() as usize % all.len()]; at.push(e.lo + next() % (e.hi - e.lo)); }
    let (mut inline, mut helped) = (0, 0);
    for a in at.into_iter().filter(|a| a.wrapping_sub(CODE).wrapping_add(8) > 256) {
        for (i, &(_, size, store)) in ACCESSES.iter().enumerate() {
            let v = next();
            let mut seen = Vec::new();
            for (b, c) in &mut sides {
                (c.pc, c.ps, b.irq_dirty, b.last_fault, b.periph.misc.cur_pc) = (CODE + 16 * i as u32, 0, false, None, 0);
                c.set_ar(3, v); c.set_ar(4, a);
                let r = run_block(c, b, 1);
                let bytes: Vec<_> = (a.saturating_sub(4)..a.saturating_add(8)).map(|x| b.memory(x).map(|(m, o, _)| m[o])).collect();
                seen.push((r, c.pc, c.ps, c.epc, c.excvaddr, c.exccause, c.ar, b.last_fault, b.irq_dirty, bytes));
            }
            assert_eq!(seen[0], seen[1], "access {i} at {a:#x}");
            if xtensa_lx7::jit::AVAILABLE {
                // only a helper reports its pc
                let b = &sides[0].0;
                let e = b.fast_map.0[tlb_index(a)];
                let edge = store && (a & 255 < 3 || (a & 255) + size > 256);
                let may = a >= e.lo && a < e.hi && e.hi - a >= size && (!store || e.writable != 0) && !edge;
                assert_eq!(b.periph.misc.cur_pc == 0, may, "access {i} at {a:#x}: inline exactly where it may be");
                if may { inline += 1; } else { helped += 1; }
            }
        }
    }
    let [(x, cx), (y, _)] = &sides;
    assert!(x.page_ver == y.page_ver, "page versions");
    assert!(x.dram == y.dram && x.iram == y.iram && x.cache_ram == y.cache_ram && x.rtc_fast == y.rtc_fast && x.rtc_slow == y.rtc_slow && x.flash == y.flash && x.irom == y.irom && x.drom == y.drom);
    if xtensa_lx7::jit::AVAILABLE { assert!(cx.blocks.jit_instructions > 10_000 && inline > 10_000 && helped > 1_000, "{inline} inline, {helped} helped"); }
}

/// Run `f` on a compiled and an interpreted side; both must return the same.
fn both<T: PartialEq + std::fmt::Debug>(f: impl Fn(&mut SocBus, &mut Cpu) -> T) -> T {
    let [x, y] = [true, false].map(|jit| { let (mut b, mut c) = (bus(), cpu(jit)); let r = f(&mut b, &mut c); assert_eq!(c.blocks.jit_instructions > 0, jit && xtensa_lx7::jit::AVAILABLE); r });
    assert_eq!(x, y);
    x
}
/// Retire exactly `n` instructions from `pc`.
fn run(b: &mut SocBus, c: &mut Cpu, pc: u32, mut n: u32) -> Option<Trap> {
    c.pc = pc;
    while n > 0 { let (done, trap) = run_block(c, b, n); n -= done; if trap.is_some() { return trap; } }
    None
}
const MOVI_A3_1: [u8; 3] = [0x32, 0xa0, 1];
const MOVI_A3_2: [u8; 3] = [0x32, 0xa0, 2];
fn word(b: [u8; 3]) -> u32 { u32::from_le_bytes([b[0], b[1], b[2], SELF[0]]) }

#[test]
fn a_store_into_code_is_seen_by_the_next_run() {
    // On IRAM, and on RTC FAST with the store on the data bus and the code on the instruction bus.
    for (run_at, store_at) in [(bus::IRAM_LOW + 0x8100, bus::IRAM_LOW + 0x8100), (bus::RTC_FAST_I + 0x210, bus::RTC_FAST_D + 0x210)] {
        let seen = both(|b, c| {
            b.load_bytes(run_at, &code(&[MOVI_A3_1, SELF])).unwrap();
            b.load_bytes(CODE, &code(&[rri8(6, 5, 4), SELF])).unwrap();
            run(b, c, run_at, 1);
            let before = c.get_ar(3);
            c.set_ar(4, store_at); c.set_ar(5, word(MOVI_A3_2));
            run(b, c, CODE, 1);
            run(b, c, run_at, 1);
            (before, c.get_ar(3))
        });
        assert_eq!(seen, (1, 2), "{run_at:#x}");
    }
}

#[test]
fn a_dma_write_is_seen_by_compiled_loads_and_by_code_in_the_page() {
    let seen = both(|b, c| {
        b.load_bytes(CODE, &code(&[rri8(2, 3, 4), SELF])).unwrap();
        b.load_bytes(DRAM + 0x100, &code(&[MOVI_A3_1, SELF])).unwrap();
        c.set_ar(4, DRAM + 0x140);
        let mut seen = Vec::new();
        for (value, insn) in [(0x1111_2222, MOVI_A3_1), (0x3333_4444, MOVI_A3_2)] {
            assert!(b.dma_write_word(DRAM + 0x140, value) && b.dma_write_word(DRAM + 0x100, word(insn)));
            run(b, c, CODE, 1); seen.push(c.get_ar(3));
            run(b, c, DRAM + 0x100, 1); seen.push(c.get_ar(3));
        }
        seen
    });
    assert_eq!(seen, [0x1111_2222, 1, 0x3333_4444, 2]);
}

#[test]
fn rtc_fast_stores_are_read_through_the_other_bus() {
    let seen = both(|b, c| {
        // s32i a5, a4, 0; l32i a3, a6, 0
        b.load_bytes(CODE, &code(&[rri8(6, 5, 4), rri8(2, 3, 6), SELF])).unwrap();
        [(bus::RTC_FAST_D, bus::RTC_FAST_I), (bus::RTC_FAST_I, bus::RTC_FAST_D)].map(|(w, r)| {
            c.set_ar(4, w + 0x340); c.set_ar(6, r + 0x340); c.set_ar(5, w);
            run(b, c, CODE, 2);
            c.get_ar(3)
        })
    });
    assert_eq!(seen, [bus::RTC_FAST_D, bus::RTC_FAST_I]);
}

/// An MMU table write does not end a block, so the load behind it in the same block must see the new page.
#[test]
fn a_remap_inside_a_block_moves_the_next_load() {
    let expect = { let b = bus(); [0x40, PAGE + 0x40].map(|o| u32::from_le_bytes(b.flash[o..o + 4].try_into().unwrap())) };
    let seen = both(|b, c| {
        b.load_bytes(CODE, &code(&[rri8(6, 5, 6), rri8(2, 3, 4), SELF])).unwrap();
        c.set_ar(4, FLASH_D + 0x40); c.set_ar(6, MMU);
        let mut seen = Vec::new();
        for entry in [0, 1] { c.set_ar(5, entry); assert_eq!(run(b, c, CODE, 2), None); seen.push(c.get_ar(3)); }
        c.set_ar(5, 1 << 8);
        let trap = run(b, c, CODE, 2);
        (seen, trap, c.exccause, c.excvaddr, c.epc[1])
    });
    assert_eq!(seen.0, expect);
    assert!(matches!(seen.1, Some(Trap::Exception(_))), "an invalid page faults");
    assert_eq!((seen.2, seen.3, seen.4), (xtensa_lx7::state::exc::LOAD_PROHIBITED, FLASH_D + 0x40, CODE + 3));
}

/// ROM `Cache_Read_Disable` clears PRO_CACHE_ENABLE (DPORT_PRO_CACHE_CTRL_REG bit 3: IDF v5.5.4 and v4.4.8 dport_reg.h). The
/// model keeps the flash windows readable then, for the helpers and so for compiled code.
#[test]
fn a_flash_cache_disable_reads_the_same_compiled() {
    let seen = both(|b, c| {
        b.load_bytes(CODE, &code(&[rri8(6, 5, 6), rri8(2, 3, 4), SELF])).unwrap();
        c.set_ar(4, FLASH_D + 0x80); c.set_ar(6, 0x3ff0_0040);
        [1 << 3, 0, 1 << 3].map(|v| { c.set_ar(5, v); (run(b, c, CODE, 2), c.get_ar(3)) })
    });
    assert_eq!(seen[0], seen[1]);
}

/// While `ENA_HOLD` keeps the lines dirty, a compiled load still ends its block.
#[test]
fn dirty_interrupt_lines_end_a_block_at_a_load() {
    let (mut b, mut c) = (bus(), cpu(true));
    b.load_bytes(CODE, &code(&[rri8(2, 3, 4), rri8(2, 5, 4), SELF])).unwrap();
    c.set_ar(4, DRAM);
    c.pc = CODE; assert_eq!(run_block(&mut c, &mut b, 8).0, 3, "clean lines: the whole block");
    b.irq_dirty = true;
    c.pc = CODE; assert_eq!(run_block(&mut c, &mut b, 8).0, 1, "dirty lines: one load");
}
