# Classic ESP32: interrupt latency after a UART INT_ENA store, and the download ROM's SYNC

Base: upstream `cecd69c2bd4b2f44c156a601c7aabf74cfd72609`.

The classic mask ROM's `uart_buff_switch` (0x400093c0) enables a UART's RXFIFO_FULL interrupt
(`s32i.n` at 0x4000941b) one instruction before it stores which UART `uart_rx_intr_handler` serves
(`s8i` at 0x4000941d). The emulator took the interrupt at the next instruction boundary, so the
handler ran for the other UART and discarded the bytes of a SYNC packet already in the FIFO. This
measures how many instructions silicon retires after such a store before it takes the interrupt,
and how the download ROM answers SYNC on silicon. `bus::ENA_HOLD` is chosen from it.

## Hardware

Two ESP32-D0WDQ6 boards, revision v1.0 (ECO1), 40 MHz crystal, CH340 USB-UART, reached through an
RFC2217 tunnel; the tunnel's host and the boards' identifiers are omitted. Revision v1.0 runs the
rev-0 mask ROM (`esp32_rev0_rom.elf`, SHA-256
`bef39889393de40d7ae8dcf1cfe0bba32435a96a0b6ec35839724a9fddd6049f`), not the ECO3 ROM the emulator
loads. Its code from `UartConnCheck` to `RcvMsg` (0x40008738–0x40009560, `uart_buff_switch`,
`uart_rx_intr_handler` and `uart_baudrate_detect` included) is instruction for instruction the
ECO3 one; its `main` runs the same `UartConnCheck(0)`/`UartConnCheck(1)` loop at shifted addresses.
The interrupt latency is a property of the CPU and the interrupt matrix, not of the ROM; ECO3's
changes are not expected to affect it, but no ECO3 board was measured.

## Interrupt latency probe

`firmware/` is an ESP-IDF v5.5.5 app (default sdkconfig, `idf.py set-target esp32`). UART2's
TXFIFO_EMPTY is raised while its TX FIFO is empty; an IRAM function stores INT_ENA = TXFIFO_EMPTY
(after `memw`), then markers 1–8 with one `s32i.n` each and 9–64 with one `addi.n` + `s32i.n`
each. The level-1 ISR records the last marker stored and masks the source. 1000 runs at each CPU
clock (`rtc_clk_cpu_freq_set_config`; APB is 80 MHz at 160 and 240 MHz and equals the CPU clock at
40 and 80 MHz). The disassembly of `probe` was checked: nothing between the INT_ENA store and the
markers. Built image hashes:

| file | SHA-256 |
|---|---|
| `ena_latency.bin` | `e4550bebc25627d012f9604ebb13651f33f57551fff6abe10684c0ffdcad87dc` |
| `bootloader/bootloader.bin` | `555aee69008125e2d2cf7bdc7790fc132f7fac389c109564eed2ad044fc53d73` |
| `partition_table/partition-table.bin` | `7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820` |

Marker the ISR saw (both boards, 1000 runs each; `results.json` has the histograms):

| CPU / APB MHz | silicon | instructions retired | emulator at `cecd69c2` | emulator, `ENA_HOLD` = 9 |
|---|---|---|---|---|
| 40 / 40 | 8 (one run 7) | 8–9 | 0 | 8 (876), 6–7 (124) |
| 80 / 80 | 8 | 8–9 | 0 | 8 (875), 6–7 (125) |
| 160 / 80 | 10 (one run 9) | 12–13 | 0 | 8 (874), 6–7 (126) |
| 240 / 80 | 11 (one run 12) | 14–15 | 0 | 8 (876), 6–7 (124) |

A marker m ≤ 8 means m or m + 1 instructions retired after the store; above 8 each marker is two
instructions. Silicon's latency grows with the CPU:APB ratio, so part of it is counted in APB
cycles. The emulator's hold counts re-derivations of the interrupt lines rather than cycles
(scheduling rounds end only every quantum, so device time cannot place the store): the
interpreter re-derives after every instruction, the native JIT at the next load, store or block
end (here the same, since every instruction after the store is a store), and a round boundary
inside the hold uses up two or three re-derivations without an instruction. Where a boundary
falls inside the hold the marker is lower, so the tail depends on the run loop and the workload.
The emulator columns above are the dual-core probe under `esp32sim` (`Machine::run`). The JIT and
`--no-jit` gave identical histograms. A sweep of `ENA_HOLD` at 40 MHz is in `results.json`.

`Machine::run_until_cycle` (the regression test's loop) schedules core 0 only and bounds a round
by `next_deadline`, which is 1 while a hold is pending. A unicore build of the same probe
(`CONFIG_FREERTOS_UNICORE=y` in `sdkconfig.defaults`; `ena_latency.bin`
`8e5f8beb5c752e516f6e3824d3f12466e96c85fa9965423cb7fdfb9cade48c77`, bootloader
`c9a2eef9b070d3afc8f09f78389f90e37888512e41a0f58592a3d52953426740`, partition table as above),
1000 runs per clock, JIT and interpreter identical:

| CPU MHz | `run_until_cycle` | `run` |
|---|---|---|
| 40 | 8 (999), 6 (1) | 8 (999), 6 (1) |
| 80, 160 | 8 (1000) | 8 (1000) |
| 240 | 8 (750), 6 (232), 5, 4, 2 (6 each) | 8 (750), 6 (250) |

The unicore build was not run on silicon. The cost-model path, which also bounds rounds by
`next_deadline`, was not measured.

Run in the emulator (the probe prints the same `ENA_LATENCY` lines on silicon):

```
esp32sim --chip esp32 --rom esp32_rev300_rom.elf --board esp32dev --boot rom --no-dump --console uart0 \
  --flash-mb 4 --bootloader build/bootloader/bootloader.bin --ptable build/partition_table/partition-table.bin \
  --app build/ena_latency.bin --max-seconds 4
```

## Download ROM SYNC on silicon

`rom_sync.py URL ATTEMPTS GAP_MS [PACKETS]` (pySerial 3.5; the caller supplies the port URL)
resets the board into download mode with esptool's DTR/RTS sequence, waits for `waiting for
download`, sends esptool's 46-byte SYNC packet every GAP_MS at 115200 baud and counts the
`c0 01 08 04 00 07 07 12 20` answers in each window. 30 attempts per board and gap:

| board | 5 SYNCs, 100 ms apart: first answered packet | 8 SYNCs, 10 ms apart: attempts answered |
|---|---|---|
| A | 3rd: 20, 4th: 6, none: 4 | 29/30 |
| B | 3rd: 20, 4th: 7, 5th: 3 | 30/30 |

The first two SYNCs of an attempt were never answered on silicon (the first feeds the autobaud
detector). Whole attempts can fail there as well, which is why esptool retries. The emulator
delivers a host packet into the FIFO at once and counts its autobaud edges at once, so with this
change it usually answers the first SYNC already (`cli` harness through `--uart-tcp`: 50 of 50
attempts answered, 47 of them from the first packet). That difference is left as it is.

## Not covered

No ECO3 board, no IDF 4.4 build of the probe. The probe measures a source raised before the store.
In the model a newly enabled bit is held for the whole window, whenever its source rises; a source
that rises after the window, or on a bit that was already enabled, is presented at once, as
before. On silicon only the raised-before case was measured.
