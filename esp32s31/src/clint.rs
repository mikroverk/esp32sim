//! The two HP cores' CLINTs: MSIP raises the machine software interrupt; MTIME reads 0 and the
//! other timer registers keep what is written.
// IDF v6.1 has no CLINT header for the S31. The addresses are the esp32s31 PAC 0.4.0's (generated
// from Espressif's SVD): `CLINT` at 0x1000_0000 reaches the CLINT of the core that makes the
// access, `CLINT_OTHER_CORE` at 0x1001_0000 the other core's. Both sit in IDF v6.1's CPU-subsystem
// region (components/soc/esp32s31/include/soc/soc.h: SOC_CPU_SUBSYSTEM_LOW 0x10000000). The
// layout is the PAC's and the one IDF v6.1 gives the C5 and H4
// (components/soc/esp32c5/include/soc/clint_reg.h): MINT_SIP at 0x0 (bit 0, R/W, reset 0),
// MTIMECMP at 0x4000, TIMECTL at 0x4010, MTIME at 0xBFF8; the PAC adds MTIMELOAD at 0x4008.
// Not compared with silicon.
pub const CLINT_BASE: u32 = 0x1000_0000;
pub const CLINT_OTHER_BASE: u32 = 0x1001_0000;
/// The PAC's register block: MTIME ends at 0xC000.
const SIZE: u32 = 0xc000;
/// The CLIC ID of the machine software interrupt. The CLIC's local IDs 0-15 are the bits of
/// `mip`, MSIP among them at 3 (RISC-V CLIC specification, "CLIC Interrupt ID ordering"); esp-hal
/// 1.3 binds its handler there (`CLINT_INTERRUPT = CpuInterrupt::Interrupt3`,
/// src/interrupt/ipc/riscv.rs).
pub const MSIP_ID: usize = 3;
/// MTIMECMP, MTIMELOAD (two words each), MTIMECTL, MTIME (two words).
const TIMER_REGS: [u32; 7] = [0x4000, 0x4004, 0x4008, 0x400c, 0x4010, 0xbff8, 0xbffc];
/// MTIME's two words, read-only in the PAC (`MTIME (r)`; IDF v6.1's C5 and H4 clint_reg.h mark
/// MTIME_H RO but MTIME_L R/W): a write to them is taken and dropped.
const MTIME: [u32; 2] = [0xbff8, 0xbffc];

/// Nothing counts MTIME or compares it with MTIMECMP, so MTIME reads 0: on the S31 esp-hal 1.3
/// keeps only MSIP across light sleep (its `saved_region_map!` for esp32s31,
/// src/rtc_cntl/cpu_retention/software/mod.rs), and IDF ticks from SYSTIMER. MTIMECMP, MTIMELOAD
/// and MTIMECTL keep all 32 bits written, from reset 0. The PAC gives MTIMECTL MTIME_EN (bit 0,
/// "implemented in the CLINT of core 0 only"), MTIME_OVF (bit 1, cleared by writing 0) and
/// MTIME_SAM (bits 3:2), reset 0x01; IDF v6.1's C5 and H4 headers put COUNTER_OVERFLOW at bit 3 and
/// SAMPLING_MODE at bits 5:4, reset 0. Whoever makes MTIME count should settle MTIMECTL first.
/// MSIP survives a core reset, as esp-hal expects ("A machine software interrupt survives a CPU
/// reset", src/interrupt/riscv.rs); a chip reset builds a new bus.
#[derive(Default)]
pub struct Clint { msip: [bool; 2], timer: [[u32; TIMER_REGS.len()]; 2] }
impl Clint {
    /// The core whose CLINT an access by `hart` reaches and the offset in it, for an access of
    /// `bytes` that lies inside one of the two windows.
    pub fn decode(address: u32, bytes: usize, hart: usize) -> Option<(usize, u32)> {
        let (core, base) = if address >= CLINT_OTHER_BASE { (hart ^ 1, CLINT_OTHER_BASE) } else { (hart, CLINT_BASE) };
        let off = address.checked_sub(base)?;
        off.checked_add(bytes as u32).filter(|&end| end <= SIZE).map(|_| (core & 1, off))
    }
    /// Each core's MSIP, the input of its CLIC ID 3.
    pub fn msip(&self) -> [bool; 2] { self.msip }
    /// The word at `off` (word-aligned), or `None` where the block has no register.
    pub fn read(&self, core: usize, off: u32) -> Option<u32> {
        if off == 0 { return Some(u32::from(self.msip[core])); }
        TIMER_REGS.iter().position(|&r| r == off).map(|i| self.timer[core][i])
    }
    /// A write of the bits in `mask` to the word at `off`; false where the block has no register.
    pub fn write(&mut self, core: usize, off: u32, value: u32, mask: u32) -> bool {
        if off == 0 { if mask & 1 != 0 { self.msip[core] = value & 1 != 0; } return true; }
        if MTIME.contains(&off) { return true; }
        let Some(i) = TIMER_REGS.iter().position(|&r| r == off) else { return false };
        let word = &mut self.timer[core][i];
        *word = (*word & !mask) | (value & mask);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_core_reaches_its_own_clint_and_the_other_cores_through_the_alias() {
        assert_eq!(Clint::decode(CLINT_BASE, 4, 0), Some((0, 0))); assert_eq!(Clint::decode(CLINT_BASE, 4, 1), Some((1, 0)));
        assert_eq!(Clint::decode(CLINT_OTHER_BASE, 4, 0), Some((1, 0))); assert_eq!(Clint::decode(CLINT_OTHER_BASE + 0xbffc, 4, 1), Some((0, 0xbffc)));
        assert_eq!(Clint::decode(CLINT_BASE + 0xbffc, 8, 0), None, "an access across the end");
        for a in [CLINT_BASE - 1, CLINT_BASE + SIZE, CLINT_OTHER_BASE + SIZE, 0x1080_0000, u32::MAX] { assert_eq!(Clint::decode(a, 1, 0), None, "{a:#x}"); }
    }
    #[test]
    fn msip_is_bit_0_per_core_and_the_writable_timer_registers_keep_what_is_written() {
        let mut c = Clint::default();
        assert!(c.write(1, 0, 0xffff_ffff, !0)); assert_eq!(c.msip(), [false, true]); assert_eq!(c.read(1, 0), Some(1)); assert_eq!(c.read(0, 0), Some(0));
        assert!(c.write(1, 0, 0, 0xff00)); assert_eq!(c.msip(), [false, true], "a write without lane 0 leaves MSIP alone");
        assert!(c.write(1, 0, 0, 0xff)); assert_eq!(c.msip(), [false, false]);
        assert!(c.write(0, 0x4000, 0x1234_5678, !0)); assert!(c.write(0, 0x4000, 0xab00, 0xff00));
        assert_eq!(c.read(0, 0x4000), Some(0x1234_ab78)); assert_eq!(c.read(1, 0x4000), Some(0));
        for off in MTIME { assert!(c.write(0, off, 0x1234_5678, !0)); assert_eq!(c.read(0, off), Some(0), "MTIME is read-only"); }
        for off in [0x4, 0x3ffc, 0x4014, 0xbff4] { assert_eq!(c.read(0, off), None, "{off:#x}"); assert!(!c.write(0, off, 1, !0)); }
    }
}
