//! The ESP32-C5 as a `Soc`: one RV32IMAC core with the standard CLIC on `bus::SocBus`.
use crate::bus::{SocBus, FLASH_HIGH, FLASH_LOW, MMU_ENTRIES, MMU_VALID};
use crate::periph;
use esp_periph::clic::CLIC_EXT_OFFSET;
use esp_periph::Misc;
use esp_soc::{BoardModel, Soc};
use riscv_rv32::exec::{CLIC_IRQ_LEVEL_SHIFT, CLIC_IRQ_SHV};
use riscv_rv32::Cpu;

pub struct C5;
pub type Machine = esp_soc::Machine<C5>;

pub fn machine(mac: [u8; 6], flash_size: usize) -> Machine { let mut m = Machine::new(mac, SocBus::new(flash_size, mac)); m.set_debug(&esp_soc::DebugFlags::from_env()); m }

/// The stack the ROM leaves the bootloader (IDF v5.5.4 components/soc/esp32c5/include/soc/soc.h:204).
pub const ROM_STACK: u32 = 0x4085_E5A0;

impl Soc for C5 {
    type Core = Cpu;
    type Bus = SocBus;
    const NAME: &'static str = "esp32c5";
    /// IDF v5.5.4 components/bootloader/Kconfig.projbuild: BOOTLOADER_OFFSET_IN_FLASH 0x2000 for esp32c5.
    const BOOTLOADER_OFFSET: usize = 0x2000;
    /// v1.0 silicon is ECO2 (IDF v5.5.4 esp_hw_support/port/esp32c5/Kconfig.hw_support:12-13), whose
    /// ROM is `esp32c5_rev100_rom.elf` in esp-rom-elfs 20260528 ("esp32c5-eco2-20250121").
    const ROM_ELF: &'static str = "esp32c5_rev100_rom.elf";
    const CPU_HZ: u64 = periph::CPU_HZ;
    const CORES: usize = 1;
    const IDLE_CHUNK: u64 = 64;
    /// 12-byte (dst_start, dst_end, rom_src) entries, as on the C6: 41 of them between the two symbols.
    const ROM_DATA_TABLE: &'static [&'static str] = &["_data_table_start"];
    const ROM_DATA_TABLE_END: &'static [&'static str] = &["_data_table_end"];
    const ROM_DATA_TABLE_STRIDE: u32 = 12;
    /// RV32IMAC (IDF v5.5.4 components/soc/project_include.cmake: `rv32imac_zicsr_zifencei` for
    /// esp32c5) with the specification's CLIC: the threshold is `mintthresh`, `mintstatus` at 0xFB1
    /// (riscv/include/esp_private/interrupt_clic.h:59-68, "The ESP32-C5 (MP) ... use the standard
    /// CLIC specification"). No SOC_CPU_HAS_CSR_PC in soc_caps.h, so IDF reads the cycle count with
    /// `rdcycle` and sets it through `mcycle` (riscv/include/riscv/rv_utils.h:104-131): the Zicntr counters.
    fn new_core(_i: usize) -> Cpu { let mut c = Cpu::new_rv32imac(); c.clic = true; c.clic_std = true; c.user_counters = true; c }
    fn reset_core(c: &mut Cpu, _i: usize) { Cpu::reset(c); }
    /// A reset core has no interrupt input until the lines are presented again.
    fn reset_core_with_bus(c: &mut Cpu, bus: &mut SocBus, i: usize) { Self::reset_core(c, i); bus.irq_dirty = true; }
    fn boot_core(c: &mut Cpu, entry: u32) {
        Cpu::reset(c);
        c.pc = entry;
        c.x[2] = ROM_STACK;
    }
    /// The CLIC candidate, as the core's CLIC mode takes it (`riscv_rv32::exec::CLIC_IRQ_*`).
    /// IDs 0-15 are the core's own and IDF routes nothing to them.
    fn irqs(bus: &SocBus, out: &mut [Option<u32>]) {
        let c = &bus.periph.clic.core;
        out[0] = c.candidate().filter(|&(id, _)| id >= CLIC_EXT_OFFSET as usize).map(|(id, level)| {
            (id as u32 - CLIC_EXT_OFFSET) | level << CLIC_IRQ_LEVEL_SHIFT | if c.vectored(id) { CLIC_IRQ_SHV } else { 0 }
        });
    }
    /// A hardware-vectored edge interrupt is no longer pending once taken.
    fn interrupt_taken(bus: &mut SocBus, _core: usize, line: u32) {
        bus.periph.clic.core.taken((line + CLIC_EXT_OFFSET) as usize);
        bus.irq_dirty = true;
    }
}

impl esp_soc::SocBus for SocBus {
    fn cycles(&self) -> u64 { self.cycles }
    fn next_deadline(&self) -> Option<u64> {
        let timer = match self.periph.cycles_until_timer() { u32::MAX => None, cycles => Some(cycles.max(1) as u64) };
        let board = self.board.next_deadline().map(|at| at.saturating_sub(self.cycles).max(1));
        let deadline = timer.into_iter().chain(board).min();
        if self.uart_busy { deadline.into_iter().chain(self.uart_deadline()).min() } else { deadline }
    }
    fn irq_dirty(&mut self) -> &mut bool { &mut self.irq_dirty }
    fn refresh_irq(&mut self) -> bool { self.periph.refresh_lines(); true }
    fn misc(&mut self) -> &mut Misc { &mut self.periph.misc }
    fn load_bytes(&mut self, addr: u32, data: &[u8]) -> Result<(), String> { SocBus::load_bytes(self, addr, data) }
    fn write_flash(&mut self, offset: usize, data: &[u8]) -> Result<(), String> { SocBus::write_flash(self, offset, data) }
    fn read_flash(&self, offset: usize, len: usize) -> Option<&[u8]> { self.flash.get(offset..).and_then(|tail| tail.get(..len)) }
    fn flash_len(&self) -> usize { self.flash.len() }
    /// Copy the RAM segments and map the flash-resident ones through the MMU, as the 2nd-stage
    /// bootloader would. The system registers the bootloader would have set up are not preset.
    fn boot_app(&mut self, app_off: usize) -> Result<u32, String> {
        let image = self.flash.get(app_off..).ok_or("app offset beyond flash")?;
        let img = esp_soc::image::parse(image)?;
        let shift = self.page_shift();
        for s in &img.segments {
            let start = app_off + s.file_off as usize;
            let end = start + s.len as usize;
            if end > self.flash.len() { return Err("segment beyond flash".into()); }
            if (FLASH_LOW..FLASH_HIGH).contains(&s.load_addr) {
                let mask = (1u32 << shift) - 1;
                if (s.load_addr & mask) != (start as u32 & mask) {
                    return Err(format!("segment {:#x} not page-aligned with flash offset {:#x}", s.load_addr, start));
                }
                if !s.load_addr.checked_add(s.len).is_some_and(|end| end <= FLASH_HIGH) { return Err("segment beyond the flash window".into()); }
                let first_page = (start as u32) >> shift;
                let npages = ((s.load_addr & mask) + s.len + mask) >> shift;
                for i in 0..npages {
                    let idx = (((s.load_addr - FLASH_LOW) >> shift) + i) as usize;
                    if idx < MMU_ENTRIES { self.mmu[idx] = MMU_VALID | ((first_page + i) & 0x1ff); }
                }
                self.invalidate_flash_code();
            } else {
                let data = self.flash[start..end].to_vec();
                SocBus::load_bytes(self, s.load_addr, &data)?;
            }
        }
        Ok(img.entry)
    }
    /// Digital peripherals re-created; SRAM, the LP domain and the efuses kept.
    fn reboot(&mut self, mac: [u8; 6]) -> u32 {
        let cause = self.periph.lpsys.0.reset_cause;
        let old = std::mem::replace(&mut self.periph, periph::Peripherals::new(mac));
        let p = &mut self.periph;
        p.efuse = old.efuse;
        p.misc.log_unknown = old.misc.log_unknown;
        p.usb.connected = old.usb.connected;
        p.usb.rx_dropped = old.usb.rx_dropped;
        // The LP domain is not reset by a CPU or system reset: the STORE registers, the RTC timer
        // and the watchdog keep running, and the ROM reads the cause from LP_CLKRST.
        p.lpsys = old.lpsys;
        p.lpsys.0.sw_reset = false;
        p.lpsys.0.reset_cause = cause;
        p.lpsys.0.deep_sleep = false;
        p.assist_debug.saved_pc = old.misc.cur_pc;   // where the core was when the reset took effect
        // The flash chip is in the package, not in the digital domain: its JEDEC id survives a reset.
        p.spi0.0.jedec = old.spi0.0.jedec;
        p.spi1.0.jedec = old.spi1.0.jedec;
        p.gpio.g.restore_external(&old.gpio.g);
        p.gpio.g.strap = old.gpio.g.strap;      // strapping pins are board wiring, not chip state
        self.mmu.fill(0);
        self.mmu_index = 0;
        self.mmu_power_ctrl = 0;
        self.invalidate_flash_code();
        self.board.guest_reset(self.cycles, cause);
        self.attach_board_devices();
        for area in self.debug.iter() { esp_periph::Dispatch::debug(&mut self.periph, area, true); }
        self.periph.misc.log_all = self.debug.has("mmio");
        cause
    }
    fn sw_reset(&self) -> bool { self.periph.lpsys.0.sw_reset }
    fn request_reset(&mut self, cause: u32) { self.periph.lpsys.0.sw_reset = true; self.periph.lpsys.0.reset_cause = cause; }
    fn reset_cause(&self) -> u32 { self.periph.lpsys.0.reset_cause }
    fn last_fault(&self) -> Option<(u32, bool)> { self.last_fault }
    fn console_take(&mut self) -> [Vec<u8>; 4] { [std::mem::take(&mut self.periph.usb.tx_out), std::mem::take(&mut self.periph.uart[0].tx_out), std::mem::take(&mut self.periph.uart[1].tx_out), Vec::new()] }
    fn serial_input(&mut self, data: &[u8]) {
        let before = self.periph.usb.irq();
        self.periph.usb.host_input(data);
        self.irq_dirty |= before != self.periph.usb.irq();
    }
    fn uart_input(&mut self, n: usize, data: &[u8]) {
        let Some(u) = self.periph.uart.get_mut(n) else { return };
        let before = u.irq();
        self.uart_busy = true;
        u.host_input_queued(data);   // paced by the bus tick (`pace_uart_input`)
        self.irq_dirty |= before != u.irq();
    }
    fn uart_input_room(&self, n: usize) -> usize { self.periph.uart.get(n).map_or(0, |u| u.input_room()) }
    fn uart_link_input(&mut self, n: usize, data: &[u8]) -> Option<usize> {
        let taken = self.periph.uart.get_mut(n)?.link_input(data);
        self.uart_busy = true;
        Some(taken)
    }
    fn gpio_release_input(&mut self, pin: u8) {
        self.irq_dirty |= esp_soc::gpio::release_and_report(&mut self.periph.gpio.g, &mut self.gpio_events, self.cycles, pin);
    }
    fn gpio_set_input(&mut self, pin: u8, level: bool) {
        self.irq_dirty |= self.periph.gpio.g.set_input(pin, level);
        if let Some(ev) = &mut self.gpio_events { ev.push((self.cycles, pin, level)); }
    }
    /// The C5HF4's in-package flash is an XMC part (esptool v5.6.0 targets/esp32c5.py FLASH_VENDOR 1),
    /// JEDEC manufacturer 0x46 (IDF v5.5.4 spi_flash/include/spi_flash/spi_flash_defs.h:84
    /// SPI_FLASH_XMC_2), device 0x40 and the capacity byte (0x16 for 4 MB): the board's `esptool
    /// flash_id` reads manufacturer 46, device 4016.
    fn set_flash_size(&mut self, bytes: usize) {
        self.flash = vec![0xff; bytes];
        self.invalidate_flash_code();
        let jedec = [0x46, 0x40, bytes.trailing_zeros() as u8];
        self.periph.spi1.0.jedec = jedec; self.periph.spi0.0.jedec = jedec;
    }
    fn set_strap(&mut self, v: u32) { self.periph.gpio.g.strap = v; }
    fn set_reset_cause(&mut self, c: u32) { self.periph.lpsys.0.reset_cause = c; }
    fn set_debug(&mut self, f: &esp_soc::DebugFlags) {
        self.debug = f.clone();
        for area in f.iter() { esp_periph::Dispatch::debug(&mut self.periph, area, true); }
        self.periph.misc.log_all = f.has("mmio");
    }
    fn observe_gpio(&mut self, on: bool) { self.gpio_events = if on { Some(Vec::new()) } else { None }; }
    fn take_gpio_events(&mut self) -> Vec<(u64, u8, bool)> { self.gpio_events.as_mut().map(std::mem::take).unwrap_or_default() }
    fn gpio_input(&self) -> u64 { self.periph.gpio.g.input }
    fn board(&mut self) -> &mut dyn BoardModel { &mut *self.board }
    fn board_ref(&self) -> &dyn BoardModel { &*self.board }
    fn audio(&self) -> (&[i16], u32) { (&[], 44100) }
    /// `line` is the CPU interrupt line, CLIC ID - 16.
    fn irq_sources_of(&self, _core: usize, line: u32) -> Vec<usize> { self.periph.sources_of(line + CLIC_EXT_OFFSET) }
    fn report(&self) -> String {
        let mut r: Vec<String> = Vec::new();
        if self.periph.rmt.rmt.tx_count > 0 { r.push(format!("[emu] rmt: {} transmissions", self.periph.rmt.rmt.tx_count)); }
        let b = self.board.report(); if !b.is_empty() { r.push(b); }
        r.extend(self.periph.usb.report());
        r.join("\n")
    }
}
