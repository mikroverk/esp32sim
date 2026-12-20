# EX278: victim slots for the decoded-block table

## Question

A dual-core classic ESP32 application, run under a host test runner that drives the emulator in
short slices, decoded one block for every ~1,250 guest instructions: 1.33 million builds on both
cores (1.13 million on core 0) for 1.67 billion instructions in a 108-second test, close to the
runner's 1.1 million slices. The x86-64 JIT of
[mikroverk/esp32sim#502](https://github.com/mikroverk/esp32sim/pull/502), at a revision that
compiled every block as it was decoded (`292c6c0a`), was active but saved no CPU time. Why are
blocks decoded again, and is it a cache bug?

## Workload and inputs

- Firmware: a private ESP-IDF v5.3.6 application, classic ESP32 (ECO3), both cores, 4 MB PSRAM
  (`CONFIG_SPIRAM_USE_MALLOC`), Bluedroid over VHCI with `CONFIG_BT_ALLOCATION_FROM_SPIRAM_FIRST`,
  PPP over a UART modem, an SD card over SPI. Image SHA-256: app ELF
  `91919695c8935786fd79ed9d2b6fa6062cc37ca6d04db07594b2ce2045445870`, app binary
  `b416a868776c30cb2688b69d4d1d83758830c161c7ca097fa1c839931c7a331b`, bootloader
  `4a577b6432e22ca433eff0a72449c7a573f399ccb3c5b820fb4a9aaf0c8c9ffc`, partition table
  `1f632ac4a2b1dfb07eb10d1dca61cc63b73e6566a6a07cfadecbaa4fa4d6d9c8`, otadata
  `7d2c7ac4888bfd75cd5f56e8d61f69595121183afc81556c876732fd3782c62f`; ROM
  `esp32_rev300_rom.elf` (esp-rom-elfs 20260528)
  `920b70635440517866aab2230964a570d2cf2b676658d93c52fbac108c1cca31`.
- Runner: a host test runner, built against each esp32sim tree below, that runs the machine
  through `Machine::run` with `max_cycles` set to the end of each slice. A slice ends at the next
  paced UART byte or the next peer event, so the guest's modem traffic sets the slice rate. The
  runner plays the modem, the Bluetooth peer and the SD card, and prints the user CPU of its
  process and the slice, instruction and end-time counts when the test ends.
- Three tests of the application's suite: a drive (108 board seconds), a power-on boot with no car
  that sleeps after three minutes (2192 board seconds) and delayed MQTT PUBACKs (108 board seconds).
- Host: a 2-core (4-thread) x86-64 Linux host, i5-7200U, Linux 7.0, rustc 1.100.0, nothing else
  running; one run at a time.
- Trees: main `09d66784`; main with this change; #502 at `292c6c0a` (compiles each block as it
  is decoded) and at `f4577eff` (compiles a block at its 32nd run, EX277's threshold); each of
  those with this change. On `f4577eff` the change needs one adaptation, below. "This change"
  under the runner is `block.rs` as in `25f5850a`, except that `VICTIMS` was 4,096 on wasm32
  (the native code is identical); on `f4577eff` it is `25f5850a`'s `block.rs` merged in, plus
  [on-502.patch](on-502.patch). Every run, with its builds and compiled-block counts, is in
  [results.txt](results.txt). Every tree measured under the
  runner carried the same `Drop` on `BlockCache` that prints each core's builds
  ([builds-counter.rs](builds-counter.rs), not committed to the source).

## Attribution

A diagnostic build ([build-reasons.patch](build-reasons.patch), on main `09d66784`, enabled by
`ESP32SIM_BLOCK_STATS=1`) classified each `decode_block` by what the slot at
`BlockCache::index(pc)` held before it. Drive test, under the runner:

| reason | core 0 | core 1 |
|---|---:|---:|
| first build of this PC | 37,590 | 21,272 |
| slot emptied by a flush (4 and 1 flushes: Bluetooth hook installation, arena full) | 34,985 | 0 |
| flush inside this build | 2 | 0 |
| **slot held another PC (conflict)** | **1,061,529** | **176,880** |
| page version changed, same instructions | 32 | 30 |
| page version changed, instructions changed | 0 | 0 |
| rebuilt while valid | 0 | 0 |
| **total builds** | **1,134,138** | **198,182** |
| distinct block heads | 40,996 | 22,884 |

The top conflicts are pairs that evict each other on every pass, an IRAM FreeRTOS function and a
flash lwIP function: `vTaskSwitchContext+0x106` / `sys_arch_protect+0x12` (82,292 builds each),
`xTaskGetTickCount` / `sys_mutex_lock` (46,403), an IRAM function at `0x400852c8` /
`memp_malloc+0x1c` (40,461), `vTaskSwitchContext+0xa5` / `sys_now` (40,269),
`prvCopyDataFromQueue` / `pppos_input+0x155` (25,147), `prvCopyDataToQueue` / `pppos_input+0xd4`
(13,952), and ROM code at `0x400014d5` / an application function. The index
`((pc >> 1) ^ (pc >> 16)) & (ENTRIES - 1)` XORs bits 16–23 into the index's low bits, so
`0x4009_xxxx` and `0x4015_xxxx` overlay with a shift of a few dozen bytes. The PPP input path
runs once per UART byte, and the runner ends a slice at every paced byte; that is why builds track
slices. The slices do not cause the builds: with this change the slice count is unchanged and
the builds fall 24-fold.

Other candidate causes, as measured: page-version invalidation, 62 builds on both cores (one IRAM
page, `0x4009_b200`, holding `xt_ints_on`/`xt_ints_off`; the instructions were unchanged); the
flushes, 5 on both cores and 34,985 builds of emptied slots; a lookup keyed on per-slice state,
none (an entry is keyed on PC and page versions only); blocks cut at a slice end, none rebuilt
(they resume through `BlockCache::resume`).

A multiplicative hash in place of `index` ([index-hash-variant.patch](index-hash-variant.patch),
on top of the diagnostic build, `ESP32SIM_BLOCK_HASH=1`) made it worse: 1,822,152 builds on
core 0. A few thousand hot heads in 131,072 direct-mapped slots always contain colliding pairs;
the structure of the hash only chooses which.

The CLI alone (same flash image, `--psram-mb 4`, 108 s, no peers) does not show it: 3,714 builds
for 3,678 heads, because without the modem, card and Bluetooth peer the application takes another
path.

## Change

`decode_block` moves a valid entry of another head out of the slot it is about to overwrite into
one of `VICTIMS` = 16,384 extra slots (512 KB per core) chosen by a multiplicative hash;
`find_block` probes that slot, out of line, after the direct-mapped one misses. The entry keeps
its arena range and code, and `valid` checks its page versions as before. A flush clears 147,456
entries instead of 131,072. The WASM build has no victim slots (`VICTIMS` = 0) and is unchanged:
its speed was not measured.

Rejected: a larger `ENTRIES` ([EX003](../../experiments.md#ex003) and
[EX045](../../experiments.md#ex045) measured capacity on workloads without counted conflict
rebuilds; a colliding hot pair stays one under any direct-mapped size the memory allows); a
different hash alone (measured worse); a 2-way set with promotion on hit, which moves entries
that `resume` names by index.

[EX020](../../experiments.md#ex020) answered the same symptom, rebuilds that each cost a
recompile, on the WASM side: compiled code is kept across decoder generations and found again by
instruction match. Here the decoded entry itself survives a slot conflict, on native only. That is
also part of why WASM can keep the direct-mapped table: there EX020 already absorbs the
recompiles, and only the decodes remain.

A first version inlined the victim probe into `find_block`; it cost
0.9 % without the JIT on the drive test (62.13 → 62.67 s, medians of three), and `#[cold]
#[inline(never)]` turned that into a gain (62.33 → 61.34 s, three alternating runs).

## With #502

#502 at `f4577eff` keeps a run count per entry, `runs: Vec<u16>`, sized `ENTRIES`, and `warm()`
indexes it with the entry index `find_block` returns. Merged with this change, which returns
victim indices past `ENTRIES`, the first run of an uncompiled block in a victim slot indexes past
the end: `index out of bounds: the len is 131072 but the index is 131938` in
`blocks_sharing_a_slot_are_decoded_once` with `XTENSA_JIT_HOT=2`, and by default on x86-64, where
the threshold is 32. Git merges `block.rs` without a conflict. The adaptation sizes `runs` to
`ENTRIES + VICTIMS` and moves a block's run count with it into its victim slot
([on-502.patch](on-502.patch), on the merge of this change into `f4577eff`); a test,
`a_displaced_block_is_compiled_after_its_runs`, fails without either part (a panic, or one block
compiled instead of two). The patch also sets `set_jit_hot(0)` in
`blocks_sharing_a_slot_are_decoded_once`, whose check that both heads run natively needs blocks
compiled as they are decoded; at x86-64's threshold of 32 it fails without it. With the patch,
`xtensa-lx7`, `esp32` and the CLI tests pass (730, with the default threshold and with
`XTENSA_JIT_HOT=2`), and Clippy is clean.

#502 merged as `6f4faebf`, and this change was then rebased on main and the adaptation folded into
it; `on-502.patch` stays as the record of what was measured on `f4577eff`. One hunk changed: #502's
final head added `let runs = if LAZY { runs } else { 0 };` to `set_jit_hot`, above the line the
patch's second hunk edits, so that hunk no longer applied; the edit itself is the same (`ENTRIES`
to `ENTRIES + VICTIMS` in the size of `runs`). The other hunks applied at offsets. Since `LAZY`
is false where the backend compiles as it decodes (AArch64), the run counts, and with them
`a_displaced_block_is_compiled_after_its_runs`, are exercised only on x86-64.

Under the runner, `f4577eff` against `f4577eff` + this change + the adaptation, medians of three
runs alternating with main:

| test | main | #502 at `f4577eff` | #502 + change |
|---|---:|---:|---:|
| drive | 61.95 [61.91–61.98] | 58.90 [58.71–58.97] (−4.9 %) | 58.13 [57.95–58.25] (−6.2 %; −1.3 % against #502) |
| sleep | 71.76 [71.65–71.81] | 68.25 [67.48–68.98] (−4.9 %) | 66.31 [66.12–66.66] (−7.6 %; −2.8 %) |
| PUBACKs | 66.03 [65.97–66.76] | 62.84 [62.75–63.63] (−4.8 %) | 61.56 [61.18–61.67] (−6.8 %; −2.0 %) |

Compiled blocks on core 0 fall from 98,533 to 17,674 (drive), 83,111 to 15,275 (sleep) and
107,536 to 17,810 (PUBACKs); builds fall as on main. #502's threshold already keeps a pair that
evicts itself every pass from being compiled each time, so on its current head this change adds
1–3 %, not the 8–11 % it adds to `292c6c0a` below. In each row of three the end time, instruction
and slice counts and console hash are identical.

## Results

Under the runner, medians of three runs alternating main, change, #502 at `292c6c0a`, and that +
change (this revision compiled every block as it was decoded, so each rebuild was also a
compile); the runner's user CPU seconds, ranges in brackets:

| test | main | main + change | #502 at `292c6c0a` | `292c6c0a` + change |
|---|---:|---:|---:|---:|
| drive | 62.23 [62.14–62.27] | 61.00 [61.00–61.16] (−2.0 %) | 62.37 [62.17–62.47] | 55.93 [55.75–55.94] (−10.3 %) |
| sleep | 71.81 [71.79–72.12] | 71.17 [70.57–71.73] (−0.9 %) | 70.13 [70.01–70.60] | 64.23 [64.15–64.79] (−8.4 %) |
| PUBACKs | 66.11 [66.08–66.31] | 65.44 [65.23–65.64] (−1.0 %) | 66.29 [66.09–66.49] | 59.34 [59.26–59.38] (−10.5 %) |

With three runs, the sleep test's −0.9 % is at the edge of the noise (the ranges miss each other
by 0.06 s). Builds (core 0 / core 1): drive 1,134,138 / 198,182 → 46,961 / 22,946; sleep
997,748 / 116,546 → 40,714 / 23,331; PUBACKs 1,204,260 / 218,129 → 47,039 / 22,642 (JIT trees
alike). In every pair the runner's end time, instruction count and slice count are identical
across all runs, and the console (the log without the end line and the runner's path lines)
hashes the same.

Exactness, the CLI on an AArch64 Mac (where the JIT is active), main against the change, with and
without `--no-jit`: the classic hello golden for 25 s and the same application flash image for
108 s give identical stdout and identical `[emu] stop` instruction, cycle, exception and interrupt
counts and per-core interrupt tables.

Other workloads, the CLI on the x86-64 host (no JIT on x86-64 main; rustc 1.100.1), main
`09d66784` against the change at `6a7fda2e` (its `block.rs` differs from `25f5850a`'s only in one
doc comment and the form of the `VICTIMS != 0` guard in `find_block`), five alternating pairs, load average about 1.0, identical instruction counts and
console hashes, median user seconds [range]:

| workload | main | change |
|---|---:|---:|
| classic hello, 25 s | 0.51 [0.50–0.51] | 0.50 [0.50–0.51] |
| S3 hello, 3000 s | 91.08 [90.66–91.22] | 89.41 [89.17–89.63] (−1.8 %) |
| pocket-tank, 30 s | 238.33 [237.31–238.91] | 229.53 [227.71–230.42] (−3.7 %) |

These CLI gains are not explained by fewer builds. The CLI's `[emu] blocks` line (core 0 /
core 1, main → change): classic hello 14,225 / 2,203 → 14,136 / 2,201; S3 hello 1,407,020 /
187,653 → 1,369,014 / 186,836; pocket-tank 26,284 / 3,282 → 14,360 / 3,247. Twelve thousand fewer
decodes in 230 s cannot save 9 s, so the difference is most likely code layout of `find_block`
and its callers; it is not attributed here and may not hold on another host or compiler.

The AArch64 JIT path was timed only under load from other work (load average 5–10): S3 hello and
pocket-tank kept identical instructions and console, and their CPU spread was wider than any
difference, so no speed claim is made for it.

## Limits

- One application, which is private: the runner workload cannot be reproduced by others. The
  public evidence is the unit test `blocks_sharing_a_slot_are_decoded_once`, the CLI comparisons
  and the S3 timings above; the gain depends on hot heads colliding, which other firmware may not
  have.
- Three runs per configuration under the runner, on a 2-core host.
- No WASM or browser measurement; the WASM build keeps the direct-mapped table.
- The RISC-V core (`riscv-rv32/src/block.rs`, `(pc >> 1) & (ENTRIES - 1)`) has the same
  direct-mapped shape and is not changed or measured here.
- What remains per slice (about 50 µs of host CPU per slice with the JIT) is not attributed here.
