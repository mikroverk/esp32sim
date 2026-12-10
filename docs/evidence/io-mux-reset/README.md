# IO_MUX reset values on the ESP32, S3, C3 and C6

Base: upstream/main `48565dc7`. The final source is the commit containing this receipt. The
"main" emulator runs used `1f5ccf8e`, whose IO_MUX, eFuse, pin-routing and UART-pin code is the
same as `48565dc7`; this change gave identical dumps on `50efed94` and on `48565dc7`. Inputs,
hashes and commands are in [inputs.json](inputs.json); every dump is in [dumps.json](dumps.json),
and [compare.py](compare.py) prints the table below from it.

The four chips built IO_MUX as zeroed register RAM, so after a reset every pad read 0: no input
enable (FUN_IE), no pulls, drive 0. Silicon starts most pads with FUN_IE set and drive 2, and the
console's U0RXD with its pull-up. With FUN_IE clear the pin router gives U0RXD no input, so a
board's bytes on that pin were dropped as unrouted until the guest itself set FUN_IE. The S3, C3
and C6 ROMs select U0RXD's function and pull-up with a read-modify-write but never set FUN_IE, and
the ESP32 ROM does not touch the pad: on silicon the reset value already has it.

Each chip now builds IO_MUX, and the pulls it hands the GPIO model, from a table of reset values
(`IO_MUX_RESET` and `PIN_CTRL_RESET` in each chip's `periph.rs`), on power-up and on every chip
reset.

## Where the values come from

The pad tables of the Technical Reference Manuals give each pad's drive strength and its reset
input enable and pulls: ESP32-S3 TRM v1.8 Table 6.12-1, ESP32-C3 TRM v1.4 Table 5.12-1,
ESP32-C6 TRM v1.2 Table 7.12-1 (DRV and Reset columns, MCU_SEL 0), ESP32 TRM v5.9
Table 6.10-1 (Reset column; drive 2 from the ESP32 datasheet v5.3). The tables were checked
against silicon with a probe image ([probe/](probe/)), whose bootloader hook copies the 64
words of the IO_MUX block before the bootloader's own initialisation, so only the mask ROM has
run, and prints them once the console is attached; `app_main` prints them again.

The mask ROM changes some pads before that copy (the flash pads, U0TXD and, on the C6, the SDIO
pads). Which ones was read from the same images in the emulator with `--debug mmio`, the ROM
being the same code: the S3, C3 and C6 ROMs set MCU_SEL 1 on SPIHD and SPIWP and pull-ups on the
flash and UART0 pads, the C6 ROM clears the SDIO pads' pull-ups, and the ESP32 ROM (`rev300`, and
`rev0` for these v1.0 boards: the same pads) the flash pads and U0TXD's pull-up. Every other pad
the copy holds is the reset value.

Where silicon and the table disagree on a pad the ROM does not write, the table here follows
silicon:

| Chip | Pad | TRM | Silicon before the bootloader |
| --- | --- | --- | --- |
| ESP32 | GPIO 13 (MTCK) | IE, WPD | IE (`0xa00`) |
| ESP32 | GPIO 14 (MTMS) | IE, WPU | IE (`0xa00`) |
| ESP32 | GPIO 27 | input disabled | IE (`0xa00`) |
| ESP32-S3 | GPIO 26 (SPICS1), 47, 48 | MCU_SEL 0 | MCU_SEL 1 (`0x1b00`, `0x1a00`) |
| ESP32-C6 | GPIO 27 (VDD_SPI) | MCU_SEL 0 | MCU_SEL 1 (`0x1800`); its functions 0 and 1 are both GPIO27 |
| ESP32-S3, C3, C6 | U0TXD (GPIO 43, 21, 16) | "4": OE, WPU (no IE) | IE, WPU, drive 2 (`0xb00`) |
| ESP32-S3, C3, C6 | MTCK (GPIO 39, 6, 6) | "1*": IE, WPU (EFUSE_DIS_PAD_JTAG = 0) | IE (`0xa00`) |

The ROM does write U0TXD, but it only ORs in FUN_WPU: the emulator on main, whose IO_MUX started
at 0, reads `0x100` there at bootloader entry. The IE and drive bits silicon shows are therefore
the reset's. On MTCK, the ROM does not write the pad; whether the TRM's JTAG pull-up is applied
outside FUN_WPU or EFUSE_DIS_PAD_JTAG is set on these boards was not checked (their eFuses were not
read).

The datasheet's "After Reset" column agrees with the ESP32 TRM on GPIO 13, 14 and 27. Registers
with no pad on the S3 (GPIO 22-25) read `0x800`; on the ESP32, GPIO 20 (offset `0x78`, bonded on
some packages only) reads `0xa00` and offset `0x90` reads `0x800`. Both are modelled so. PIN_CTRL takes the silicon value too (the TRMs give `0x0`, partial
fields or, on the C3, `0x7ff`); the C6's `0x1def` matches IDF v5.5.5
`components/soc/esp32c6/register/soc/io_mux_reg.h:313-329`.

## Results

IO_MUX registers (PIN_CTRL and the pads, through the last pad) whose value at bootloader entry
differs from silicon:

| Chip, console | Silicon boards (reset reason) | main | this change |
| --- | --- | ---: | ---: |
| ESP32, UART0 | 2 (1, POWERON), identical | 37 of 37 | 0 |
| ESP32-S3, UART0 | 1 (1, POWERON) | 50 of 50 | 5: PIN_CTRL, GPIO 0, 8, 27, 28 |
| ESP32-S3, USB-Serial-JTAG | 1 (21, USB_UART_CHIP_RESET) | 50 of 50 | 4: GPIO 0, 8, 27, 28 |
| ESP32-C3, USB-Serial-JTAG | 1 (21) | 23 of 23 | 0 |
| ESP32-C6, USB-Serial-JTAG | 1 (21) | 32 of 32 | 0 |

The two S3 boards read the same pad values after a power-on reset and after a USB-Serial-JTAG
chip reset; they differ only in PIN_CTRL bit 15, which the ROM sets per chip. The S3's remaining
pads are the ROM's, not the reset's: the emulated S3 eFuse reads `SPI_PAD_CONFIG_CLK` as 8
(`esp-periph/src/efuse.rs` writes the wafer revision to `0x48` bit 18 instead of `0x50`), so the
emulated ROM takes the custom-SPI-pins path and configures GPIO 0 and 8 instead of SPIHD and
SPIWP. With the eFuse word corrected locally and this change, both S3 boards matched the emulator
on every pad, the UART board's PIN_CTRL bit 15 aside; that eFuse fix is not part of this change.

`tests/io_mux_reset.rs`, included by the four chip crates, checks U0RXD's pad and that UART0
receives on it after power-up and after `Machine::reboot`; on main it fails at the pad (`0`
against `0xb00`) on all four.

## Limits

- One C3 and one C6 board; two ESP32 and two S3 boards. Chip revisions: ESP32 v1.0, S3 v0.2;
  the C3 and C6 boards' early logs were not captured (the USB console attaches after them).
- The ESP32 values were measured on v1.0 silicon only, while the model and the classic goldens
  are v3.0 (`esp32_rev300_rom.elf`). The three ESP32 pads where the table follows silicon over
  the TRM (GPIO 13, 14 and 27) are the ones whose reset values ESP32 TRM v4.3 (2020-09) changed
  ("Changed the reset values for MTCK, MTMS, GPIO27 in Table 6.10-1"). A v3 board's dump would
  settle whether v3 silicon reads them the same.
- Registers past the last pad (reserved, and IO_MUX_DATE at `0xfc`) are still unmodelled.
- The P4 and the S31 keep a zeroed IO_MUX: no board of either was available.
- The emulated ROM writes were read from the emulator, not from silicon.
