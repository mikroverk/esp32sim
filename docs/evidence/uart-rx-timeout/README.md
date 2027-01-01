# UART receive timeout (RXFIFO_TOUT): silicon and the emulator

Base: upstream `150539ed`. [EX279](../../experiments.md#ex279).

Before this change `Uart::refresh_rx_full` raised RXFIFO_TOUT whenever the receive FIFO held a byte.
Host bytes beyond the 128-byte FIFO are released at the line rate (#344), so a driver that drains the
FIFO in its interrupt took one interrupt per byte: 873 for a 1000-byte burst through the ESP-IDF
driver, where the boards take 9. This receipt measures when silicon raises it.

## Registers

ESP-IDF v5.5.5, `components/soc/<chip>/register/soc/uart_reg.h` (v4.4.8 `include/soc/uart_reg.h` has
the same fields at the same offsets for the classic chip, the S3 and the C3):

| chip | rx_tout_en | rx_tout_thrhd | reset | unit |
|---|---|---|---|---|
| ESP32 | CONF1 (0x24) bit 31 (`:776-781`) | CONF1 bits 30:24 (`:782-788`), MEM_CONF (0x58) RX_TOUT_THRHD_H3 bits 20:18 (`:1056-1061`) | 0, 0 | 8 bit times (APB clock) |
| ESP32-S3 | CONF1 bit 23 (`:971-977`) | MEM_CONF (0x60) bits 26:17 (`:1293-1301`) | 0, 10 | 1 bit time |
| ESP32-C3 | CONF1 bit 21 (`:792-797`) | MEM_CONF (0x60) bits 25:16 (`:1059-1065`) | 0, 10 | 1 bit time (header; no board) |
| ESP32-C6 | TOUT_CONF_SYNC (0x64) bit 0 (`:1327-1334`) | TOUT_CONF_SYNC bits 11:2 (`:1342-1348`) | 0, 10 | 1 bit time |
| ESP32-C5, P4 | TOUT_CONF_SYNC (0x64) bit 0 | bits 11:2 | 0, 10 | 1 bit time (C5 header: "Measurement unit: bit time") |

What drivers write:

- `uart_set_rx_timeout(port, n)` (`esp_driver_uart/src/uart.c:2177-2190`) calls
  `uart_hal_set_rx_timeout` (`hal/uart_hal.c:152-156`), which multiplies n by the symbol length
  (`uart_hal_get_symb_len`, `:137-150`: start + data + stop + parity bits, 10 for 8N1).
- `uart_ll_set_rx_tout` stores that in bit times on the S3, C3, C6, C5 and P4 and sets rx_tout_en,
  or clears rx_tout_en for 0 (`hal/esp32s3/include/hal/uart_ll.h:965-974`,
  `hal/esp32c6/include/hal/uart_ll.h:1323-1333`). On the classic chip
  (`hal/esp32/include/hal/uart_ll.h:992-1008`) it stores (bits + 7) / 8 with the APB clock, and
  bits x 8 with REF_TICK ("Hardware issue workaround").
- `uart_driver_install` / `uart_intr_config` set `UART_TOUT_THRESH_DEFAULT` = 10 symbols
  (`uart.c:71`, `:2039`, `:1097`): 100 bit times, 13 units on the classic chip.
- Arduino-ESP32 3.3.4: `HardwareSerial` starts with `_rxTimeout(1)` (`HardwareSerial.cpp:123`) and
  `begin` calls `uartSetRxTimeout` (`:457`), which calls `uart_set_rx_timeout`
  (`esp32-hal-uart.c:941-953`); `setRxTimeout(symbols)` the same (`HardwareSerial.cpp:229-239`).
  One symbol is 10 bit times, 2 units on the classic chip.

## Boards

| board | chip | interface |
|---|---|---|
| esp32-A | ESP32-D0WDQ6, revision v1.0, 40 MHz crystal | UART bridge |
| esp32-B | ESP32-D0WDQ6, revision v1.0, 40 MHz crystal | UART bridge |
| s3-A | ESP32-S3 (QFN56), revision v0.2, 8 MB PSRAM | UART bridge |
| s3-B | ESP32-S3 (QFN56), revision v0.2 | USB-Serial/JTAG |
| c3-A | ESP32-C3 (QFN32), revision v0.4 | USB-Serial/JTAG |
| c6-A | ESP32-C6FH4 (QFN32), revision v0.2 | USB-Serial/JTAG |

esp32-B and c3-A were measured in a second session, with the same probe and rxcount images (the C3's
rxcount with its console on USB-Serial/JTAG, `rxcount-esp32c3-usj`), plus the REF_TICK set on both
classic boards. All images were built
with ESP-IDF v5.5.5 (CPU 160 MHz). `board.sh` saved flash 0x0-0x40000 before flashing, wrote it back
afterwards and verified it (`verify_flash`: digest matched on every board, every session).

The sessions ran on a board farm, whose `by exec` lent each board and passed its serial port and name in
`BY_PORT` and `BY_BOARD`. Nothing in the scripts depends on the farm; with a board on a local port:

```sh
BY_PORT=/dev/<port> BY_BOARD=esp32-A PY=python3 sh board.sh <build>/esp32 out             # probe
BY_PORT=/dev/<port> BY_BOARD=esp32-A PY=python3 sh board.sh <build>/rxcount-esp32 out rxcount-esp32-A rxcount
```

`PY` is a Python with esptool 4.x and pyserial; `capture.py` resets the board through RTS (EN), as the
usual USB-UART auto-reset circuit and USB-Serial/JTAG do.

## Probe: when TOUT rises

`probe/` (`build.sh`) runs UART1 in internal loopback (CONF0.loopback) with every UART1 interrupt
masked, writes rx_tout_thrhd and rx_tout_en directly, sends N bytes from the TX FIFO, and polls
INT_RAW and the RX FIFO count with interrupts off, timestamping with the cycle counter. Each case ran
five times; `summarize.py` folds the runs. Times are bit times of the configured baud after the last
byte's arrival in the FIFO (the count's last increment). In `clear` mode the probe clears TOUT at
each rise without reading, so the rise count shows whether it comes back; `keep` never clears;
`read_all` / `read_one` read all or one byte then clear; `read_noclr` reads all and does not clear;
`drain` reads every byte as it arrives. Full tables: [probe-summary.md](probe-summary.md); logs in
[boards/](boards/).

Classic ESP32 (esp32-A; esp32-B within the same spread, `probe-summary.md`), 115200 baud unless stated:

| case | first TOUT after the last byte | rises |
|---|---|---|
| thr 2 | 8.4-10.2 bit times | thousands (level) |
| thr 10 | 71.6-79.1 | level |
| thr 20 | 156.7-158.5 | level |
| thr 126 | 1002.1-1003.8 | level |
| thr 2 + RX_TOUT_THRHD_H3 1 (130 units) | 1032.3-1039.0 | level |
| thr 10, one byte | 73.0-79.6 | level |
| thr 10 / 2 at 9600 | 74.4-74.5 / 10.4-10.5 | level |
| thr 1 | between bytes of the burst (FIFO 2-3) | level |
| rx_tout_en 0 | none | 0 |
| thr 0, en 1 | at once, FIFO empty | level |
| REF_TICK, 9600: thr 10 / 80 | between bytes (FIFO 1) / 7.4 | level |

Classic ESP32 from REF_TICK (`build-reftick.sh`, the `PROBE_REFTICK` set: one byte, first rise only),
both boards, five runs each; model: thr x int / 10 REF_TICK cycles (CLKDIV = int + frag / 16):

| baud (CLKDIV) | thr | esp32-A | esp32-B | model |
|---|---|---|---|---|
| 115942 (8 + 10/16) | 8 | 0.75 | 0.65-0.74 | 0.750 |
| | 16 | 1.39 | 1.39-1.49 | 1.500 |
| | 40 | 3.62 | 3.62-3.71 | 3.750 |
| | 80 (Arduino `Serial`) | 7.33 | 7.33-7.42 | 7.375 |
| | 127 | 11.69 | 11.69-11.78 | 11.750 |
| | 128 (RX_TOUT_THRHD_H3 1) | 11.78 | 11.78-11.88 | 11.875 |
| 57761 (17 + 5/16) | 80 | 7.90 | 7.76 | 7.875 |
| 19207 (52 + 1/16) | 80 | 7.92 | 7.92 | 8.000 |
| 9603 (104 + 3/16) | 8 | 0.76-0.77 | 0.78 | 0.750 |
| | 40 | 3.97-3.98 | 3.98 | 4.000 |
| | 80 | 7.97-7.98 | 7.99 | 8.000 |
| | 127 | 12.58-12.67 | 12.59 | 12.625 |

With five bytes or 120 bytes at 115200 and thr 80 (TOUT cleared at each rise) it rose 6.76-6.87 bit
times after the last byte, about 0.6 earlier than after one byte (7.33-7.42; the model gives 7.375
either way), and came back after each clear: the same level as from APB. Against the one-byte points
the formula is within 0.1 bit time; rounded to an eighth of a bit time, the model within 0.13.

ESP32-S3 (both boards identical), ESP32-C3 and ESP32-C6:

| case | S3 | C3 | C6 |
|---|---|---|---|
| thr 10 | 9.02 | 9.03 | 9.00 |
| thr 20 | 18.99 | 19.02 | 19.02 |
| thr 126 | 124.99 | 125.03 | 125.02 |
| thr 10, one byte | 10.01 | 10.00 | 9.98 |
| thr 10 at 9600 | 8.99 | 8.99 | 8.99 |
| thr 1, 2 | between bytes (FIFO 1) | the same | the same |
| rx_tout_en 0 | none | none | none |
| thr 0, en 1 | at once, FIFO empty, level | the same | the same |

Common to all four chips:

- The count starts at each byte's arrival: with 5 + 5 bytes 5 bit times apart and thr 20 (S3, C6)
  or 20 units (classic), one TOUT, after the last byte; with a 200-bit gap and thr 10, a TOUT in the
  gap.
- `clear`: cleared with bytes waiting, TOUT is back at the next poll (0.1 bit time later): a level.
- `read_one`: five rises for five bytes: a read that leaves bytes does not restart the count.
- `read_all`: one rise. `read_noclr`: INT_RAW keeps the bit after the FIFO is empty until cleared.
- `drain`, `long_drain`: a FIFO emptied before the threshold raises nothing.
- `long` (120 bytes, rxfifo_full_thrhd 100): RXFIFO_FULL during the burst, TOUT after it as above.

Reading: on the S3 and C6 TOUT rises thr - 1 to thr bit times after the last byte enters the FIFO.
On the classic chip it rises between 8 (thr - 1) and 8 thr bit times after it, spread over runs: the
count ticks on a free-running divide-by-eight. From REF_TICK one unit is a tenth of CLKDIV's integer
part in REF_TICK (1 MHz) cycles, with no spread between runs: not the eighth of a bit time IDF's
`uart_ll_set_rx_tout` assumes (bits x 8), so Arduino `Serial`'s 80 is 7.4 bit times at 115200.

## Model

`esp-periph/src/uart.rs`, `ToutRegs` per layout. RXFIFO_TOUT rises once rx_tout_en is set and
rx_tout_thrhd x unit bit times have passed since the last byte entered the FIFO with bytes still in
it: 8 x thr on the classic chip from APB, the upper end of silicon's spread; from REF_TICK, which
Arduino-ESP32 3.x's `Serial` runs on, thr x int / 10 REF_TICK cycles as measured, rounded to an eighth
of a bit time. With thr 0 it rises at once. Then it
is a level (INT_CLR re-raises it while bytes wait), until the next byte restarts the count or a read
empties the FIFO. A write that enables the timeout while bytes wait starts a fresh count. The count
advances in eighths of a bit time as they pass (CPU cycles x 8 x baud), so a baud change mid-wait
counts the rest at the new rate. `input_deadline` reports the expiry so idle skip and tick deferral
stop for it.

## End to end: receive interrupts for a burst

`rxcount/` (`build-rxcount.sh`): the ESP-IDF driver with its defaults (rxfifo_full_thrhd 120, RXFIFO_FULL
and RXFIFO_TOUT), `uart_set_rx_timeout(1)` or `(10)`, counting UART_DATA events (one per receive
interrupt that moved bytes; `timeout_flag` when TOUT was among the causes) until 300 ms of quiet.
Rounds 1-3 loop UART1 back to itself and send with `uart_write_bytes` (boards only: the emulator does
not model loopback); rounds 4-6 receive on UART0 from the host after `READY4-6` (`capture.py
rxcount` on the boards, `--inject-on` in the emulator, `emu-rxcount.sh`). The C3 and C6 boards have only
USB-Serial/JTAG, so their images (`rxcount-esp32c3-usj`, `rxcount-esp32c6-usj`) run rounds 1-3.

| round | boards (both ESP32, S3; C3 and C6 rounds 1-3) | emulator main `150539ed` (all four chips) | this branch (all four chips) |
|---|---|---|---|
| 1000 bytes, tout 1, loopback | 9 events, 1 TOUT | - | - |
| 1000 bytes, tout 10, loopback | 9, 1 | - | - |
| 2 bytes, tout 10, loopback | 1, 1 | - | - |
| 1000 bytes, tout 1, host | 9, 1 | 873, 873 | 9, 1 |
| 1000 bytes, tout 10, host | 9, 1 | 873, 873 | 9, 1 |
| "?\n", tout 10, host | 1, 1 | 1, 1 | 1, 1 |

`cli/tests/uart_rx_timeout.rs` (`external_uart_rx_timeout_burst_interrupts_match_silicon`) runs
rounds 4-6 on the classic chip, S3, C3 and C6 and expects the boards' counts.

## The classic chip's UART clock

The classic bus hands the peripherals its cycles at the 240 MHz reference clock (`tick` passes
`cycles * cpu_scale_half() / 2`), and `Peripherals::tick` handed them to the UART as if they were CPU
cycles (`480 MHz / cpu_scale_half()`). Queued host input and the timeout then ran 6x fast with the CPU at
40 MHz (the ROM, download mode), 1.5x at 160 MHz (IDF's default) and right only at 240 MHz. With the CPU at
its reset clock a 16-bit timeout rose after 926 CPU cycles instead of 5552. The UART now counts them at
240 MHz, the bus-time reference `periph::CPU_HZ` the other classic devices use; `uart_rx_timeout_rises_after_the_idle_threshold_through_the_bus`
(`esp32/tests/host_devices.rs`) pins it with steps short enough to see the count itself. The S3, C3, C6,
C5 and P4 tick their UARTs in CPU cycles at their fixed model clock and are unchanged.

## CONF0 at reset: the driver's timeout before `uart_param_config`

Later addition: base `a03b9777`, fix `176a06ad`. **Emulator only; no board ran this probe.**

`uart_hal_get_symb_len` reads the frame format back from CONF0. `uart_driver_install` arms its default of 10
symbols through it, and `uart_param_config` does not recompute the threshold. The headers and TRMs reset CONF0 to
8 data bits and 1 stop bit; the emulator reset it to 0 on the S3, C3, C5, C6 and P4 and to 0x08000000 on the classic
chip, so a driver installed first, the order of the ESP-IDF guide and of `uart_echo`, counted 7 bits per symbol, not 10.

`reset-probe/` (`build-reset-probe.sh`, `emu-reset-probe.py`) puts 5 bytes on UART1 at 115200 and times the driver's
receive interrupt from the fifth byte in the FIFO. Microseconds, three rounds, programmed threshold in brackets:

| chip | order | `a03b9777` | `176a06ad` |
|---|---|---|---|
| ESP32 | install, param_config | 629 629 629 (9) | 906 906 906 (13) |
| | install, `uart_set_rx_timeout(10)`, param_config | 630 629 629 (9) | 906 907 907 (13) |
| | param_config, install, `uart_set_rx_timeout(10)` | 907 906 907 (13) | 907 907 907 (13) |
| | 5N1, delete, install, param_config 8N1 | 630 630 629 (9) | 629 629 629 (9) |
| ESP32-S3 | install, param_config | 610 611 610 (70) | 870 871 871 (100) |
| | install, `uart_set_rx_timeout(10)`, param_config | 610 610 610 (70) | 871 870 870 (100) |
| | param_config, install, `uart_set_rx_timeout(10)` | 870 871 871 (100) | 871 871 870 (100) |
| | 5N1, delete, install, param_config 8N1 | 610 611 609 (70) | 610 610 611 (70) |
| ESP32-C3 | install, param_config | 611 611 611 (70) | 872 871 871 (100) |
| | install, `uart_set_rx_timeout(10)`, param_config | 611 611 611 (70) | 871 872 871 (100) |
| | param_config, install, `uart_set_rx_timeout(10)` | 872 871 871 (100) | 871 871 871 (100) |
| | 5N1, delete, install, param_config 8N1 | 611 610 611 (70) | 611 611 611 (70) |
| ESP32-C6 | install, param_config | 610 611 611 (70) | 870 871 871 (100) |
| | install, `uart_set_rx_timeout(10)`, param_config | 611 610 610 (70) | 871 871 871 (100) |
| | param_config, install, `uart_set_rx_timeout(10)` | 871 871 872 (100) | 871 871 871 (100) |
| | 5N1, delete, install, param_config 8N1 | 611 611 611 (70) | 611 611 611 (70) |

Every round received its 5 bytes in one event with `timeout_flag` set.

Still open, both visible in the probe:

- The last order stays short: the emulator ignores the register reset that `uart_driver_install` gives a UART other than the
  console (the S31 alone models it), so a port reopened after another format keeps that format.
- CLKDIV still resets to 0, not 694: `uart_get_baudrate` before `uart_param_config` raises IntegerDivideByZero on the
  ESP32 and S3 and returns 4294967295 on the C3 and C6.

```sh
sh build-reset-probe.sh <build>                                        # ESP-IDF v5.5.5
python3 emu-reset-probe.py <repo>/target/release <build> <roms> esp32c3
```

On a board the image needs no host: it also sends the bytes itself through UART1's internal loopback.

The hello demos, which use no UART but the console's, run the same on `a03b9777` and `176a06ad`: 5 emulated seconds, the same
instructions, exceptions and interrupts, and the same console output (SHA-256 of stdout):

| demo | instructions | exceptions / interrupts | console |
|---|---|---|---|
| ESP32 | core 0 4,877,157, core 1 905,997 | 4858 / 999 | `75314ae8d8fc4f4043e2377dd7be290845d150ee927a12e9860cf0c96e2c10eb` |
| ESP32-S3 | core 0 3,238,469, core 1 1,605,831 | 4901 / 1005 | `0f3f3217a6e401b7ddafe338573750a487c02e9777c8a329ee8e864f2ca9b403` |
| ESP32-C3 | 800,000,000 (one per cycle, idle included) | 0 / 504 | `64381dc71371252f13a1eb01832c01d283a5abdabb2a61a3f7834708dab57dde` |
| ESP32-C6 | 800,000,000 (the same) | 0 / 505 | `5f25484fff6f12c9b2e0a58a7e61f7813778fc76580cd53eedffba7a6f43cd86` |

From the repository root, with each revision's `cargo build --release --bins` in `<bin>`:

```sh
hello() {   # BIN_DIR ROM_DIR CHIP_BINARY ROM IMAGE_PREFIX [ARGS]
  b=$1 r=$2 exe=$3 rom=$4 pre=$5 fw=web/wasm/fw/public; shift 5
  "$b/$exe" "$@" --boot rom --rom "$r/$rom" --flash-mb 4 --bootloader $fw/${pre}hello-bootloader.bin \
    --ptable $fw/${pre}hello-ptable.bin --app $fw/${pre}hello_world.bin --max-seconds 5 --no-dump 2>hello.err | shasum -a 256
  grep insns hello.err
}
hello <bin> <roms> esp32sim esp32_rev300_rom.elf classic- --chip esp32
hello <bin> <roms> esp32sim esp32s3_rev0_rom.elf ""
hello <bin> <roms> esp32sim-c3 esp32c3_rev3_rom.elf c3-
hello <bin> <roms> esp32sim-c6 esp32c6_rev0_rom.elf c6-
```

## Workload: NMEA at 9600

`nmea/` (`build-nmea.sh`): the IDF driver on UART1 at 9600 with its defaults, read line by line from
its event queue. `nmea.script` (`emu-nmea.sh`, `--script-uart-crlf`) sends a GPS fix of five
sentences, 342 bytes with CR LF, each second for ten seconds; the emulator puts 128 bytes in the FIFO
and paces the rest at 9600. 12.5 emulated seconds:

| chip | main: RX interrupts (TOUT) | branch | main core 0 / core 1 instructions | branch |
|---|---|---|---|---|
| ESP32 | 2090 (2090) | 30 (10) | 14,477,586 / 1,816,698 | 4,879,149 / 1,814,948 |
| ESP32-S3 | 2090 (2090) | 30 (10) | 14,607,655 / 2,613,335 | 5,078,762 / 2,609,255 |
| ESP32-C3 | 2090 (2090) | 30 (10) | 2,000,000,000 (one per cycle, idle included) | the same |
| ESP32-C6 | 2090 (2090) | 30 (10) | 2,000,000,000 | the same |

Interrupts reported by the emulator (all sources): ESP32 6775 to 2666, S3 6771 to 2671, C3 5521 to
1420, C6 5523 to 1423. Bytes (3360) and lines (50) are the same on both. The core running the UART
task (core 0) executes 66 % (ESP32) and 65 % (S3) fewer instructions: main spent them in the
per-byte interrupts. A real GPS sends at the line rate from its first byte, so silicon takes three
FULL and one TOUT per fix as the branch does: the 128 bytes the emulator puts in the FIFO at once
change only when the first FULL comes.

## CPU

The change touches the per-tick UART check on every chip, so `ab.sh` alternated main `150539ed` and
the branch, seven pairs, 30 emulated seconds, on the hello demos and pocket-tank (samples in
[cpu.txt](cpu.txt); rustc 1.100.1, aarch64 macOS, shared machine). Instruction counts and console
hashes are identical in every run: these images never receive.

| demo | main median user s | run 2 branch | branch slower | run 1 (without the S3 write hook): main, branch, slower |
|---|---|---|---|---|
| classic hello | 0.20 | 0.20 | 0/7 | 0.20, 0.20, 1/7 |
| S3 hello | 0.37 | 0.37 | 0/7 | 0.37, 0.37, 0/7 |
| C3 hello | 4.11 | 4.09 | 1/7 | 4.06, 4.05, 0/7 |
| C6 hello | 2.35 | 2.33 | 0/7 | 2.32, 2.30, 0/7 |
| pocket-tank (S3) | 60.54 | 61.45 | 3/7 | 58.56, 58.49, 3/7 |

pocket-tank's run 2 medians differ by 1.5 %, but the branch was slower in only three of seven pairs
and the mean pair difference is 0.0 % (pairs from -4.6 % to +2.4 %, under a load average rising from
4 to 6); run 1 gave -0.1 %. No cost is resolved at this noise level.

Run 3 (main `cbbc7a7b`, load average 6-10) is after the S3 moved its per-tick check to a `uart_busy`
flag: testing `needs_time()` on its three UARTs every tick had cost pocket-tank about 0.8 %. S3 hello 0.39
→ 0.38 s, slower 1/7; pocket-tank over 14 pairs 59.41 → 59.70 s median, slower 8/14, median pair
difference +0.07 %, mean −0.05 % (−2.3 % to +3.4 %). Instruction counts and console hashes identical.

Run 2's branch had the S3 bus refresh its tick budget after a UART write while a count ran; that hook
was later removed as redundant (the S3's register-write path refreshes the budget after every write), so
the branch is run 1's again there. The REF_TICK unit, the fresh count on enable and the classic UART's
240 MHz clock were added after these series. They change only code that runs while a timeout counts or
host bytes are queued, and the UART's register writes; the per-tick check (`needs_time`) is unchanged. One run per hello demo afterwards gave the same instruction counts
and console hashes as main; the series were not repeated, as another benchmark was running pocket-tank
on the machine at the time.

## Files

| file | what |
|---|---|
| `probe/`, `build.sh`, `board.sh`, `capture.py`, `summarize.py` | the timing probe, its build, the board session (save, flash, capture, restore, verify) |
| `build-reftick.sh` | the probe's classic REF_TICK case set (`PROBE_REFTICK`) |
| `rxcount/`, `build-rxcount.sh`, `emu-rxcount.sh` | the end-to-end image |
| `reset-probe/`, `build-reset-probe.sh`, `emu-reset-probe.py` | the timeout by order of the driver calls, and the reset values |
| `nmea/`, `nmea.script`, `build-nmea.sh`, `emu-nmea.sh` | the workload |
| `boards/` | console logs of the probe and rxcount sessions |
| `probe-summary.md` | `summarize.py` over the four probe logs |
| `cpu.txt`, `ab.sh` | host CPU samples |

Image hashes (SHA-256, app and bootloader):

| image | app | bootloader |
|---|---|---|
| esp32/uart_tout_probe.bin | `57da366b9874d1d2c78f1754c84ec84b5911d95e6f289a6a73c95d784e79870a` | `a14bf63f2cb8a4c6c03393c82debaa3b15847761e2b645ab68edbd565f6813b5` |
| esp32s3/uart_tout_probe.bin | `65b482706850fb2005d3e5c2e4b9867e9394626199fdeb908c14d1b864c7aff2` | `4a25a210ca8c0db8f4401ec6ecdcfebe8c84d42cab3e1db0760472de52b866fc` |
| esp32c3/uart_tout_probe.bin | `e337ec694e51a4b6281f2f22f95cf8e0290de51b487b808d98f515853c7007ee` | `4b6a2736dc8286e2322a46986d2afa3650c8f34d9eda335fd510ef42e7ffb938` |
| esp32c6/uart_tout_probe.bin | `6f237cb4a3ecabc45a77d509ae021a9dea842142872d4d69b3f0660c8039046e` | `a5c3890550660d9cd395f77a225bd5528306e1ad02209dc0ab26332b0918dfce` |
| rxcount-esp32/uart_rxcount.bin | `4f4c7b0da0992982459763ac541981163fb1ddfeb36944a96ec3d3cd659746a8` | `b8f2cbb2163d543c51fde86c072b501371a0823016e786cd20d57f53f0c8a81d` |
| rxcount-esp32s3/uart_rxcount.bin | `655809b0dfba07286454d170a23513eb26966b0079fc81c2f8749fc894946dfa` | `6bf0c6595c16132fd9bc3d961e2d189f1cb28c1a88beed2bf0adc97165c77147` |
| rxcount-esp32c3/uart_rxcount.bin | `71e9ae6ed513a07f9e7c0ad089c4d6a75156a70c5077981211cfbd9d1cfeeb58` | `53db67e6852173267e2e7fd875b06dd64e82f1cc7b695dde663c1c4fa70ec702` |
| rxcount-esp32c6/uart_rxcount.bin | `94d9d444cca5e5c596b0de15f6500286306c3d62fbc6b0490b5f8bc78cd934d2` | `faaa35ea18f76fb219de7b4588840064c6d1c76c6171392403f5ffb38613fa17` |
| esp32-reftick/uart_tout_probe.bin | `21d08a743a6a817783344b653dae81d22c68b2a80e0df2afe2863d34344bdf4c` | `59a1224def5882f9514af4ec3e726c81a0df87ed0cb0d7ad8b2a8711d768fa4f` |
| rxcount-esp32c3-usj/uart_rxcount.bin | `d27fa34f2319ce3488279ec51ac29abd4ff11f192e88e5de012cfb72f41168c2` | `62b9edfc90a4fee6d926e989ddd19a45917d5731f7a4feb2482f47ee361f533d` |
| rxcount-esp32c6-usj/uart_rxcount.bin | `26bba4519977ea67c5b4e7b8f4445f3bc783b54a24b2ed1415d34289de9d91e3` | `5f99e1d7fcef18bc4b5a862e112e0b00ae2c8025f7d864167f4d665637e1328b` |
| nmea-esp32/uart_nmea.bin | `a7320f69e7624d79013141587c03041912ffab1c09f601e6351c6358d27764bf` | `fb0a2b8a2d453c305846ece4769bf071937f2891ef876df0fb9e1fd306480dc9` |
| nmea-esp32s3/uart_nmea.bin | `2a385ca50dcb877592965d78589d734819486bb7363c5f0a69fca903e7c7ea44` | `cc14a7f1c06b97538e4a4621b8bad244b0538de7a286ff834083e8ea2f0ac385` |
| nmea-esp32c3/uart_nmea.bin | `eb33c899f3385a54aaff205e9fec66007258fe9b53b70510c30666b9576792d2` | `1dd51c4aa743bfb1650cd1f0c1624b9cf60d9974836fe3735d6acac71246d182` |
| nmea-esp32c6/uart_nmea.bin | `19199c4c484b02ffc848026f30674420bf7a0d85942e804472bc56476e76680d` | `a1eb344a8210c6cdba92886317a44a774d8783ae5dc9b27b8c1d7efbf8c102c9` |
| reset-esp32/uart_reset_probe.bin | `bd9d44d47809a7722452193265b565295f2a576f2befca6cc7b3229e23459038` | `eb68f1214537c56a60949a58477c7aacceeb9846f6ae3dc63a3eabd1086e029c` |
| reset-esp32s3/uart_reset_probe.bin | `e7c79cbc9bc317b95a538dcb663c520ba8b981cbf511d983fd9c0254d8565a6f` | `837d2cf9740a79c575ac9ab91d83b43944d75e02293ac59bb6980035cd97f85c` |
| reset-esp32c3/uart_reset_probe.bin | `26d6bac560075faa711f63be0f599b30d4b50f8a599c515b715d2e9bb96a414c` | `ce279eae77d3cdd6a4523a2aea9a5cc20940859bb88ec009d06d50c134c10ae3` |
| reset-esp32c6/uart_reset_probe.bin | `e294d75c34d631c9c3e4b96015ff872cec223a7eeeae5f4530925ad8d7973f63` | `cd9eae71172a12985707cb769047030e197cc73cd18a4ab7586bc765ec4e3850` |

ROMs: `esp32_rev300_rom.elf` `920b7063…cca31`, `esp32s3_rev0_rom.elf` `c0ce0f33…34cfd`,
`esp32c3_rev3_rom.elf` `19ac22e0…8fc3c`, `esp32c6_rev0_rom.elf` `788e1d38…3f551`. The first runs took them
from esp-rom-elfs 20241011 (the set ESP-IDF 5.x installs), later ones from 20260528
(`tools/fetch-rom-elfs.sh`); these four files are byte-identical in both (`tools/fetch-rom-elfs.sh:9`).

## Limitations

- The C5 and P4 are modelled on the C6's register, unmeasured.
- Two classic boards, both v1.0; the emulator runs the ECO3 ROM.
- REF_TICK was measured with one byte and thr 8-128 at four bauds; the unit's formula is fitted to
  those points, not taken from documentation. With 5 or 120 bytes TOUT rose 6.8 bit times after the
  last byte (one byte: 7.3-7.4); the model gives 7.375 either way.
- Enabling the timeout while bytes already wait was not measured; the model counts from the enable.
- The probe times by polling (about 0.1 bit time per poll at 115200), not a GPIO and a logic analyser.
- RX timeouts with hardware flow control (rx_tout_flow_dis) are not modelled.
