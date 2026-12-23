# Compiled loads and stores on the classic ESP32 (`fast_mem`)

Base: upstream `5f5bc341`. [EX282](../../experiments.md#ex282).

The Xtensa JIT compiles a load or a store as a TLB probe plus one host access, but only on a bus that
implements `Bus::fast_mem`. The S3's did, the classic ESP32's did not, so there every load and store
called a helper. This receipt measures what the JIT hands back on the classic chip, compares it with
the S3, and measures the classic `fast_mem` that follows from it.

## Workloads

| name | image | emulated |
|---|---|---:|
| crypto | `crypto_loop/` (here): SHA-256, AES-128-CBC and ECDSA P-256 with mbedTLS in software, ESP-IDF v5.5.4 | 2 s |
| gatt | ESP-IDF v5.5.4 `bluetooth/bluedroid/ble/gatt_server`, `--ble`, a 20-byte ATT write every 2 ms (`flood.py`) | 10 s |
| busy | `examples/arduino-busy-poll`, Arduino-ESP32 3.3.5 | 1 s |
| http | ESP-IDF v5.5.4 `protocols/http_request`, `--wifi --net none` | 20 s |
| hello | the repository's classic hello demo | 30 s |

`build.sh` and `build-arduino.sh` build them for both chips, `wl.sh` holds the command lines and
`inputs.sha256` the hashes. The random source of `crypto_loop` is fixed. Two runs of one binary give the
same instruction, exception and interrupt counts, console and `[irq]` table on every workload.

## What the JIT hands back on main

`census.txt`; counts from `native-census.patch` on the base, both cores, `census.sh` (5 / 20 / 3 / 20 s
for crypto, gatt, busy and http). The census of EX155 (`census.rs`) works in the WASM build only. Shares
of all guest instructions:

| | inline | memory helper | `h_exec` | block interpreter | loads/stores through a helper |
|---|---:|---:|---:|---:|---:|
| classic crypto | 72.60 % | 22.97 % | 4.44 % | 0 | 100 % |
| classic gatt | 59.74 % | 24.59 % | 15.67 % | 0 | 100 % |
| classic busy | 68.92 % | 20.16 % | 10.92 % | 0 | 100 % |
| classic http | 64.03 % | 25.33 % | 10.64 % | 0 | 100 % |
| S3 crypto | 94.88 % | 0.11 % | 5.01 % | 0 | 0.4 % |
| S3 gatt | 81.31 % | 2.79 % | 15.90 % | 0 | 11.0 % |
| S3 busy | 82.16 % | 5.05 % | 12.79 % | 0 | 29.5 % |
| S3 http | 81.88 % | 3.54 % | 14.59 % | 0 | 13.2 % |

- No block is refused for an operation on either chip: `compile` gives up only when the code cache is
  short, and a block it cannot do natively calls `h_exec` for that instruction.
- ENTRY and CALL8/CALLX8 lead `h_exec` (3 % to 10 % of all instructions), then the window spill (L32E, S32E), RSR
  (CCOUNT and PRID), WSR PS and RSIL. Its share is the same on both chips; the memory helper is what differs.
- The classic helpers' addresses are DRAM (68 % to 86 %, busy 10 %), IRAM and flash. In busy 45 % are
  GPIO and timer registers, which stay on the helper.

By host CPU (`profiles.txt`, samply at 2 kHz; a sample belongs to the first of these on its stack):

| classic, main | memory helper | `h_exec` | compiled code | block dispatch | round loop | device tick |
|---|---:|---:|---:|---:|---:|---:|
| crypto | 16.7 % | 5.0 % | 37.9 % | 22.7 % | 11.0 % | 5.8 % |
| gatt | 9.0 % | 6.8 % | 29.6 % | 18.5 % | 10.8 % | 13.9 % |
| busy | 13.0 % | 6.2 % | 25.9 % | 24.4 % | 21.0 % | 9.1 % |
| http | 14.0 % | 6.3 % | 30.4 % | 17.1 % | 14.1 % | 10.8 % |

The memory helper is 57 % to 77 % of the CPU time handed back, and 61 % to 84 % of the instructions
handed back. That is the cause this change removes.

The S3 with its `fast_mem` turned off (`s3-no-fast-mem.patch`, `ablation-s3.txt`, three pairs) costs
+25.9 % user CPU on crypto, +8.3 % on gatt, +4.3 % on busy and −2.3 % on http (noise; host instructions
+2.9 %).

## The change

`esp32/src/fast_mem.rs` publishes one table entry per 64 KiB page of:

| memory | guest addresses | writable |
|---|---|---|
| DRAM | 0x3ffa_e000 to the end of SRAM | yes |
| IRAM and the cache RAM | 0x4008_0000, 0x4007_0000 | yes |
| RTC FAST | 0x3ff8_0000 and 0x400c_0000: the same bytes, the same page versions | yes |
| mask ROM | IROM and DROM | no |
| flash | each window page that PRO MMU entry maps wholly inside the flash | no |

- The table is filled when the bus is made, when `set_flash_size` replaces the flash and at each PRO MMU
  table write; never on a miss. The interpreter and the helpers do no extra work.
- Every writable entry has `code: 1`, so a compiled store moves its page's version as `SocBus::written`
  does. DMA and the other bus masters write through the bus into the same buffers and move the same
  versions, so a compiled load reads the new bytes and compiled code in the page is decoded again.
- A helper ends the block when the interrupt lines are dirty (`block_break`), and `ENA_HOLD` counts on
  that. An inline access would not, so a block that starts with dirty lines gets an empty table. Lines
  that become dirty inside a block do so in a helper, which ends it.
- On the helpers: registers, PSRAM (`psram.rs` checks its cache gates at each access), RTC SLOW (its page
  shares a table slot with flash at 0x4010_0000) and the ROM's DRAM below 0x3ffa_e000 (not aligned to a
  version page).
- WASM is unchanged: its backend's memory path on this bus is unmeasured.

What the model did before and still does: the flash windows ignore the cache enable bit
(`DPORT_PRO_CACHE_CTRL_REG` 0x3ff0_0040 bit 3, ESP-IDF v4.4.8 and v5.5.4 `soc/dport_reg.h`), both cores
use the PRO MMU table, and SRAM1's instruction-bus alias (0x400a_0000) is separate memory.

## Result

`census-branch.txt`, same runs, same guest work:

| | inline | memory helper | `h_exec` | loads/stores through a helper |
|---|---:|---:|---:|---:|
| crypto | 72.60 → 95.43 % | 22.97 → 0.13 % | 4.44 % | 100 → 0.6 % |
| gatt | 59.74 → 83.24 % | 24.59 → 1.09 % | 15.67 % | 100 → 4.4 % |
| busy | 68.92 → 80.00 % | 20.16 → 9.08 % | 10.92 % | 100 → 45.0 % |
| http | 64.03 → 88.27 % | 25.33 → 1.09 % | 10.64 % | 100 → 4.3 % |

What is left is registers, plus stores that start in the first three bytes of a 256-byte version page or
cross its end, so every aligned store to an address ending in 00: the compiled path leaves those to the
helper on every chip (`PREV_PAGE_BYTES`).

CPU, `pairs.sh`, seven alternating pairs, medians (`pairs-classic.txt`, `pairs-others.txt`;
`summary.py main FILE`). "Slower" counts pairs in which the branch used more user CPU:

| classic ESP32 | main, user s | branch | host instructions | cycles | slower |
|---|---:|---:|---:|---:|---:|
| crypto, 2 s | 2.06 | 1.92 (−6.8 %) | −16.6 % | −8.3 % | 0/7 |
| gatt, 10 s | 1.28 | 1.24 (−3.1 %) | −6.8 % | −2.7 % | 1/7 |
| busy, 1 s | 1.99 | 1.79 (−10.1 %) | −4.3 % | −7.6 % | 1/7 |
| http, 20 s | 0.68 | 0.58 (−14.7 %) | −11.5 % | −15.3 % | 0/7 |
| hello, 30 s | 0.22 | 0.21 (−4.5 %) | −11.5 % | −6.8 % | 1/7 |
| T-Display sketch, 1 s | 0.77 | 0.71 (−7.8 %) | −7.6 % | −7.2 % | 0/7 |

| other chips | main, user s | branch | host instructions | cycles | slower |
|---|---:|---:|---:|---:|---:|
| S3 hello, 60 s | 0.79 | 0.78 | 0.0 % | −1.1 % | 0/7 |
| S3 pocket-tank, 1 s | 1.39 | 1.40 | 0.0 % | 0.0 % | 4/7 |
| C3 hello, 8 s | 1.14 | 1.14 | 0.0 % | +0.2 % | 0/7 |
| C6 hello, 12 s | 0.99 | 0.99 | 0.0 % | −1.0 % | 0/7 |
| P4 hello, 1 s | 0.79 | 0.79 | 0.0 % | −0.3 % | 0/7 |
| S31 hello, 4 s | 1.02 | 1.02 | 0.0 % | −0.1 % | 2/7 |

Instruction, exception and interrupt counts, the console hash and the hash of the `[irq]` table are the
same in all runs of a workload, main and branch.

Crypto gains less than the S3's ablation loses because the classic helper is cheaper (16.7 % of the
samples against 24.1 %) and the inline probe is not free: compiled code goes from 37.9 % to 48.7 % of
the samples while the helper goes from 16.7 % to 0.5 %.

What a page without an entry costs: it now pays for the failed probe and then the same helper. A loop of
eight loads and a jump (`mem_cost.rs`, `mem-cost.sh`, seven alternating rounds, medians, `mem-cost.txt`),
per guest instruction:

| loads from | main, host cycles | branch | host instructions | slower |
|---|---:|---:|---:|---:|
| DRAM | 15.57 | 6.85 (−56 %) | −48.7 % | 0/7 |
| PSRAM | 58.83 | 60.12 (+2.2 %) | +2.3 % | 4/7 |
| a GPIO register | 281.37 | 284.40 (+1.1 %) | +0.5 % | 5/7 |
| RTC SLOW | 17.38 | 18.65 (+7.3 %) | +7.8 % | 7/7 |

The loop does almost nothing else, so these are upper bounds for a program. RTC SLOW is the one region
that is slower in every round; programs read it rarely.

## Correctness

- `esp32/src/fast_mem_tests.rs`, compiled code against the block interpreter: every load and store size
  at every region edge and at 4,000 random addresses (value, trap, memory, page versions, and that the
  inline path is taken exactly where it should be); a store into code that then runs, in IRAM and through
  RTC FAST's other address; a DMA write into a page with compiled loads and code; an MMU write inside a
  block; the flash cache disabled inside a run; dirty interrupt lines at a load.
- Eleven deliberate faults (`mutate.py`, `mutants.txt`): all fail at least one of those tests.
- `--no-jit` gives the same counts and console as the JIT on the six classic workloads
  (`no-jit-branch.txt`).
- `wasm/src/psram_tests.rs`, which also runs natively, asserts that no entry of the table reaches PSRAM,
  on a new machine and after a reboot. It used to assert that the classic bus has no table at all.
- The x86-64 backend, under Rosetta 2: the same tests and the classic goldens pass. No golden changed.

## Conditions and limits

- Apple M2 Pro, macOS 27.3, rustc 1.100.1, release profile. The machine was in use: load averages of 6 to
  20 for the pairs and 14 to 22 for `mem-cost.txt`, recorded per run. Host instructions and cycles come from `time -l`.
- No x86-64 timing: Rosetta is not a measurement host, and no x86-64 machine was used. The helper calls
  it removes there are the same ones.
- PSRAM, registers and RTC SLOW still go through helpers (their cost is in the table above). No whole
  program with its heap in PSRAM was timed.
- http is idle most of the time: its user CPU is small, so its percentage is coarse.
- Home-directory paths were removed from the scripts and the hash list. No measured value was changed.
