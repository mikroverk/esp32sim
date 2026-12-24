# ESP32-C5 (RISC-V) — early

The seventh chip in the workspace: a single RV32IMAC core at 240 MHz with the RISC-V CLIC, 384 KB of
unified HP SRAM and 16 KB of LP SRAM, modelled on the chip of the Waveshare ESP32-C5-MINI-KIT
(ESP32-C5-MINI-1 module: an ESP32-C5HF4 v1.0 with 4 MB of XMC flash in the package, no PSRAM, a 48 MHz
crystal, the console on USB-Serial/JTAG). An unmodified ESP-IDF v5.5.4 `hello_world` boots from the
real ECO2 mask ROM, through the real 2nd-stage bootloader, into FreeRTOS, and reboots through the ROM
on `esp_restart()`:

```sh
cargo build --release
tools/fetch-rom-elfs.sh ~/esp32sim-roms          # esp32c5_rev100_rom.elf is not in ESP-IDF's copy
P=web/wasm/fw/public
ESP32SIM_ROM_DIR=~/esp32sim-roms ./target/release/esp32sim-c5 --boot rom --flash-mb 4 \
    --bootloader $P/c5-hello-bootloader.bin --ptable $P/c5-hello-ptable.bin --app $P/c5-hello_world.bin --max-seconds 27
```

```
ESP-ROM:esp32c5-eco2-20250121
Build:Jan 21 2025
rst:0x1 (POWERON),boot:0x18 (SPI_FAST_FLASH_BOOT)
SPI mode:DIO, clock div:1
...
I (4) boot: ESP-IDF v5.5.4 2nd stage bootloader
I (4) boot: chip revision: v1.0
...
I (23) MSPI Timing: Enter flash timing tuning
I (24) cpu_start: Unicore app
I (32) cpu_start: cpu freq: 240000000 Hz
...
I (34) main_task: Calling app_main()
Hello world!
This is esp32c5 chip with 1 CPU core(s), WiFi/BLE, 802.15.4 (Zigbee/Thread), silicon revision v1.0, 2MB external flash
Minimum free heap size: 340228 bytes
Restarting in 10 seconds...
```

and after the countdown `rst:0xc (SW_CPU)` with `Core0 Saved PC:0x4001df20`, the `ret` after the
ROM's `software_reset_cpu` store. Three complete boots in 27 emulated seconds; the same text on UART0
and on USB-Serial/JTAG (the app's secondary console). `esp32sim --chip c5` is the same thing. The
images are `examples/hello_world-c5` built with the defaults; `hello_world_c5` and
`hello_world_c5_reboot` in `cli/tests/goldens.rs` pin the console and the instruction count (the JIT
and `--no-jit` agree), `esp32c5/tests/boot.rs` the machine-level facts behind them.

### Compared with the board

The same images on the MINI-KIT (ESP32-C5HF4 v1.0), 27 s of its USB-Serial/JTAG console from a reset
(the recipe is at the end of this page): with the log timestamps set aside, every line of both boots
and the countdown is the emulator's, except:

- **`rst:0x15 (USB_UART_HPSYS)`** on the first boot: the capture resets the chip over USB; the
  emulator starts at power-on (`rst:0x1`).
- **`Core0 Saved PC:0x40804c08`** after `esp_restart()`: the board stops in `esp_restart_noos`'s
  `ESP_INFINITE_LOOP()` (IDF v5.5.4 `esp_system/port/soc/esp32c5/system_internal.c:156`), a few
  instructions after the reset request; the emulator resets on the store itself and saves the ROM's
  `ret` (0x4001df20). The C6 and P4 models do the same.
- **The timestamps**: the board reaches `app_main` at 245 ms, the emulator at 34 ms. The ROM and the
  bootloader run on the crystal on silicon (`I (21) boot:` against `I (4)`), and the board's app spends
  about 110 ms printing 25 log lines, 1.4 KB at 115200 baud, which the emulator's UART sends at once (as
  on every chip in the workspace).

`espefuse summary` gave the three values that were guesses before the comparison: BLK_VERSION v0.3
(the model said v0.0; now v0.3, so IDF takes the o-code from the efuses instead of calibrating it, as
on the board: `esp_hw_support/port/esp32c5/ocode_init.c:82-93`), PKG_VERSION 0
and XTAL_48M_SEL 1 with XTAL_48M_SEL_MODE 1 (now set too). TEMP, FLASH_CAP, FLASH_VENDOR, PSRAM_CAP and
the wafer version agree. The per-chip calibration values (ACTIVE_HP/LP_DBIAS, the BLK2 trims) read 0
in the model.

## The chip, from the headers

All IDF v5.5.4 unless noted (`components/soc/esp32c5/...`); IDF v6.1 agrees where it is not mentioned.

| | |
| --- | --- |
| CPU | RV32IMAC: `-march=rv32imac_zicsr_zifencei` for esp32c5 (`components/soc/project_include.cmake`); v6.1 spells the A extension `zaamo_zalrsc`. The ROM ELF says `rv32i2p0_m2p0_a2p0_c2p0`. No Zc*: v6.1's soc_caps.h has `SOC_CPU_ZCMP_WORKAROUND` and adds Zcb/Zcmp only on request. `rdcycle`/`mcycle` for the cycle count (no `SOC_CPU_HAS_CSR_PC`, `riscv/include/riscv/rv_utils.h:104-131`) |
| Interrupts | the CLIC (`SOC_INT_CLIC_SUPPORTED`), the specification's: `mintthresh` 0x347, `mintstatus` at 0xFB1 (`riscv/include/esp_private/interrupt_clic.h:59-68`, "The ESP32-C5 (MP) ... use the standard CLIC"). Registers at 0x20800000 / 0x20801000 (`include/soc/clic_reg.h`), 48 IDs, NLBITS 3. CLIC_INT_CONFIG differs from the P4's: MNLBITS in bits 3:0, NMBITS 5:4, no NVBITS. The interrupt matrix at 0x60010000 has 84 sources (`include/soc/interrupts.h`); a map register holds the CLIC ID (line + 16, `riscv/interrupt_clic.c:17`), INT_STATUS_0..2 at 0x150. FROM_CPU 0-3 are sources 23-26, raised through INTPRI 0x600C5090-9C, which keeps nothing else |
| ROM | v1.0 is ECO2 (`esp_hw_support/port/esp32c5/Kconfig.hw_support`); its ROM is `esp32c5_rev100_rom.elf` ("esp32c5-eco2-20250121") in esp-rom-elfs 20260528, SHA-256 `49693d74…c4e27a`; 20241011's `esp32c5_rev0_rom.elf` ("esp32c5-20240329") is the beta chip's. v1.2 builds link `esp32c5.rom.eco3.ld` (ECO3), whose ROM is not published. RAM initialisers: `_data_table_start`..`_data_table_end`, 41 entries of 12 bytes. `.eh_frame` is linked at address 0 |
| Memory | mask ROM 0x40000000-0x40050000, HP SRAM 0x40800000-0x40860000, LP SRAM 0x50000000-0x50004000, ROM stack 0x4085E5A0 (`include/soc/soc.h:148-205`); a 32 MB window 0x42000000-0x44000000 shared by flash and PSRAM behind 512 MMU entries of 64 KB, entry = page 8:0, PSRAM bit 9, VALID bit 10 (`include/soc/ext_mem_defs.h`), programmed through SPI_MEM_MMU_ITEM_INDEX/CONTENT (0x60002380/37C, `register/soc/spi_mem_c_reg.h:3750-3774`). The bootloader sits at flash 0x2000 |
| Straps | GPIO_STRAPPING (0x60091000): bit 1 MTMS, 2 MTDI, 3 GPIO27, 4 GPIO28, 5 GPIO7 (`register/soc/gpio_reg.h:18-29`); the ROM boots from flash with bit 4 set. The model's default is 0x18 (GPIO27 and GPIO28 high) |
| Clocks | XTAL 40 or 48 MHz, read from PCR_SYSCLK_CONF.CLK_XTAL_FREQ (`Kconfig.xtal` has only XTAL_FREQ_AUTO); the SPLL is a fixed 480 MHz (`hal/esp32c5/include/hal/clk_tree_ll.h:37,232-235`); RC_FAST 17.5 MHz, RC_SLOW 136 kHz (`include/soc/clk_tree_defs.h:45-46`); IDF's default CPU clock 240 MHz |

## What is modelled

`esp32c5/` is a slim relative of the C6 crate. What the C6 already had with the same register
offsets (the `*_reg.h` files compared offset by offset) is reused: UART0/1, USB-Serial/JTAG, systimer,
TIMG0/1, SHA, RSA, the SPI flash controller and the efuse block from `esp-periph`; LP_CLKRST, LP_AON,
LP_TIMER and LP_WDT (reset cause, software reset, the RTC counter, store registers) and ASSIST_DEBUG's
saved PC from `esp32c6::periph`; the CLIC arbitration from `esp_periph::clic` (the P4's and S31's).
Written for the C5:

- **interrupt path**: the 84-source matrix onto CLIC IDs, the CLIC window with its own config word,
  INTPRI's four latches; the core is `Cpu::new_rv32imac` with the specification's CLIC and the
  Zicntr counters.
- **memory map and MMU**: 512 entries, a PSRAM entry has nothing behind it (no PSRAM on the C5HF4).
- **GPIO**: the registers moved (OUT 0x4, ENABLE 0x34, IN 0x64, STATUS 0x74, PIN0 0xd4, FUNC0_IN_SEL
  0x2d4 with bit 8 as the matrix select and 0x40/0x60 as the constants, FUNC0_OUT_SEL 0xad4); a
  wrapper maps them onto the shared model. IO_MUX pad n is at 4n (the shared routing expects 4 + 4n).
  29 pins; U0TXD 11, U0RXD 12.
- **PCR**: SYSCLK_CONF's read-only fields (HS_DIV_NUM 2, CLK_XTAL_FREQ 48), every peripheral's READY
  bit (the ROM polls PCR_UART0_CONF.UART0_READY after a reset pulse), BUS_CLK_UPDATE done at once.
- **efuse**: the command register moved to 0x1d8 (0x1d4 is STATUS); BLK1 word 2 holds the wafer
  version v1.0, TEMP 1 ("H"), FLASH_CAP 1 ("F4"), FLASH_VENDOR 1 (XMC), PSRAM_CAP 0: what esptool
  v5.x reads as "ESP32-C5HF4 (revision v1.0)", and BLK_VERSION v0.3, as the board's; BLK0's
  XTAL_48M_SEL and XTAL_48M_SEL_MODE say 48 MHz. The MAC is the placeholder the other chips use
  (`10:20:30:40:50:60`).
- **flash**: JEDEC 0x46 0x40 0x16 (XMC, 4 MB; `SPI_FLASH_XMC_2` in `spi_flash/include/spi_flash/spi_flash_defs.h:84`,
  and what the board's `esptool flash_id` reads) and the AXI FIFO status the ROM's `SPI_init` waits on,
  which moved from 0x170 (C6) to SPI_SMEM_AXI_ADDR_CTRL (0x178).
- **LP timer**: LP_TIMER_UPDATE.MAIN_TIMER_UPDATE is bit 27 here, bit 28 on the C6.
- **cache**: the C5's own cache_reg.h: freeze, lock, sync, preload and autoload finish at once.
- **regi2c**: the analog master answers the o-code calibration's done flags (I2C_ULP register 3,
  O_DONE bit 0 and BG_O_DONE bit 3), which IDF runs when the efuse block version is below v0.2: not
  on this board (v0.3), but on parts with older calibration.

### What the bring-up found

Each was a hang or a warning on the console until modelled:

- `uart_hal_init_reset` in the ROM spins on PCR_UART0_CONF.UART0_READY: PCR's READY bits are read-only
  ones.
- The ROM boots into download mode with the model's old default strap (0x0f); the C5's strap layout
  is new, 0x18 is SPI boot.
- `SPI_init` waits for SPI_SMEM_AXI_ADDR_CTRL's "all AFIFOs empty" bits (0x178, not the C6's 0x170).
- The bootloader's entropy loop and every log timestamp read `rdcycle`, which needs the Zicntr
  counters on the core (`I (0)` everywhere without them).
- The app's o-code calibration polls the RTC counter through LP_TIMER_UPDATE: the C6's latch bit (28)
  never fired, so the counter read zero and the loop never timed out. With the latch at bit 27 it
  timed out with `W ocode_init: o_code calibration fail`, which the done flags removed.
- `MSPI Timing: tuning fail, best point is fallen back to index 4`: a flash that reads correctly at
  every one of the 14 sampling points is not silicon — IDF rejects a passing run longer than six
  (`MSPI_TIMING_FLASH_CONSECUTIVE_LEN_MAX`). SPI1 reads under timing calibration now pass only at the
  five points around IDF's default (indices 2-6), so the tuning ends at index 4 as IDF's default
  would. The real window is unknown; this is the one piece of behaviour chosen to match a log, not
  read from a header.

## Stubbed, faked or missing

- **Register RAM** behind everything else hello_world touches: PMU, the LP analog and I2C blocks,
  HP_SYSTEM, the APMs and TEE, KEYMNG, APB_SARADC, MODEM blocks. They read back what was written.
- **Watchdogs** (TIMG, LP_WDT) never fire; **deep sleep** is not wired (the C6's model would need the
  C5's PMU offsets checked first). The timer groups share the C6's offsets but not all fields: the
  watchdog interrupt is bit 2 here (bit 1 on the C6), and the USE_XTAL and RTC_CALI_CLK_SEL clock
  selects moved to PCR (`timer_group_reg.h`), so a watchdog model needs its own arm.
- **Reset values** not modelled: the IO_MUX pads start at zero (the C6 model seeds its TRM table, so
  the native U0RXD pad is found only once firmware sets FUN_IE), SPI_MEM_MMU_POWER_CTRL reads 0, and the
  LP blocks' DATE registers read the C6's values.
- **No radio** — WiFi 6, BLE and 802.15.4 are not modelled; no GDMA, LEDC, I2C, SPI2, I2S, ADC.
  The RMT transmitter is the C6's (`RmtCompact`: `rmt_reg.h` has the C6's offsets), on source 55.
- **`--boot app`** maps the image and jumps to it without the bootloader's system setup; ROM boot is
  the tested path.
- **The RTC slow clock** ticks at 150 kHz (240 MHz / 1600, as the C6 model's 160 MHz / 1067), not
  RC_SLOW's 136 kHz.
- **Time**: the core runs at 240 MHz from the first instruction (the ROM really runs on the crystal
  until the bootloader switches), so the bootloader's timestamps start earlier than silicon's.
- **The browser**: the wasm module builds a C5 (`esp32sim_new("esp32c5")`) but the page does not offer
  it yet (`web/emu.js` MEMORY/romFor/the board list and `web/workbench.js` CHIP/BOARD have no C5 arm, no
  manifest in `web/wasm/fw/`).

## Next steps

- WiFi: the blob drives the MAC and PHY in MODEM0/MODEM1 (0x600A0000/0x600AC000, reg_base.h), with
  no register header for them, as on the C6; start as the C6 did, from the PHY's regi2c and baseband polls, then `StationLink`.
  Dual band means the 5 GHz channel plan in the beacons.
- 802.15.4: `ieee802154_reg.h` is present at the C6's address (0x600A3000); check the struct against
  the C6's before reusing `esp32c6::radio`.
- BLE: the C6 path (`esp32c6::ble`, the controller hooks) against the C5's ROM BLE symbols.

## The board: `--board waveshare-c5-mini`

The Waveshare ESP32-C5-MINI-KIT: LED1, a WS2812B, on GPIO27 and the BOOT key on GPIO28, from the
board's schematic ([boards.md](boards.md#waveshare-c5-mini--waveshare-esp32-c5-mini-kit-esp32-c5)).
Waveshare's `02_RGB` example (`examples/waveshare-c5-mini/`) runs unmodified: the led_strip driver
sends each frame through RMT channel 0, whose transmit-done interrupt reaches FreeRTOS through the
CLIC, and the LED follows the log:

```
I (37) example: Example configured to blink addressable LED!
I (37) example: Turning the LED OFF!
I (1037) example: Turning the LED ON!
...
[emu] rmt: 5 transmissions
[emu] waveshare-c5-mini: led [16, 16, 16] (5 updates); gpio events 0
```

`external_waveshare_02_rgb_blinks_led1` (`esp32c5/tests/board.rs`, needing `C5_RGB_DIR`) holds it to
that; `an_rmt_frame_on_gpio27_lights_led1` checks the same path with register writes alone.

## Capturing the board's console

How the comparison above was taken.

With the MINI-KIT on USB (USB-Serial/JTAG; the port name differs):

```sh
. ~/esp/esp-idf-v5.5.4/export.sh
python -m esptool --chip esp32c5 -p /dev/cu.usbmodem101 chip_id
python -m espefuse --chip esp32c5 -p /dev/cu.usbmodem101 summary > c5-efuse.txt
cd examples/hello_world-c5 && idf.py set-target esp32c5 build && cd build
python -m esptool --chip esp32c5 -p /dev/cu.usbmodem101 -b 460800 --before default_reset --after hard_reset write_flash "@flash_args"
idf.py -p /dev/cu.usbmodem101 monitor --no-reset     # then press RESET; or capture 27 s with pyserial
```
