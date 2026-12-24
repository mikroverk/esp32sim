//! The classic ESP32's plain memory as natively compiled code reaches it (`Bus::fast_mem`, EX282): one entry per
//! 64 KiB page of internal SRAM, mask ROM, RTC FAST and mapped flash. Everything else stays on the bus helpers:
//! registers, PSRAM (its cache gates are checked per access, `psram.rs`) and RTC SLOW, whose page shares a slot
//! with flash at 0x4010_0000.
//!
//! The table is filled eagerly (at power-up, when the flash is replaced and at each MMU table write) and never on a
//! miss, so the interpreter and the helpers pay nothing for it. A missing entry only costs a helper call.
use crate::bus::{self, SocBus, PAGE};
use xtensa_lx7::bus::{tlb_index, FastMem, TlbEntry, TLB_ENTRIES};

/// What generated code gets while the interrupt lines are dirty: every access takes its helper.
static NOTHING: [TlbEntry; TLB_ENTRIES] = [TlbEntry::EMPTY; TLB_ENTRIES];

/// The published entries. Their host pointers name the buffers of the `SocBus` that owns this table.
pub(crate) struct FastMap(Box<[TlbEntry; TLB_ENTRIES]>);
impl FastMap {
    pub(crate) fn new() -> Self { FastMap(Box::new(NOTHING)) }
    /// Publish guest `[lo, hi)` as the bytes from `base`, a buffer at least that long.
    fn map(&mut self, lo: u32, hi: u32, base: *mut u8, writable: bool) {
        let mut at = lo;
        while at < hi {
            let end = ((at | (PAGE as u32 - 1)) + 1).min(hi);
            // `code: 1`: every store moves its page's version, as `SocBus::written` does
            self.0[tlb_index(at)] = TlbEntry { lo: at, hi: end, base: base.wrapping_add((at - lo) as usize), vbase: SocBus::version_page(at) as u32, writable: writable as u16, code: 1, ..TlbEntry::EMPTY }.with_span();
            at = end;
        }
    }
}

impl SocBus {
    /// Publish the memory whose address never changes. The buffers may not be replaced afterwards.
    pub(crate) fn publish_memory(&mut self) {
        let m = &mut self.fast_map;
        // From the documented start of DRAM: the reset-integrity payload below it is not 256-byte aligned.
        let dram = self.dram[(bus::DRAM_LOW - bus::ROM_DRAM_LOW) as usize..].as_mut_ptr();
        m.map(bus::DRAM_LOW, bus::DRAM_HIGH, dram, true);
        m.map(bus::IRAM_LOW, bus::IRAM_HIGH, self.iram.as_mut_ptr(), true);
        m.map(bus::IROM_MASK_HIGH, bus::IRAM_LOW, self.cache_ram.as_mut_ptr(), true);
        m.map(bus::IROM_MASK_LOW, bus::IROM_MASK_HIGH, self.irom.as_mut_ptr(), false);
        m.map(bus::DROM_MASK_LOW, bus::DROM_MASK_HIGH, self.drom.as_mut_ptr(), false);
        // the same bytes and versions on the data and the instruction bus
        for lo in [bus::RTC_FAST_D, bus::RTC_FAST_I] { m.map(lo, lo + self.rtc_fast.len() as u32, self.rtc_fast.as_mut_ptr(), true); }
        self.publish_flash();
    }
    /// Publish every flash window page again, after the flash buffer was replaced.
    pub(crate) fn publish_flash(&mut self) { for slot in 0..128 { self.publish_flash_page(slot); } }
    /// Publish or withdraw the window page behind PRO MMU entry `slot`, which `flash_off` uses for both cores. A page
    /// that is not wholly inside the flash stays with the helpers, which check each access.
    pub(crate) fn publish_flash_page(&mut self, slot: usize) {
        let Some(addr) = Self::mmu_address(slot) else { return };
        self.fast_map.0[tlb_index(addr)] = TlbEntry::EMPTY;
        let Some(off) = self.flash_off(addr) else { return };
        if let Some(page) = self.flash.get_mut(off..off + PAGE) { let base = page.as_mut_ptr(); self.fast_map.map(addr, addr + PAGE as u32, base, false); }
    }
    /// A helper ends the block after an access while the lines are dirty (`block_break`), which is also what counts
    /// down `ENA_HOLD`. An inline access would not, so a block that starts with dirty lines gets no entries. Lines
    /// that become dirty inside a block do so in a helper, which ends it.
    #[inline(always)]
    pub(crate) fn published(&mut self) -> FastMem {
        FastMem { tlb: if self.irq_dirty { NOTHING.as_ptr() } else { self.fast_map.0.as_ptr() }, page_ver: self.page_ver.as_mut_ptr() }
    }
}

#[cfg(test)]
#[path = "fast_mem_tests.rs"]
mod tests;
