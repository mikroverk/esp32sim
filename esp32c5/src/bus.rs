//! ESP32-C5 memory map.
//!
//! One address space for instructions and data, as on the C6 (IDF v5.5.4
//! components/soc/esp32c5/include/soc/soc.h:148-201): the 320 KB mask ROM at `0x4000_0000`, 384 KB
//! of HP SRAM at `0x4080_0000`, 16 KB of LP SRAM at `0x5000_0000`, and a 32 MB cache window at
//! `0x4200_0000` shared by flash and PSRAM behind a 512-entry MMU of 64 KB pages, programmed
//! through SPI0's item index/content registers (include/soc/ext_mem_defs.h:19-68: SOC_MMU_VALID
//! bit 10, SOC_MMU_ACCESS_SPIRAM bit 9, the page in bits 8:0; hal/esp32c5/include/hal/mmu_ll.h:226-227).

use crate::periph::{Peripherals, CLIC_BASE, CLIC_END, PERIPH_BASE, PERIPH_END};
use riscv_rv32::bus::{Bus, Fault, PREV_PAGE_BYTES, VPAGE_SHIFT};

/// GPIO matrix output signal of RMT TX channel 0 (IDF v5.5.4 soc/esp32c5/include/soc/gpio_sig_map.h:117,
/// RMT_SIG_OUT0_IDX 64; 71 on the C6); channel n is this + n.
pub const RMT_SIG_OUT0: u32 = 64;
pub const ROM_LOW: u32 = 0x4000_0000;
pub const ROM_HIGH: u32 = 0x4005_0000;
pub const SRAM_LOW: u32 = 0x4080_0000;
pub const SRAM_HIGH: u32 = 0x4086_0000;
pub const LP_SRAM_LOW: u32 = 0x5000_0000;
pub const LP_SRAM_HIGH: u32 = 0x5000_4000;
pub const FLASH_LOW: u32 = 0x4200_0000;
pub const FLASH_HIGH: u32 = 0x4400_0000;
pub const MMU_ENTRIES: usize = 512;
/// SOC_MMU_VALID; bits 8:0 are the flash page, bit 9 selects PSRAM (none on the C5HF4)
pub const MMU_VALID: u32 = 1 << 10;
pub const MMU_SPIRAM: u32 = 1 << 9;
/// SPI0 registers the MMU is driven through (IDF v5.5.4 soc/esp32c5/register/soc/spi_mem_c_reg.h:3750-3774)
pub const SPI_MMU_ITEM_CONTENT: u32 = 0x37c;
pub const SPI_MMU_ITEM_INDEX: u32 = 0x380;
pub const SPI_MMU_POWER_CTRL: u32 = 0x384;

/// Decoded-code versions (`Bus::page_versions`): one counter per 256-byte page of HP SRAM, then of
/// LP SRAM, one for the mask ROM and one for everything the flash window shows. HP and LP SRAM have
/// one address for instruction and data access (soc.h:158-167), so a page has one version.
pub(crate) const SRAM_PAGES: usize = ((SRAM_HIGH - SRAM_LOW) >> VPAGE_SHIFT) as usize;
const LP_PAGES: usize = ((LP_SRAM_HIGH - LP_SRAM_LOW) >> VPAGE_SHIFT) as usize;
const ROM_CODE: usize = SRAM_PAGES + LP_PAGES;
const FLASH_CODE: usize = ROM_CODE + 1;
const CODE_PAGES: usize = FLASH_CODE + 1;
/// Every bus starts its versions where no earlier bus's can still be.
static CODE_EPOCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// A write of `n` bytes at `addr` into the memory at `base` whose page versions are `ver`: move
/// the versions of the pages it touches, and of the page before when it reaches into its first
/// three bytes (a four-byte instruction there starts on that page).
#[inline(always)]
fn bump_code(ver: &mut [u32], base: u32, addr: u32, n: usize) {
    let Some(off) = addr.checked_sub(base) else { return };
    let first = (off.saturating_sub(PREV_PAGE_BYTES) >> VPAGE_SHIFT) as usize;
    let last = ((off as usize).saturating_add(n.max(1) - 1)) >> VPAGE_SHIFT;
    for v in ver.iter_mut().take(last.saturating_add(1)).skip(first) { *v = v.wrapping_add(1); }
}

pub struct SocBus {
    pub rom: Vec<u8>,
    pub sram: Vec<u8>,
    pub lp_sram: Vec<u8>,
    pub flash: Vec<u8>,
    pub mmu: Vec<u32>,
    pub mmu_index: u32,
    /// SPI_MEM_MMU_POWER_CTRL: bits 4:3 select the page size (0 = 64 KB, ...; IDF only uses 64 KB,
    /// hal/esp32c5/include/hal/mmu_ll.h:82-98)
    pub mmu_power_ctrl: u32,
    pub periph: Peripherals,
    /// `Bus::page_versions`: see `CODE_PAGES`. Code that changes `sram`, `lp_sram`, `rom`,
    /// `flash` or `mmu` directly instead of through the bus calls `invalidate_code`.
    pub(crate) code_ver: Vec<u32>,
    /// a bare module: nothing on the pins
    pub board: esp_soc::Board,
    pub cycles: u64,
    pub last_fault: Option<(u32, bool)>,
    /// a peripheral write may have moved an interrupt line: re-derive before the next instruction
    pub irq_dirty: bool,
    /// A UART interrupt enable was written: its level is presented after the delivery latency.
    ena_latency: esp_periph::uart::EnaLatency,
    /// Host input is queued on a UART or an INT_ENA latency is pending.
    pub(crate) uart_busy: bool,
    /// GPIO edges for observers, while one wants them: (cycle, pin, level)
    pub gpio_events: Option<Vec<(u64, u8, bool)>>,
    pub debug: esp_soc::DebugFlags,
}

impl SocBus {
    /// Restore inputs driven by the persistent board.
    pub fn attach_board_devices(&mut self) {
        for (pin, level) in self.board.input_levels() {
            self.irq_dirty |= self.periph.gpio.g.set_input(pin, level);
        }
        for pin in self.board.released_inputs() { esp_soc::SocBus::gpio_release_input(self, pin); }
    }

    pub fn new(flash_size: usize, mac: [u8; 6]) -> Self {
        let mut periph = Peripherals::new(mac);
        // the C5HF4's in-package XMC flash: JEDEC 0x46 0x40, capacity byte log2(size) (`set_flash_size`)
        let jedec = [0x46, 0x40, flash_size.trailing_zeros() as u8];
        periph.spi0.0.jedec = jedec; periph.spi1.0.jedec = jedec;
        SocBus {
            rom: vec![0; (ROM_HIGH - ROM_LOW) as usize],
            sram: vec![0; (SRAM_HIGH - SRAM_LOW) as usize],
            lp_sram: vec![0; (LP_SRAM_HIGH - LP_SRAM_LOW) as usize],
            flash: vec![0xff; flash_size],
            mmu: vec![0; MMU_ENTRIES], mmu_index: 0, mmu_power_ctrl: 0,
            periph, code_ver: vec![CODE_EPOCH.fetch_add(1 << 20, std::sync::atomic::Ordering::Relaxed); CODE_PAGES], board: Box::new(esp_soc::NoBoard),
            cycles: 0, last_fault: None, irq_dirty: true, ena_latency: Default::default(), uart_busy: false, gpio_events: None, debug: Default::default(),
        }
    }

    /// Decoded code may no longer match anything: after changing memory or the MMU from outside
    /// the guest's own accesses.
    pub fn invalidate_code(&mut self) { for v in &mut self.code_ver { *v = v.wrapping_add(1); } }
    /// What the flash window shows may have changed: the array or the MMU.
    pub(crate) fn invalidate_flash_code(&mut self) { self.code_ver[FLASH_CODE] = self.code_ver[FLASH_CODE].wrapping_add(1); }
    /// `n` bytes at `addr` changed outside a guest store: move the versions of what they overlap.
    fn bump_range(&mut self, addr: u32, n: usize) {
        let end = u64::from(addr) + n.max(1) as u64;
        for (low, high, pages) in [(SRAM_LOW, SRAM_HIGH, 0..SRAM_PAGES), (LP_SRAM_LOW, LP_SRAM_HIGH, SRAM_PAGES..ROM_CODE), (ROM_LOW, ROM_HIGH, ROM_CODE..ROM_CODE + 1)] {
            if u64::from(low) >= end || addr >= high { continue; }
            let start = addr.max(low);
            if low == ROM_LOW { self.code_ver[ROM_CODE] = self.code_ver[ROM_CODE].wrapping_add(1); }
            else { bump_code(&mut self.code_ver[pages], low, start, (end.min(u64::from(high)) - u64::from(start)) as usize); }
        }
    }

    /// A guest store of the low `n` bytes of `v` to HP or LP SRAM, moving its pages' versions.
    /// False where there is no writable memory (the caller faults).
    #[inline(always)]
    fn store(&mut self, addr: u32, v: u32, n: usize) -> bool {
        let (mem, ver, base) = match addr {
            SRAM_LOW..SRAM_HIGH => (&mut self.sram[..], &mut self.code_ver[..SRAM_PAGES], SRAM_LOW),
            LP_SRAM_LOW..LP_SRAM_HIGH => (&mut self.lp_sram[..], &mut self.code_ver[SRAM_PAGES..ROM_CODE], LP_SRAM_LOW),
            _ => return false,
        };
        let o = (addr - base) as usize;
        let Some(dst) = mem.get_mut(o..o + n) else { return false };
        dst.copy_from_slice(&v.to_le_bytes()[..n]);
        bump_code(ver, base, addr, n);
        true
    }

    /// log2 of the MMU page size
    #[inline]
    pub fn page_shift(&self) -> u32 { 16 - ((self.mmu_power_ctrl >> 3) & 3) }

    /// Resolve to (buffer, offset). The flash window goes through the MMU; a PSRAM entry has nothing behind it.
    #[inline(always)]
    fn resolve(&mut self, addr: u32) -> Option<(&mut Vec<u8>, usize)> {
        match addr {
            SRAM_LOW..SRAM_HIGH => Some((&mut self.sram, (addr - SRAM_LOW) as usize)),
            ROM_LOW..ROM_HIGH => Some((&mut self.rom, (addr - ROM_LOW) as usize)),
            LP_SRAM_LOW..LP_SRAM_HIGH => Some((&mut self.lp_sram, (addr - LP_SRAM_LOW) as usize)),
            FLASH_LOW..FLASH_HIGH => {
                let shift = self.page_shift();
                let idx = ((addr - FLASH_LOW) >> shift) as usize;
                let entry = *self.mmu.get(idx)?;
                if entry & MMU_VALID == 0 || entry & MMU_SPIRAM != 0 { return None; }
                let off = (((entry & 0x1ff) as usize) << shift) + (addr & ((1 << shift) - 1)) as usize;
                if off < self.flash.len() { Some((&mut self.flash, off)) } else { None }
            }
            _ => None,
        }
    }

    /// The four bytes `fetch` returns at `pc`; past the end of a backing buffer they read as zero.
    #[inline(always)]
    fn fetch_bytes(&mut self, pc: u32) -> Option<[u8; 4]> {
        match self.resolve(pc) {
            Some((b, o)) if o < b.len() => {
                if let Some(w) = b.get(o..o + 4) { return Some([w[0], w[1], w[2], w[3]]); }
                let mut r = [0u8; 4];
                for (i, x) in r.iter_mut().enumerate() { if let Some(&v) = b.get(o + i) { *x = v; } }
                Some(r)
            }
            _ => None,
        }
    }

    #[inline]
    fn is_periph(addr: u32) -> bool { (PERIPH_BASE..PERIPH_END).contains(&addr) || (CLIC_BASE..CLIC_END).contains(&addr) }

    fn periph_read(&mut self, addr: u32, size: u32) -> u32 {
        let w = if (CLIC_BASE..CLIC_END).contains(&addr) {
            self.periph.clic_read((addr & !3) - CLIC_BASE)
        } else if (addr & !0xfff) == PERIPH_BASE + 0x2000 && matches!(addr & 0xffc, SPI_MMU_ITEM_CONTENT | SPI_MMU_ITEM_INDEX | SPI_MMU_POWER_CTRL) {
            match addr & 0xffc {
                SPI_MMU_ITEM_CONTENT => self.mmu[(self.mmu_index as usize) & (MMU_ENTRIES - 1)],
                SPI_MMU_ITEM_INDEX => self.mmu_index,
                _ => self.mmu_power_ctrl,
            }
        } else {
            // USB FIFO reads can present the next packet and raise RECV_PKT before tick
            // (usb_serial_jtag_reg.h: EP1_REG +0, the C6's offsets).
            self.irq_dirty |= addr & !3 == 0x6000_f000;
            let uart = match addr & !3 { 0x6000_0000 => Some(0), 0x6000_1000 => Some(1), _ => None };
            let before = uart.map(|i| self.periph.uart[i].irq());
            let mut w = self.periph.read32(addr & !3);
            // SPI1's data buffer (SPI_MEM_W0-15, 0x58-0x94) while a read sampled outside the window
            if (0x6000_3058..=0x6000_3094).contains(&(addr & !3)) && !self.flash_sample_ok() { w = !w; }
            // RXFIFO_FULL follows the FIFO level: a falling level must reach the CPU.
            if let (Some(i), Some(before)) = (uart, before) { self.irq_dirty |= self.periph.uart[i].irq() != before; }
            w
        };
        match size { 1 => (w >> ((addr & 3) * 8)) & 0xff, 2 => (w >> ((addr & 2) * 8)) & 0xffff, _ => w }
    }

    fn periph_write(&mut self, addr: u32, v: u32, size: u32) {
        let a = addr & !3;
        let merge = |old: u32| match size {
            4 => v,
            1 => { let sh = (addr & 3) * 8; (old & !(0xff << sh)) | ((v & 0xff) << sh) }
            _ => { let sh = (addr & 2) * 8; (old & !(0xffff << sh)) | ((v & 0xffff) << sh) }
        };
        if (CLIC_BASE..CLIC_END).contains(&a) {
            // the CLIC's control words are four byte registers: a byte write touches its own only
            let lanes = match size { 4 => 0xf, 1 => 1 << (addr & 3), _ => 3 << (addr & 2) };
            self.periph.clic.write(a - CLIC_BASE, merge(0), lanes);
            self.irq_dirty = true;
            return;
        }
        if (a & !0xfff) == PERIPH_BASE + 0x2000 {
            match a & 0xfff {
                // What the flash window shows changes with an entry or the page size.
                SPI_MMU_ITEM_CONTENT => {
                    let e = &mut self.mmu[(self.mmu_index as usize) & (MMU_ENTRIES - 1)];
                    let new = merge(*e) & 0xfff;   // SOC_MMU_SENSITIVE bit 11 and below
                    if new != *e { *e = new; self.invalidate_flash_code(); }
                    return;
                }
                SPI_MMU_ITEM_INDEX => { self.mmu_index = merge(self.mmu_index) & 0x1ff; return; }
                SPI_MMU_POWER_CTRL => {
                    let new = merge(self.mmu_power_ctrl);
                    if new != self.mmu_power_ctrl { self.mmu_power_ctrl = new; self.invalidate_flash_code(); }
                    return;
                }
                _ => {}
            }
        }
        // A sub-word store to a UART FIFO must not read (pop) a received byte to merge into.
        let v = if size == 4 { v } else if matches!(a, 0x6000_0000 | 0x6000_1000) { merge(0) } else { merge(self.periph.read32(a)) };
        let ena_port = match a { 0x6000_000c => Some(0), 0x6000_100c => Some(1), _ => None };
        let old_ena = ena_port.map_or(0, |i| self.periph.uart[i].int_ena);
        let old_drive = (self.periph.gpio.g.enable, self.periph.gpio.g.out);
        self.periph.write32(a, v);
        if old_drive != (self.periph.gpio.g.enable, self.periph.gpio.g.out) { self.deliver_gpio_output(); }
        // A SPI flash command must complete before the guest reads its result.
        if self.periph.spi_exec { self.run_spi(); }
        // Interrupt delivery has latency on silicon (see the C6's bus): a UART enable is presented late.
        match ena_port {
            Some(i) => { if self.ena_latency.on_write(old_ena, self.periph.uart[i].int_ena) { self.irq_dirty = true; } else { self.uart_busy = true; } }
            None => self.irq_dirty = true,
        }
        // A write that enables the receive timeout while bytes wait starts its count (`Uart::needs_time`).
        if let Some(i) = match a & !0xfff { 0x6000_0000 => Some(0), 0x6000_1000 => Some(1), _ => None } { if self.periph.uart[i].needs_time() { self.uart_busy = true; } }
    }

    /// Whether an SPI1 flash read under timing calibration samples its data. IDF's MSPI timing tuning
    /// at 80 MHz reads the bootloader area once per (DIN_MODE, DIN_NUM, EXTRA_DUMMY) point of a 14-entry
    /// table and takes the middle of the longest run of good reads, but rejects a run longer than six
    /// as implausible ("tuning fail", MSPI_TIMING_FLASH_CONSECUTIVE_LEN_MAX 6; IDF v5.5.4
    /// esp_hw_support/mspi_timing_tuning/port/esp32c5/mspi_timing_tuning_configs.h:55-63,124-127,
    /// tuning_scheme_impl/mspi_timing_by_mspi_delay.c:270-290). A flash that answers at every point is
    /// therefore not what silicon is. The model passes the five points around IDF's default (index 4,
    /// {3, 1, 2}): indices 2-6, so the tuning ends where IDF's default is. The real window is not known.
    /// Registers: SPI1 TIMING_CALI (0x180: TIMING_CALI bit 1, EXTRA_DUMMY_CYCLELEN 4:2), SPI0
    /// DIN_MODE (0x184, DIN0_MODE 2:0) and DIN_NUM (0x188, DIN0_NUM 1:0) (soc/esp32c5/register/soc/
    /// spi_mem_c_reg.h:2344-2475, spi1_mem_reg.h:1480; hal/esp32c5/include/hal/mspi_ll.h:186-218).
    fn flash_sample_ok(&mut self) -> bool {
        use esp_periph::Device;
        let cali = Device::read(&mut self.periph.spi1.0, 0x180);
        if cali & 2 == 0 { return true; }
        let mode = Device::read(&mut self.periph.spi0.0, 0x184) & 7;
        let num = Device::read(&mut self.periph.spi0.0, 0x188) & 3;
        matches!((mode, num, (cali >> 2) & 7), (2, 0, 1) | (0, 0, 0) | (3, 1, 2) | (2, 3, 2) | (2, 2, 2))
    }

    fn deliver_gpio_output(&mut self) {
        let g = &mut self.periph.gpio.g;
        if let Some(ev) = &mut self.gpio_events { for &(pin, level) in &g.changes { ev.push((self.cycles, pin, level)); } }
        self.board.gpio_output_at(self.cycles, &g.changes, g.enable, g.out);
        g.changes.clear();
    }

    /// Execute a pending SPI1 command against the flash image.
    fn run_spi(&mut self) {
        self.periph.spi_exec = false;
        let mut no_psram = Vec::new();
        self.periph.spi1.0.execute(&mut self.flash, &mut no_psram);
        // Only a program or erase (a dirty range) changes what the flash window shows.
        if !self.periph.spi1.0.dirty.is_empty() { self.invalidate_flash_code(); }
        self.periph.spi1.0.dirty.clear();
    }

    /// Write straight into flash (image loaders, not the guest).
    pub fn write_flash(&mut self, offset: usize, data: &[u8]) -> Result<(), String> {
        let target = self.flash.get_mut(offset..).and_then(|tail| tail.get_mut(..data.len()))
            .ok_or("flash image too large")?;
        target.copy_from_slice(data);
        self.invalidate_flash_code();
        Ok(())
    }

    pub fn load_bytes(&mut self, addr: u32, data: &[u8]) -> Result<(), String> {
        // The mask ROM ELF links .eh_frame_hdr/.eh_frame at address 0 (esp32c5_rev100_rom.elf); nothing reads them.
        // Below the CPU subsystem (0x20000000, soc.h:200) there is no memory.
        if addr < 0x2000_0000 { return Ok(()); }
        if (FLASH_LOW..FLASH_HIGH).contains(&addr) { return Ok(()); }
        self.bump_range(addr, data.len());
        for (i, b) in data.iter().enumerate() {
            let a = addr.wrapping_add(i as u32);
            match self.resolve(a) {
                Some((buf, off)) if off < buf.len() => buf[off] = *b,
                _ => return Err(format!("load: address {:#010x} not mapped", a)),
            }
        }
        Ok(())
    }

    /// Each UART's configured baud rate, for pacing queued host input.
    fn uart_bauds(&self) -> [Option<u32>; 2] { std::array::from_fn(|port| self.periph.uart_route(port).baud) }
    /// Release host bytes queued by `uart_input` at the configured baud rate, and count receive timeouts.
    #[cold]
    #[inline(never)]
    fn pace_uart_input(&mut self, cycles: u32) {
        let bauds = self.uart_bauds();
        self.irq_dirty |= esp_periph::uart::pace_input(self.periph.uart.iter_mut().zip(bauds), cycles as u64, crate::periph::CPU_HZ);
        self.uart_busy = self.ena_latency.pending() || self.periph.uart.iter().any(|u| u.needs_time());
    }
    /// Cycles an idle core may skip before queued UART input, a receive timeout or a pending INT_ENA level is due.
    #[cold]
    #[inline(never)]
    pub(crate) fn uart_deadline(&self) -> Option<u64> {
        if !self.uart_busy { return None; }
        let input = if self.periph.uart.iter().any(|u| u.needs_time()) {
            esp_periph::uart::input_deadline(self.periph.uart.iter().zip(self.uart_bauds()), crate::periph::CPU_HZ)
        } else { None };
        input.into_iter().chain(self.ena_latency.deadline()).min()
    }

    fn devices(&mut self, cycles: u32) {
        if self.periph.spi_exec { self.run_spi(); }
        self.irq_dirty |= esp_periph::Dispatch::tick(&mut self.periph, cycles as u64);
        if self.uart_busy { self.pace_uart_input(cycles); }
        if !self.periph.gpio.g.changes.is_empty() { self.deliver_gpio_output(); }
        if !self.periph.rmt.rmt.done.is_empty() { self.deliver_rmt_frames(); }
    }

    /// Every pin the GPIO matrix routes a finished transmitter's signal to receives its frame.
    #[cold]
    #[inline(never)]
    fn deliver_rmt_frames(&mut self) {
        for (ch, bits) in std::mem::take(&mut self.periph.rmt.rmt.done) {
            for pin in esp_soc::pins::ChipPins::C5.routes(&self.periph.gpio.g, &self.periph.io_mux).output_pins(RMT_SIG_OUT0 + ch as u32) { self.board.rmt_frame(pin, &bits); }
        }
        self.irq_dirty = true;
    }
}

macro_rules! rd {
    ($self:ident, $addr:expr, $n:expr, $conv:expr) => {{
        let addr = $addr;
        match $self.resolve(addr) {
            Some((b, o)) if b.len().saturating_sub(o) >= $n => Ok($conv(&b[o..o + $n])),
            _ => { $self.last_fault = Some((addr, false)); Err(Fault::Unmapped) }
        }
    }};
}

impl Bus for SocBus {
    fn read8(&mut self, addr: u32) -> Result<u8, Fault> {
        if Self::is_periph(addr) { return Ok(self.periph_read(addr, 1) as u8); }
        rd!(self, addr, 1, |b: &[u8]| b[0])
    }
    fn read16(&mut self, addr: u32) -> Result<u16, Fault> {
        if Self::is_periph(addr) { return Ok(self.periph_read(addr, 2) as u16); }
        rd!(self, addr, 2, |b: &[u8]| u16::from_le_bytes([b[0], b[1]]))
    }
    fn read32(&mut self, addr: u32) -> Result<u32, Fault> {
        if Self::is_periph(addr) { return Ok(self.periph_read(addr, 4)); }
        rd!(self, addr, 4, |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    // Only HP and LP SRAM are writable; the mask ROM and the flash window fault.
    fn write8(&mut self, addr: u32, v: u8) -> Result<(), Fault> {
        if Self::is_periph(addr) { self.periph_write(addr, v as u32, 1); return Ok(()); }
        if self.store(addr, v as u32, 1) { Ok(()) } else { self.last_fault = Some((addr, true)); Err(Fault::Prohibited) }
    }
    fn write16(&mut self, addr: u32, v: u16) -> Result<(), Fault> {
        if Self::is_periph(addr) { self.periph_write(addr, v as u32, 2); return Ok(()); }
        if self.store(addr, v as u32, 2) { Ok(()) } else { self.last_fault = Some((addr, true)); Err(Fault::Prohibited) }
    }
    fn write32(&mut self, addr: u32, v: u32) -> Result<(), Fault> {
        if Self::is_periph(addr) { self.periph_write(addr, v, 4); return Ok(()); }
        if self.store(addr, v, 4) { Ok(()) } else { self.last_fault = Some((addr, true)); Err(Fault::Prohibited) }
    }
    #[inline(always)]
    fn fetch(&mut self, pc: u32) -> Result<[u8; 4], Fault> {
        match self.fetch_bytes(pc) {
            Some(r) => Ok(r),
            None => { self.last_fault = Some((pc, false)); Err(Fault::Unmapped) }
        }
    }
    #[inline(always)]
    fn fetch_ahead(&mut self, pc: u32) -> Option<[u8; 4]> { self.fetch_bytes(pc) }
    fn note_code_page(&mut self, _vidx: u32) {} // Every write that can change code moves its version.
    #[inline(always)]
    fn page_versions(&self) -> &[u32] { &self.code_ver }
    /// `CODE_PAGES`; `u32::MAX` (no version) outside SRAM, LP SRAM, the ROM and the flash window.
    #[inline(always)]
    fn code_page(&mut self, pc: u32) -> u32 {
        match pc {
            SRAM_LOW..SRAM_HIGH => (pc - SRAM_LOW) >> VPAGE_SHIFT,
            LP_SRAM_LOW..LP_SRAM_HIGH => SRAM_PAGES as u32 + ((pc - LP_SRAM_LOW) >> VPAGE_SHIFT),
            ROM_LOW..ROM_HIGH => ROM_CODE as u32,
            FLASH_LOW..FLASH_HIGH => FLASH_CODE as u32,
            _ => u32::MAX,
        }
    }
    fn tick(&mut self, cycles: u32) -> u32 {
        self.cycles += cycles as u64;
        if self.uart_busy && self.ena_latency.tick(cycles as u64) { self.irq_dirty = true; }
        self.devices(cycles);
        u32::from(self.irq_dirty)
    }
    #[inline(always)]
    fn note_pc(&mut self, pc: u32) { self.periph.misc.cur_pc = pc; }
    #[inline(always)]
    fn block_break(&self) -> bool { self.irq_dirty }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MMU entry maps a 64 KB flash page into the window; an invalid or PSRAM entry faults.
    #[test]
    fn the_mmu_maps_flash_pages_into_the_window() {
        let mut b = SocBus::new(4 << 20, [0; 6]);
        b.write_flash(0x3_0000, &[0x13, 0, 0, 0]).unwrap();
        assert!(b.read32(FLASH_LOW + 0x1_0000).is_err());
        b.write32(PERIPH_BASE + 0x2000 + SPI_MMU_ITEM_INDEX, 1).unwrap();
        b.write32(PERIPH_BASE + 0x2000 + SPI_MMU_ITEM_CONTENT, MMU_VALID | 3).unwrap();
        assert_eq!(b.read32(FLASH_LOW + 0x1_0000).unwrap(), 0x13);
        b.write32(PERIPH_BASE + 0x2000 + SPI_MMU_ITEM_INDEX, 511).unwrap();
        b.write32(PERIPH_BASE + 0x2000 + SPI_MMU_ITEM_CONTENT, MMU_VALID | MMU_SPIRAM | 3).unwrap();
        assert!(b.read32(FLASH_LOW + 511 * 0x1_0000).is_err());
        assert_eq!(b.read32(PERIPH_BASE + 0x2000 + SPI_MMU_ITEM_CONTENT).unwrap(), MMU_VALID | MMU_SPIRAM | 3);
    }

    /// The ROM ELF's .eh_frame at address 0 is not memory and is skipped; nothing else below the ROM loads.
    #[test]
    fn the_rom_elfs_eh_frame_is_ignored() {
        let mut b = SocBus::new(1 << 20, [0; 6]);
        assert!(b.load_bytes(0, &[1, 2, 3]).is_ok());
        assert!(b.load_bytes(SRAM_HIGH, &[1]).is_err());
    }
}
