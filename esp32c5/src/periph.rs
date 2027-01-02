//! ESP32-C5 peripherals.
//!
//! Addresses are IDF v5.5.4 components/soc/esp32c5/register/soc/reg_base.h. The data-path IP the
//! C6 also has keeps its register offsets (UART, USB-Serial/JTAG, systimer, timer groups, SPI
//! flash controller, SHA, RSA, the LP blocks: their `*_reg.h` match the C6's), so those models
//! are the shared `esp-periph` ones and the C6 crate's LP blocks. Written here: the interrupt
//! matrix (84 sources onto CLIC IDs), the CLIC, the GPIO matrix's new register layout, the L1 cache
//! controller, PCR's clock-tree fields and the efuse controller's moved command register.

use emu_core::{ClockDomain, ClockTree};
use esp_periph::clic::{ClicCore, CLIC_IDS};
use esp_periph::{device_set, mmio, Device, DeviceSet, Dispatch, Efuse, Gpio, Misc, RegRam, Rsa, Sha, SpiMem, Systimer, TimerGroup, Uart, UartLayout, UsbSerialJtag, WriteEffect};
use esp32c6::periph::{AssistDebug, LpSys};

/// The CPU clock IDF v5.5.4 runs the C5 at: CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ 240
/// (esp_system/Kconfig, ESP_DEFAULT_CPU_FREQ_MHZ_240 for esp32c5).
pub const CPU_HZ: u64 = 240_000_000;
pub const PERIPH_BASE: u32 = 0x6000_0000;
pub const PERIPH_END: u32 = 0x6010_0000;
/// The CLIC: configuration at 0x20800000, one control word per ID from 0x20801000
/// (IDF v5.5.4 components/soc/esp32c5/include/soc/clic_reg.h:17-18).
pub const CLIC_BASE: u32 = 0x2080_0000;
pub const CLIC_END: u32 = 0x2080_2000;

/// Interrupt sources: `soc/interrupts.h` (IDF v5.5.4 components/soc/esp32c5/include/soc/interrupts.h),
/// which is also the order of the `INTERRUPT_CORE0_*_MAP_REG` registers: the ones a model raises
/// (FROM_CPU0, GPIO, UART0/1, USB_SERIAL_JTAG, RMT, TG0_T0, TG1_T0, SYSTIMER_T0-2, RSA) and a few named for later.
pub mod src {
    pub const LP_TIMER: usize = 7; pub const PMU: usize = 13; pub const EFUSE: usize = 14;
    pub const LP_RTC_TIMER: usize = 15; pub const LP_WDT: usize = 18;
    /// software interrupts, raised by writing `INTPRI_CPU_INTR_FROM_CPU_n`: the FreeRTOS yield
    pub const FROM_CPU0: usize = 23;
    pub const GPIO: usize = 31; pub const MSPI: usize = 44;
    pub const UART0: usize = 47; pub const UART1: usize = 48;
    pub const USB_SERIAL_JTAG: usize = 54; pub const RMT: usize = 55;
    pub const TG0_T0: usize = 57; pub const TG0_WDT: usize = 58; pub const TG1_T0: usize = 59; pub const TG1_WDT: usize = 60;
    pub const SYSTIMER_T0: usize = 61; pub const SYSTIMER_T1: usize = 62; pub const SYSTIMER_T2: usize = 63;
    pub const AES: usize = 78; pub const SHA: usize = 79; pub const RSA: usize = 80;
    /// ETS_MAX_INTR_SOURCE
    pub const COUNT: usize = 84;
}

/// The interrupt matrix (`INTMTX`, 0x60010000): one map register per source holding the CLIC ID
/// it raises (6 bits; IDF routes line n to ID n + 16, riscv/interrupt_clic.c:17), then the
/// read-only INT_STATUS_0..2 at 0x150-0x158, CLOCK_GATE at 0x170, DATE at 0x7fc.
/// IDF v5.5.4 components/soc/esp32c5/register/soc/interrupt_matrix_reg.h:16-21,1574-1738.
pub struct IntMatrix { pub map: [u32; src::COUNT], pub status: [u32; 4], ram: RegRam }
impl Default for IntMatrix { fn default() -> Self { Self::new() } }
impl IntMatrix {
    pub fn new() -> Self { IntMatrix { map: [0; src::COUNT], status: [0; 4], ram: RegRam::new() } }
}
impl Device for IntMatrix {
    fn read(&mut self, off: u32) -> u32 {
        match off {
            off if off < src::COUNT as u32 * 4 => self.map[(off / 4) as usize],
            0x150..=0x158 => self.status[((off - 0x150) / 4) as usize],
            _ => self.ram.read(off),
        }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        match off {
            off if off < src::COUNT as u32 * 4 => self.map[(off / 4) as usize] = v & 0x3f,
            0x150..=0x158 => {}
            _ => self.ram.write(off, v),
        }
        WriteEffect::NONE
    }
}

/// INTPRI on the C5 keeps only the four software-interrupt latches, CPU_INTR_FROM_CPU_0..3 at
/// 0x90-0x9c, raising sources 23-26 (IDF v5.5.4 register/soc/intpri_reg.h:17-53).
#[derive(Default)]
pub struct IntPri { pub sw_int: u32, ram: RegRam }
impl Device for IntPri {
    fn read(&mut self, off: u32) -> u32 { match off { 0x90..=0x9c => (self.sw_int >> ((off - 0x90) / 4)) & 1, _ => self.ram.read(off) } }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        match off {
            0x90..=0x9c => { let b = (off - 0x90) / 4; if v & 1 != 0 { self.sw_int |= 1 << b } else { self.sw_int &= !(1 << b) } }
            _ => self.ram.write(off, v),
        }
        WriteEffect::NONE
    }
    fn irq_sources(&self) -> u64 { (self.sw_int & 0xf) as u64 }
}

/// The CLIC of the one HP core, on the shared model. CLIC_INT_CONFIG differs from the P4's: the
/// C5 has MNLBITS in bits 3:0 and NMBITS in 5:4, and no NVBITS (IDF v5.5.4 include/soc/clic_reg.h:20-43;
/// the P4's, which the shared model follows, has them in 4:1 and 6:5), so that word is moved here.
/// The control words are the P4's (clic_reg.h CLIC_INT_CTRL_REG, NLBITS 3).
#[derive(Default)]
pub struct Clic { pub core: ClicCore }
impl Clic {
    pub fn read(&self, off: u32) -> u32 {
        match off { 0x0 => (self.core.mnlbits >> 1) & 0xf, _ => self.core.read(off) }
    }
    /// A write of the byte lanes in `lanes` (bit n = byte n).
    pub fn write(&mut self, off: u32, v: u32, lanes: u32) {
        match off { 0x0 => self.core.write(0, (v & 0xf) << 1, lanes & 1), _ => self.core.write(off, v, lanes) }
    }
}

/// The C5's GPIO matrix on the shared model, which has the C6/S3 register map. The C5 moved the
/// registers (IDF v5.5.4 components/soc/esp32c5/register/soc/gpio_reg.h): STRAP 0x0, OUT 0x4-0x18
/// (as before), ENABLE 0x34-0x48, IN 0x64/0x68, STATUS 0x74-0x88, PROCPU_INT 0xa4/0xac, PIN0-28
/// 0xd4-0x144, FUNCn_IN_SEL_CFG from 0x2d4, FUNCn_OUT_SEL_CFG from 0xad4, DATE 0xdfc. An input
/// selector picks a pin with bits 6:0, inverts with bit 7 and goes through the matrix with bit 8
/// (GPIO_SIG0_IN_SEL); the constants are 0x40 (high) and 0x60 (low), and every selector resets to
/// 0x60 (gpio_reg.h:2788-2820, include/soc/gpio_pins.h:13-14). GPIO_EXT at 0x91e00 is register RAM.
pub struct GpioC5 { pub g: Gpio }
impl Default for GpioC5 { fn default() -> Self { Self::new() } }
impl GpioC5 {
    pub fn new() -> Self {
        let mut g = Gpio::with_pins(29);
        g.input_select = 0x100;
        // GPIO_STRAPPING bit 3 GPIO27, bit 4 GPIO28 (gpio_reg.h:18-29): both pulled up, the BOOT
        // button released, is SPI boot (the ROM's `main` takes the flash path when bit 4 is set)
        g.strap = 0x18;
        g.func_in_sel = [0x60; 256];
        g.func_out_sel.fill(0x100);   // SIG_GPIO_OUT_IDX 256 (include/soc/gpio_sig_map.h:248)
        GpioC5 { g }
    }
    /// The shared model's offset for a C5 register, if it has one.
    fn model(off: u32) -> Option<u32> {
        Some(match off {
            0x00 => 0x38,
            0x04..=0x18 => off,
            0x34..=0x48 => off - 0x14,
            0x64 | 0x68 => off - 0x28,
            0x74..=0x88 => off - 0x30,
            0xa4 => 0x5c, 0xac => 0x68,
            0xd4..=0x144 => off - 0x60,
            0x2d4..=0x6d0 => off - 0x180,
            0xad4..=0xb44 => off - 0x580,
            _ => return None,
        })
    }
}
impl Device for GpioC5 {
    fn read(&mut self, off: u32) -> u32 {
        match off {
            0xdfc => 37_815_040,   // GPIO_DATE's default (gpio_reg.h, GPIO_DATE_REG)
            _ => match Self::model(off) { Some(m) => self.g.read(m), None => self.g.read(0x1000 + off) },
        }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        match Self::model(off) { Some(m) => self.g.write(m, v), None => self.g.write(0x1000 + off, v) }
        WriteEffect::NONE
    }
    fn irq_sources(&self) -> u64 { self.g.irq() as u64 }
}

/// The L1 cache controller (0x600C8000). Every operation finishes at once: the self-clearing start
/// bits read 0 and the DONE bits 1; a freeze is done as soon as it is asked for.
/// IDF v5.5.4 components/soc/esp32c5/register/soc/cache_reg.h:145-180 (FREEZE_CTRL 0x28: EN bit 16,
/// DONE 18), 404-421 (LOCK_CTRL 0x84: LOCK/UNLOCK_ENA 1:0 SC, DONE 2), 479-520 (SYNC_CTRL 0x94: the
/// four ENA bits 3:0 SC, DONE 4), 641-650 (PRELOAD_CTRL 0xd4: ENA 0 SC, DONE 1), 579-588 (ICACHE2
/// PRELOAD 0xbc), 703-712 / 817-826 (AUTOLOAD 0x108 / 0x130: DONE 1), 1900 (DATE 0x3fc).
pub struct Cache { ram: RegRam }
impl Default for Cache { fn default() -> Self { Self::new() } }
impl Cache {
    pub fn new() -> Self { Cache { ram: RegRam::new() } }
}
impl Device for Cache {
    fn read(&mut self, off: u32) -> u32 {
        let v = self.ram.read(off);
        match off {
            0x028 => if v & (1 << 16) != 0 { v | (1 << 18) } else { v & !(1 << 18) },
            0x084 => (v & !3) | (1 << 2),
            0x094 => (v & !0xf) | (1 << 4),
            0x0bc | 0x0d4 => (v & !1) | (1 << 1),
            0x108 | 0x130 => v | (1 << 1),
            0x3fc => 36_773_968,
            _ => v,
        }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { self.ram.write(off, v); WriteEffect::NONE }
}

/// PCR: peripheral clock and reset control. Configuration reads back; the hardware-fixed fields
/// read their silicon values, because the clock code derives frequencies from them.
/// IDF v5.5.4 components/soc/esp32c5/register/soc/pcr_reg.h: SYSCLK_CONF 0x110 (LS_DIV_NUM 7:0 and
/// HS_DIV_NUM 15:8 HRO, default 0 and 2; CLK_XTAL_FREQ 30:24 RO), SYSCLK_FREQ_QUERY_0 0x124 (FOSC_FREQ
/// 7:0, PLL_FREQ 17:8, both HRO), BUS_CLK_UPDATE 0x144 (BUS_CLOCK_UPDATE bit 0, WTC: the update is done
/// at once), DATE 0xffc. Each peripheral's READY bits (RO, default 1: the block is out of reset and
/// clocked) read 1, which the ROM polls after a reset pulse (`uart_hal_init_reset`).
pub struct Pcr { ram: RegRam, pub xtal_mhz: u32 }
/// (register offset, READY bits) of every `PCR_*_READY` field in pcr_reg.h.
const PCR_READY: [(u32, u32); 28] = [
    (0x000, 0x4), (0x00c, 0x4), (0x018, 0x8), (0x028, 0x4), (0x030, 0x4), (0x038, 0x4), (0x048, 0x4), (0x054, 0x1c), (0x060, 0x1c),
    (0x06c, 0x4), (0x074, 0xc), (0x094, 0x4), (0x098, 0x4), (0x09c, 0x4), (0x0a0, 0x4), (0x0a4, 0x4), (0x0ac, 0x4), (0x0c4, 0x4),
    (0x0cc, 0x4), (0x0d0, 0x4), (0x0d4, 0x4), (0x0dc, 0x4), (0x0e4, 0x4), (0x0e8, 0x4), (0x0ec, 0x4), (0x164, 0x4), (0x16c, 0x4), (0x170, 0x4),
];
impl Pcr {
    pub fn new(xtal_mhz: u32) -> Self {
        let mut p = Pcr { ram: RegRam::new(), xtal_mhz };
        p.ram.write(0x110, 1 << 31);   // CPU_DBGMD_CLK_EN default 1
        p.ram.write(0x128, 0x1ff);     // PLL_DIV_CLK_EN: every PLL-derived clock on (default)
        p
    }
    pub fn read(&self, off: u32) -> u32 {
        let v = self.ram.read(off);
        match off {
            0x110 => (v & 0x8003_0000) | (self.xtal_mhz & 0x7f) << 24 | 2 << 8,
            // the header's defaults (FOSC 8, PLL 96); IDF does not read them: the SPLL is a fixed 480 MHz
            // (hal/esp32c5/include/hal/clk_tree_ll.h:37,232-235)
            0x124 => 96 << 8 | 8,
            0x144 => v & !1,
            0xffc => 2_363_425,   // PCR_DATE's default
            _ => v | PCR_READY.iter().find(|&&(o, _)| o == off).map_or(0, |&(_, m)| m),
        }
    }
}
impl Device for Pcr {
    fn read(&mut self, off: u32) -> u32 { Pcr::read(self, off) }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { self.ram.write(off, v); WriteEffect::NONE }
}

/// The C5's efuse controller: the shared model with the command register at 0x1d8 instead of
/// 0x1d4 (STATUS moved to 0x1d4; IDF v5.5.4 components/soc/esp32c5/register/soc/efuse_reg.h,
/// EFUSE_STATUS_REG and EFUSE_CMD_REG). A read or program command is done at once, so CMD reads 0
/// and STATUS.STATE (3:0) reads IDLE, 1, which the sleep exit waits for (hal/esp32c5/include/hal/efuse_ll.h:23-24,
/// esp_hw_support/port/esp32c5/pmu_sleep.c:406).
pub struct EfuseC5(pub Efuse);
impl Device for EfuseC5 {
    fn read(&mut self, off: u32) -> u32 { match off { 0x1d4 => 1, 0x1d8 => 0, _ => self.0.read(off) } }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { if off != 0x1d8 && off != 0x1d4 { self.0.write(off, v); } WriteEffect::NONE }
}

/// Seed the efuse block as an ESP32-C5HF4 v1.0 reads back. BLK1 (EFUSE_RD_MAC_SYS0 at 0x44): MAC in
/// words 0-1, MAC_EXT ff:fe in word 1 bits 31:16; word 2 (0x4c) holds WAFER_VERSION_MINOR (bits 3:0),
/// WAFER_VERSION_MAJOR (5:4), BLK_VERSION_MINOR (10:8), BLK_VERSION_MAJOR (12:11), FLASH_CAP (15:13),
/// FLASH_VENDOR (18:16), PSRAM_CAP (21:19), TEMP (25:24), PKG_VERSION (28:26) (IDF v5.5.4
/// components/efuse/esp32c5/esp_efuse_table.csv, BLK1 bits 64-92). esptool 5.x names the chip from
/// TEMP (1 = "H"), FLASH_CAP (1 = "F4", 4 MB) and PSRAM_CAP (0 = none), FLASH_VENDOR 1 = XMC
/// (esptool v5.6.0 esptool/targets/esp32c5.py). BLK0's XTAL_48M_SEL (bits 169-171, an odd count of
/// ones selects 48 MHz; RD_REPEAT_DATA4 at 0x40 bits 11:9) and XTAL_48M_SEL_MODE (bit 172, bit 12
/// there) say 48 MHz when `xtal_mhz` is 48. The board's `espefuse summary` reads BLK_VERSION v0.3,
/// PKG_VERSION 0 and both XTAL fields 1.
pub fn efuse_c5(mac: [u8; 6], rev: (u32, u32), blk: (u32, u32), xtal_mhz: u32) -> Efuse {
    let mut e = Efuse::new(mac);
    e.ram.write(0x48, (mac[0] as u32) << 8 | mac[1] as u32 | 0xfffe << 16);
    e.ram.write(0x4c, (rev.1 & 0xf) | (rev.0 & 3) << 4 | (blk.1 & 7) << 8 | (blk.0 & 3) << 11 | 1 << 13 | 1 << 16 | 1 << 24);
    e.ram.write(0x50, 0);
    e.ram.write(0x6c, 0);
    e.ram.write(0x40, if xtal_mhz == 48 { 1 << 9 | 1 << 12 } else { 0 });
    e
}

pub use esp_periph::Rng;

/// The analog I2C master (regi2c): the C6's layout (i2c_ana_mst_reg.h is the same on both): two
/// hosts, each a CTRL word — [7:0] slave block, [15:8] register, [23:16] data, [24] write, [25]
/// busy — and ANA_CONF0 (0x18) whose BBPLL_CAL_DONE (bit 24) the bootloader waits for. Written values
/// read back per (block, register). Never-written status registers read as silicon reports a
/// finished operation: I2C_ULP (block 0x61) register 3 has O_DONE_FLAG (bit 0) and BG_O_DONE_FLAG
/// (bit 3), which the o-code calibration waits for (IDF v5.5.4 soc/esp32c5/include/soc/regi2c_lp_bias.h:18,37-43;
/// esp_hw_support/port/esp32c5/ocode_init.c:64-75, run when the efuse block version is below v0.2;
/// the board's is v0.3, so `hello_world` takes the o-code from the efuses instead).
pub struct AnaMst { ram: RegRam, pub ana: esp_periph::Regi2c }
impl Default for AnaMst { fn default() -> Self { AnaMst { ram: RegRam::new(), ana: Default::default() } } }
impl Device for AnaMst {
    fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 | 0x04 => { let c = self.ram.read(off); self.ana.read(0, c, |key| match key { 0x0361 => &0x09, _ => &0 }) }
            0x18 => self.ram.read(off) | (1 << 24),
            _ => self.ram.read(off),
        }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        if off == 0x00 || off == 0x04 { self.ana.write(0, v); }
        self.ram.write(off, v);
        WriteEffect::NONE
    }
}

/// The always-on LP blocks: the C6's model (`esp32c6::periph::LpSys`, same register offsets) except
/// LP_TIMER_UPDATE (0xc10 here), whose MAIN_TIMER_UPDATE latch is bit 27 on the C5 and bit 28 on the
/// C6; bit 28 is MAIN_TIMER_REGDMA_WORK here, a plain R/W bit (IDF v5.5.4
/// components/soc/esp32c5/register/soc/lp_timer_reg.h:79-92; esp32c6/register/soc/lp_timer_reg.h).
pub struct LpC5(pub LpSys);
impl LpC5 {
    const TIMER_UPDATE: u32 = LpSys::TIMER + 0x10;
}
impl Device for LpC5 {
    fn read(&mut self, off: u32) -> u32 { if off == Self::TIMER_UPDATE { self.0.ram.read(off) } else { self.0.read(off) } }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        if off == Self::TIMER_UPDATE {
            if v & (1 << 27) != 0 { self.0.time_latch = self.0.slow_ticks; }
            self.0.ram.write(off, v & !(1 << 27));
        } else { self.0.write(off, v); }
        WriteEffect::NONE
    }
    fn clock(&self) -> Option<ClockDomain> { Some(ClockDomain::RtcSlow) }
    fn tick(&mut self, ticks: u64) { Device::tick(&mut self.0, ticks) }
}

/// The C5's SPI flash controller: the shared `SpiMem` (the C6's register offsets: spi_mem_c_reg.h
/// matches the C6's spi_mem_reg.h) with the AXI FIFO status the ROM's `SPI_init` waits on, which
/// moved to SPI_SMEM_AXI_ADDR_CTRL (0x178, bits 31:26 RO, all empty by default; IDF v5.5.4
/// components/soc/esp32c5/register/soc/spi_mem_c_reg.h:2202-2250). The C6 has them at 0x170.
pub struct SpiMemC5(pub SpiMem);
impl Device for SpiMemC5 {
    fn read(&mut self, off: u32) -> u32 {
        match off { 0x178 => Device::read(&mut self.0, off) & 0x03ff_ffff | 0xfc00_0000, _ => Device::read(&mut self.0, off) }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect { Device::write(&mut self.0, off, v) }
    fn debug(&mut self, on: bool) { Device::debug(&mut self.0, on) }
}

pub struct Peripherals {
    pub uart: [Uart; 2],
    pub usb: UsbSerialJtag,
    pub systimer: Systimer,
    pub timg: [TimerGroup; 2],
    pub gpio: GpioC5,
    pub io_mux: RegRam,
    pub efuse: EfuseC5,
    pub spi0: SpiMemC5,
    pub spi1: SpiMemC5,
    pub sha: Sha,
    pub rsa: Rsa,
    /// the RMT: the C6's register map (rmt_reg.h offsets match), the shared transmitter behind it
    pub rmt: esp_periph::rmt_compact::RmtCompact,
    pub intmtx: IntMatrix,
    pub intpri: IntPri,
    pub clic: Clic,
    pub cache: Cache,
    pub lpsys: LpC5,
    pub pcr: Pcr,
    pub ana_mst: AnaMst,
    pub assist_debug: AssistDebug,
    pub rng: Rng,
    /// register RAM behind unmodelled blocks, first-touch logging, pc attribution
    pub misc: Misc,
    pub spi_exec: bool,
    /// what the last `refresh_lines` presented, for change detection
    last_status: [u32; 4],
    clock: ClockTree<4>,
}

// Every peripheral, where it sits (4 KB block number from 0x60000000), and its interrupt sources.
// IDF v5.5.4 components/soc/esp32c5/register/soc/reg_base.h.
device_set! { Peripherals; clock: (clock) CPU_HZ, [(ClockDomain::Systimer, 15), (ClockDomain::Apb, 3), (ClockDomain::RtcSlow, 1600), (ClockDomain::Cpu, 1)];
    0x00 "UART0" (uart[0]) => [src::UART0];
    0x01 "UART1" (uart[1]) => [src::UART1];
    0x02 "SPI0" (spi0) => [];
    0x06 "RMT" (rmt) => [src::RMT];
    0x03 "SPI1" (spi1) => [];
    0x08 "TIMG0" (timg[0]) => [src::TG0_T0];
    0x09 "TIMG1" (timg[1]) => [src::TG1_T0];
    0x0a "SYSTIMER" (systimer) => [src::SYSTIMER_T0, src::SYSTIMER_T1, src::SYSTIMER_T2];
    0x0f "USB_SERIAL_JTAG" (usb) => [src::USB_SERIAL_JTAG];
    0x10 "INTMTX" (intmtx) => [];
    0x89 "SHA" (sha) => [];
    0x8a "RSA" (rsa) => [src::RSA];
    // IO_MUX pad n is at 4n here (io_mux_reg.h:155-279), at 4 + 4n in the shared routing (`esp_soc::pins`)
    0x90 "IO_MUX" (io_mux) delta 4 => [];
    0x91 "GPIO" (gpio) => [src::GPIO];
    0x96 "PCR" (pcr) => [];
    0xaf "I2C_ANA_MST" (ana_mst) delta -0x800 @ 0x800..=0xfff => [];
    // the LP address space: PMU at 0x600B0000 is generic; LP_CLKRST, LP_TIMER, LP_AON and LP_WDT
    // keep the C6's offsets (lp_clkrst_reg.h, lp_timer_reg.h, lp_aon_reg.h, lp_wdt_reg.h) and are its one device
    0xb0 "LP_CLKRST" (lpsys) delta -0x400 @ 0x400..=0x7ff => [];
    0xb0 "LP_TIMER" alias (lpsys) @ 0xc00..=0xfff => [];
    0xb1 "LP_AON" alias (lpsys) delta 0x400 @ 0x000..=0x3ff => [];
    0xb1 "LP_WDT" alias (lpsys) delta -0x400 @ 0xc00..=0xfff => [];
    // LPPERI_RNG_DATA (0x8) and RNG_DATA_SYNC (0x28, WDEV_RND_REG): lpperi_reg.h:180,357, include/soc/wdev_reg.h
    0xb2 "LPPERI_RNG" (rng) @ 0x808..=0x80b => [];
    0xb2 "LPPERI_RNG_SYNC" alias (rng) delta -0x20 @ 0x828..=0x82b => [];
    0xb4 "EFUSE" (efuse) delta -0x800 @ 0x800..=0xbff => [];
    // ASSIST_DEBUG is the bus monitor block (include/soc/assist_debug_reg.h:11; RCD_PDEBUGPC at 0x48)
    0xc2 "ASSIST_DEBUG" (assist_debug) => [];
    0xc5 "INTPRI" (intpri) => [src::FROM_CPU0, src::FROM_CPU0 + 1, src::FROM_CPU0 + 2, src::FROM_CPU0 + 3];
    0xc8 "CACHE" (cache) => [];
}

impl DeviceSet for Peripherals {
    const BASE: u32 = PERIPH_BASE;
    fn block_name(block: u32) -> &'static str { Peripherals::block_name(block) }
    fn misc(&self) -> &Misc { &self.misc }
    fn misc_mut(&mut self) -> &mut Misc { &mut self.misc }
    fn pre_access(&mut self, block: u32, _off: u32, _write: bool) {
        if block == 0xb2 { self.rng.now = self.clock.cycles() as u32; }
    }
}

impl Peripherals {
    pub fn new(mac: [u8; 6]) -> Self {
        let xtal = 48;
        Peripherals {
            uart: [Uart::new(UartLayout::C5), Uart::new(UartLayout::C5)], usb: UsbSerialJtag::new(CPU_HZ), systimer: Systimer::new(),
            timg: [(); 2].map(|_| { let mut t = TimerGroup::new(); t.xtal_hz = xtal as u64 * 1_000_000; t }), gpio: GpioC5::new(), io_mux: RegRam::new(),
            efuse: EfuseC5(efuse_c5(mac, (1, 0), (0, 3), xtal)),
            spi0: SpiMemC5({ let mut s = SpiMem::new(false); s.has_psram = false; s }),
            spi1: SpiMemC5({ let mut s = SpiMem::new(true); s.has_psram = false; s }),
            sha: Sha::new(), rsa: Rsa::new(), rmt: esp_periph::rmt_compact::RmtCompact::new(CPU_HZ),
            intmtx: IntMatrix::new(), intpri: IntPri::default(), clic: Clic::default(), cache: Cache::new(), lpsys: LpC5(LpSys::new()), pcr: Pcr::new(xtal),
            ana_mst: AnaMst::default(), assist_debug: AssistDebug::new(), rng: Rng::new(),
            misc: Misc::new(), spi_exec: false, last_status: [0; 4], clock: Self::new_clock(),
        }
    }

    pub fn block_name(block: u32) -> &'static str {
        match block {
            0x00 => "UART0", 0x01 => "UART1", 0x02 => "SPI0", 0x03 => "SPI1", 0x04 => "I2C0", 0x05 => "UHCI0",
            0x06 => "RMT", 0x07 => "LEDC", 0x08 => "TIMG0", 0x09 => "TIMG1", 0x0a => "SYSTIMER", 0x0b => "TWAI0",
            0x0c => "I2S", 0x0d => "TWAI1", 0x0e => "APB_SARADC", 0x0f => "USB_SERIAL_JTAG", 0x10 => "INTMTX",
            0x12 => "PCNT", 0x13 => "SOC_ETM", 0x14 => "MCPWM", 0x15 => "PARL_IO", 0x16 => "HINF",
            0x17 => "SLC", 0x18 => "SLCHOST", 0x19 => "PVT_MONITOR", 0x1a => "PSRAM_MEM_MONITOR", 0x80 => "AHB_DMA", 0x81 => "SPI2",
            0x82 => "BITSCRAMBLER", 0x87 => "KEYMNG", 0x88 => "AES", 0x89 => "SHA", 0x8a => "RSA", 0x8b => "ECC_MULT", 0x8c => "DS",
            0x8d => "HMAC", 0x8e => "ECDSA", 0x90 => "IO_MUX", 0x91 => "GPIO", 0x92 => "MEM_MONITOR", 0x93 => "PAU", 0x95 => "HP_SYSTEM",
            0x96 => "PCR", 0x98 => "TEE", 0x99 => "HP_APM/LP_APM0", 0x9a => "CPU_APM", 0x9f => "MISC", 0xa0 => "MODEM0",
            0xa3 => "IEEE802154", 0xac => "MODEM1", 0xad => "MODEM_PWR0", 0xaf => "MODEM_PWR1/I2C_ANA_MST",
            0xb0 => "PMU/LP_CLKRST/LP_TIMER", 0xb1 => "LP_AON/LP_UART/LP_I2C/LP_WDT", 0xb2 => "LP_I2C_ANA_MST/LPPERI/LP_ANA",
            0xb3 => "HUK/LP_TEE/LP_APM", 0xb4 => "LP_IO_MUX/LP_GPIO/EFUSE/OTP_DEBUG", 0xc0 => "TRACE", 0xc2 => "BUS_MONITOR",
            0xc5 => "INTPRI", 0xc8 => "CACHE",
            _ => "?",
        }
    }

    pub fn uart_route(&self, port: usize) -> esp_soc::uart::UartRoute {
        // PCR_UARTn_SCLK_CONF at 0x4 + 0xc n; SCLK_SEL (21:20) is 0 XTAL, 1 RC_FAST, 2 PLL_F80M, not the C6's
        // numbering (IDF v5.5.4 register/soc/pcr_reg.h:65-70, hal/esp32c5/include/hal/uart_ll.h:372-381);
        // RC_FAST is 17.5 MHz (include/soc/clk_tree_defs.h:45)
        let clock = self.pcr.read(4 + port as u32 * 12);
        let source = match clock >> 20 & 3 { 0 => Some(self.pcr.xtal_mhz as u64 * 1_000_000), 1 => Some(17_500_000), 2 => Some(80_000_000), _ => None };
        esp_soc::uart::UartPins::C5.route(port, &self.gpio.g, &self.io_mux, source.and_then(|s| self.uart[port].baud_from(clock, s)))
    }

    pub fn read32(&mut self, addr: u32) -> u32 { mmio::read32(self, addr) }

    pub fn write32(&mut self, addr: u32, v: u32) {
        // IO_MUX pad n's pulls: FUN_PD bit 7, FUN_PU bit 8 (io_mux_reg.h:49-54), pads 0-28 at 0x60090000 + 4n
        if (0x6009_0000..=0x6009_0070).contains(&addr) { self.gpio.g.set_pad(((addr - 0x6009_0000) / 4) as u8, v); }
        let fx = mmio::write32(self, addr, v);
        if fx.contains(WriteEffect::SPI_EXEC) { self.spi_exec = true; }
    }

    /// The CLIC window (0x20800000): the configuration words and the control words.
    pub fn clic_read(&self, off: u32) -> u32 { self.clic.read(off) }

    pub fn tick(&mut self, cycles: u64) { Dispatch::tick(self, cycles); }
    /// CPU cycles until the earliest device deadline, `u32::MAX` when nothing is armed.
    pub fn cycles_until_timer(&self) -> u32 { Dispatch::cycles_until_deadline(self) }
    pub fn source_status(&self) -> [u32; 4] { Dispatch::source_status(self) }

    /// Present the asserted sources to the CLIC through the matrix and publish them in
    /// INT_STATUS. Returns true if any source changed.
    pub fn refresh_lines(&mut self) -> bool {
        let st = self.source_status();
        let changed = st != self.last_status;
        self.last_status = st;
        self.intmtx.status = st;
        let mut input = 0u64;
        for (w, &word) in st.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let s = w * 32 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if let Some(&id) = self.intmtx.map.get(s) { if (id as usize) < CLIC_IDS { input |= 1 << id; } }
            }
        }
        self.clic.core.set_input(input);
        changed
    }

    /// The sources routed to CLIC ID `id`.
    pub fn sources_of(&self, id: u32) -> Vec<usize> { (0..src::COUNT).filter(|&s| self.intmtx.map[s] == id).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CONF0 resets to 8 data bits and 1 stop bit (ESP-IDF v5.5.5 esp32c5/register/soc/uart_reg.h:713-749). `uart_hal_get_symb_len`
    /// reads them back, so a driver installed before `uart_param_config` counts 10 bits per symbol.
    #[test]
    fn uart_conf0_resets_to_8n1() {
        let mut p = Peripherals::new([0; 6]);
        for base in [0x6000_0000, 0x6000_1000] { assert_eq!(p.read32(base + 0x20), 0x1c, "{base:#x}"); }
    }

    /// INT_STATUS_0 sits right above the 84 map registers (KM_INTR_MAP at 0x14c).
    #[test]
    fn the_matrix_routes_a_source_to_its_clic_id_and_reports_it() {
        let mut p = Peripherals::new([0; 6]);
        p.write32(0x6001_0000 + src::FROM_CPU0 as u32 * 4, 17);
        p.write32(0x600c_5090, 1);
        assert!(p.refresh_lines());
        assert_eq!(p.read32(0x6001_0150), 1 << src::FROM_CPU0);
        assert!(p.clic.core.input & (1 << 17) != 0);
        p.write32(0x600c_5090, 0);
        assert!(p.refresh_lines());
        assert_eq!(p.clic.core.input, 0);
        assert_eq!(src::COUNT as u32 * 4, 0x150);
    }

    /// PCR_UARTn_SCLK_SEL numbers the sources 0 XTAL (48 MHz here), 1 RC_FAST, 2 PLL_F80M on the C5
    /// (pcr_reg.h:65-70); UART_CLKDIV (0x14: integer 11:0, fraction 23:20) set for 115200 Bd from each.
    #[test]
    fn the_uart_baud_follows_the_c5_clock_source_numbering() {
        let mut p = Peripherals::new([0; 6]);
        for (sel, hz) in [(0u32, 48_000_000u32), (1, 17_500_000), (2, 80_000_000)] {
            let div = (hz as u64 * 16 / 115_200) as u32;
            p.write32(0x6000_0014, (div / 16) | ((div % 16) << 20));          // UART0 CLKDIV: integer, fraction
            p.pcr.write(4, sel << 20 | 1 << 22);                            // PCR_UART0_SCLK_CONF: SEL, EN, divider 1
            let baud = p.uart_route(0).baud.unwrap();
            assert!(baud.abs_diff(115_200) < 200, "source {sel}: {baud} Bd");
        }
    }

    /// RTCCALICFG1 counts crystal cycles: 48 MHz on this board, which is what IDF divides by.
    #[test]
    fn the_rtc_calibration_counts_a_48_mhz_crystal() {
        let mut p = Peripherals::new([0; 6]);
        p.timg[0].write(0x68, 1024 << 16);
        assert_eq!(p.timg[0].read(0x6c) >> 7, (1024 * 48_000_000u64 / 150_000) as u32);
    }

    /// CLIC_INT_CONFIG.MNLBITS is bits 3:0 on the C5.
    #[test]
    fn the_clic_config_word_has_the_c5_layout() {
        let mut c = Clic::default();
        c.write(0, 3, 0xf);
        assert_eq!(c.read(0), 3);
        assert_eq!(c.read(4) & 0x1fff, 48);
    }

    /// The moved GPIO registers reach the shared model: ENABLE at 0x34, IN at 0x64, PIN0 at 0xd4,
    /// FUNC0_IN_SEL at 0x2d4 and FUNC0_OUT_SEL at 0xad4.
    #[test]
    fn gpio_registers_map_onto_the_shared_model() {
        let mut g = GpioC5::new();
        g.write(0x38, 1 << 27);
        g.write(0x08, 1 << 27);
        assert_eq!(g.g.enable, 1 << 27);
        assert_eq!(g.read(0x64) & (1 << 27), 1 << 27);
        g.write(0xd4 + 27 * 4, 2 << 7);
        assert_eq!(g.g.pin[27], 2 << 7);
        assert_eq!(g.read(0x2d4), 0x60);
        g.write(0xad4 + 27 * 4, 0x100);
        assert_eq!(g.g.func_out_sel[27], 0x100);
        assert_eq!(g.read(0xdfc), 37_815_040);
    }

    /// esptool's chip description bits: ESP32-C5HF4 v1.0, XMC flash, 48 MHz crystal.
    #[test]
    fn the_efuses_describe_a_c5hf4_v1_0() {
        let e = efuse_c5([0x10, 0x20, 0x30, 0x40, 0x50, 0x60], (1, 0), (0, 3), 48);
        let w = e.read(0x4c);
        assert_eq!((w >> 4 & 3, w & 0xf), (1, 0));
        assert_eq!((w >> 11 & 3, w >> 8 & 7, w >> 26 & 7), (0, 3, 0));
        assert_eq!((w >> 24 & 3, w >> 13 & 7, w >> 19 & 7, w >> 16 & 7), (1, 1, 0, 1));
        assert_eq!((e.read(0x40) >> 9 & 7, e.read(0x40) >> 12 & 1), (1, 1));
    }
}
