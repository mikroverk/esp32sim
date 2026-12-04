# Realtime workloads: busy-poll and delay() on the classic ESP32 and S3 — December 4, 2026

The browser bench item of [#302](https://github.com/mikroverk/esp32sim/issues/302): emulated over wall
time per chip in Chrome for hello, a busy-polling Arduino sketch and the same sketch with `delay()`.
This round adds the workloads and measures them; the measurement changed no emulator code. Catalog row:
[EX272](../../experiments.md#ex272). The [review follow-up](#review-follow-up) below corrects three
statements (provenance, PSRAM of the native S3 runs, poll length) and keeps the measured data.

## Inputs

- Emulator: a checkout of upstream main `bb830068` with this branch's harness changes uncommitted
  (`battery.mjs`, `workloads.json` and the harness README modified; `run-realtime.py` and the sketch
  untracked). The harness then recorded only `bb830068`. Its build record hashed 674 Rust, TOML,
  lock and JavaScript files; all equal `bb830068` except `tools/browser-benchmark/battery.mjs`,
  which the WASM does not contain. So the timed WASM is built from `bb830068`'s sources.
- Sketch: [examples/arduino-busy-poll](../../../examples/arduino-busy-poll/README.md), PlatformIO Core
  6.1.18, pioarduino 55.03.34, Arduino-ESP32 3.3.4, ESP-IDF v5.5.1-710-g8410210c9a (the app descriptor's
  version), Xtensa GCC from that platform. Boards `esp32dev` (classic, 4 MB, no PSRAM) and
  `esp32-s3-devkitc-1` (S3, 8 MB, no PSRAM); both run `loop()` on core 1 with a 1 kHz FreeRTOS tick
  (`CONFIG_FREERTOS_HZ=1000`). esp_timer runs on TIMG0's LAC timer on the classic
  (`CONFIG_ESP_TIMER_IMPL_TG0_LAC`) and on SYSTIMER on the S3 (`CONFIG_ESP_TIMER_IMPL_SYSTIMER`), per the
  libraries' `sdkconfig`. Two clean builds from different directories are byte-identical; image hashes
  are in [SHA256SUMS](../../../examples/arduino-busy-poll/SHA256SUMS) and `browser-summary.json`.
- Hello: the committed `classic-hello_*` and `hello_*` images (IDF hello_world), 8 guest seconds, before
  the example restarts.
- ROMs: `tools/fetch-demo-assets.sh --no-linux` (`esp32_rev300_rom.elf`, `esp32s3_rev0_rom.elf`); the
  measured files match the SHA-256 pinned in `tools/fetch-rom-elfs.sh` (`920b7063…`, `c0ce0f33…`).

## Browser: Chrome 158.0.8127.108 headless, V8 15.8.62.84

```sh
pio run -d examples/arduino-busy-poll
python3 tools/browser-benchmark/run-realtime.py target/realtime-302 --rounds 5 --max-load 10
```

WASM built by the harness with the production policy (inline threshold 2000, debug 0, strip debuginfo),
rustc 1.100.1, artifact `914bc5cd…`. Five rounds, the six workloads in turn each round, a fresh
headless Chrome process per run. Every run passed its console check with zero JIT failures; within a
workload all five runs retired the same instructions and printed the same console (hashes in
`browser-summary.json`, with the measured harness files' hashes; `expectedInstructions` was null then,
and the committed `workloads.json` pins the totals below).

| Workload | Guest s | Instructions | Wall median s [min–max], stdev | Realtime median [min–max] |
| --- | ---: | ---: | --- | --- |
| hello-esp32 | 8 | 6,541,650 | 0.336 [0.313–0.417], 0.045 | 23.8× [19.2–25.6] |
| busy-poll-esp32 | 20 | 4,823,762,982 | 54.090 [50.890–58.375], 3.176 | **0.370×** [0.343–0.393] |
| delay-esp32 | 20 | 55,664,891 | 1.704 [1.551–1.804], 0.111 | 11.7× [11.1–12.9] |
| hello-s3 | 8 | 5,674,938 | 0.370 [0.304–0.462], 0.065 | 21.6× [17.3–26.4] |
| busy-poll-s3 | 20 | 4,833,647,442 | 35.246 [32.584–36.670], 1.780 | **0.567×** [0.545–0.614] |
| delay-s3 | 20 | 58,114,511 | 1.201 [1.063–1.260], 0.073 | 16.7× [15.9–18.8] |

Busy-poll throughput in Chrome: 89 M guest instructions per wall second on the classic, 137 M on the S3.
The milestone's ≥1.0× means retiring a guest second's instructions in a wall second: about 241 M on
either chip (instructions over guest seconds, which are the emulator's modeled cycles at 240 MHz, not
silicon time), 2.7× and 1.76× the measured rates.

`browser-summary.json` (schema `realtime-302-v1`) is a hand-reduced copy of the harness summary: local
paths removed. Per run, `wallWindowSamples`, `load1Median` and `allProcessCpuPercentMedian` come from a
separate 10 s sampler, not from `run-realtime.py`. The workloads ran in the table's order in every
round. The JIT instruction counter read 0 on the classic (the export read only the S3), so the classic
runs have no JIT instruction count.

## Native CLI reference

`native-summary.json`: the same images and guest seconds on `target/release/esp32sim` (upstream
`bb830068`), three interleaved rounds. The S3 runs used the CLI's default 2 MB PSRAM; the devkit and the
browser workloads have none. With `--psram-mb 0` both S3 images retire the same instructions and give the
same census ([review-native.txt](review-native.txt)); the wall times were not repeated. Instruction totals differ slightly from the browser's because
the native scheduling quantum is 64, not 256.

| Workload | Instructions | Wall median s [min–max] | Realtime median |
| --- | ---: | --- | ---: |
| busy-poll-esp32 | 4,824,191,897 | 33.110 [31.475–36.528] | 0.604× |
| busy-poll-s3 | 4,833,638,335 | 27.104 [25.824–29.730] | 0.738× |
| delay-esp32 | 55,668,042 | 0.901 [0.829–0.926] | 22.2× |
| delay-s3 | 58,104,077 | 0.590 [0.548–0.597] | 33.9× |

The hello runs take 0.1–0.4 s natively, so process start dominates them.

## Where the instructions go (deterministic)

`census-*.txt`: `--profile-blocks` over 5 guest seconds, native (S3 commands in
[review-native.txt](review-native.txt)). `polls.txt`: the poll rate of the `-DWORKLOAD_COUNT_POLLS`
diagnostic build, not of the benchmark images.

- **busy-poll**: core 1 retires 237.7 M (classic) and 239.6 M (S3) instructions per guest second,
  99.0% and 99.8% of the 240 M modeled cycles; core 0 sleeps in `waiti`. 98.7% (classic) and 98.8% (S3)
  of the instructions are in the poll's functions: `loopTask` → `loop` → `millis` →
  `esp_timer_get_time`, 120 instructions per poll on the classic and 118 on the S3 in the benchmark
  images, 1.97 M and 2.02 M polls per guest second ([review-native.txt](review-native.txt)). First
  published as 127 and 122: those divided by the poll rate of the poll-counting build, whose counter
  adds instructions to each poll.
  `__udivdi3` (the 64-bit `/ 1000` in Arduino's `millis()`) is 33.7% (classic) and 36.9% (S3); the
  counter read is 33.8% (`esp_timer_impl_get_counter_reg`, classic) and 22.6%
  (`systimer_hal_get_counter_value`, S3); `esp_timer_impl_get_time` 4.9% / 7.5%, `systimer_ticks_to_us`
  4.2% (S3); `loopTask`, `loop`, `serialEventRun` and `millis` about 6.6% each.
- **delay()**: about 2.8 M (classic) and 2.9 M (S3) instructions per guest second, mostly the 1 kHz tick
  interrupt on both cores (`vTaskSwitchContext`, critical sections, context save); about 1,400
  instructions per tick and core. Both cores sleep in `waiti` between ticks.

## Conditions and limits

- One machine: Apple M3 Pro, 11 cores (5 performance, 6 efficiency), macOS 26.7.3, AC power.
- Shared host. Each capture waited until the 1-minute load average was below 10; the load before
  captures was 8.0–10.0 (median 9.7), and a 10 s sampler put all processes together at 5.9–9.9 cores
  (median 7.9) during the captures, the benchmark's own 1–2 included. The idle baseline of 6–8 came
  from unrelated processes (names omitted). Per-run load is in `browser-summary.json`.
- Busy-poll wall time varied by a standard deviation of 5–6% of the median; the sub-second hello and
  delay runs by up to 25% from it, since a short run is more exposed to scheduling noise.
- No A/A control and no confidence interval; one browser. Firefox, Safari, a rendered page
  (`battery.html` does not draw) and the M1 were not measured.
- The gate waited without a bound, and no load was sampled by the harness during a capture (only
  before and after, plus the external sampler above).
- Before this campaign, a campaign gated at load 6 was stopped after two captures (hello-esp32
  20.1×, busy-poll-esp32 0.397×), and attempts while the load average was above 100 were stopped
  before any capture. Those two captures ran under a different gate and load; no comparison with this
  campaign is claimed.
- The native reference is a separate campaign (three rounds, run after the browser one). The tables
  compare chips within each campaign; browser against native numbers are not a controlled comparison.

## What this says about #302

- `delay()` and hello are already 11–25× faster than real time on both chips: the idle path (`waiti`
  skip between 1 kHz ticks) is not the problem.
- busy-poll is 0.37× (classic) and 0.57× (S3) in Chrome. The loop never sleeps, so the emulator must
  retire 240 M instructions per second of guest time. Per-step overhead work would need 2.7× on the
  classic. The roadmap's exact clock-poll time-skip is the item that targets this workload: about
  99% of its instructions are in iterations of the poll.
- [EX151](../../experiments.md#ex151)'s census looks for blocks whose register state recurs. This loop's
  registers change on every iteration because the counter value does, so that detector is not the
  right census here; the skip has to reason about the clock read and the comparison, as #302 says.
  [EX007](../../experiments.md#ex007) rejected pattern-based skipping of firmware polls; any proposal
  must stay exact.
- The classic is slower than the S3 per instruction in both Chrome (89 vs 137 M/s) and natively
  (145 vs 178 M/s), with nearly equal instruction totals. The classic spends 406 M instructions per
  5 guest seconds in the LAC counter read against 274 M for the S3's SYSTIMER read. Why the classic costs
  more per instruction (MMIO accesses per poll, or something else) was not measured; a
  `capture-cpu.mjs` profile of busy-poll-esp32 is the next measurement.

## Review follow-up

A review of the PR at `a085839c` raised five findings; each is confirmed in part or in full. The fixes are
in the harness, plus one metric export in the WASM ABI. The measured data above stay as they were taken:
on a shared host, with the provenance stated under Inputs.

| Finding | Disposition |
| --- | --- |
| 1. Provenance: results labelled with HEAD; production sections and diagnostic exports not checked | **Confirmed.** The campaign recorded `bb830068` for a dirty tree (corrected under Inputs). `run-pairs.py` now records whether the tree had uncommitted or untracked changes and which, and the commit the WASM is known to come from: a clean build, or a supplied artifact whose matching build record says it was built clean; otherwise none. `run-realtime.py` runs `check-wasm-sections.mjs --timing` (no DWARF, name section kept, no diagnostic export). The battery treated only `esp32sim_profile_report` and `esp32sim_test_block_jit` as diagnostic, so a `cpu-profile` build (`esp32sim_kernel_census`) passed as production; any `esp32sim_profile_report`, `esp32sim_kernel_census` or `esp32sim_test_*` export now marks a capture instrumented. |
| 2. Inputs and correctness checks; pins and candidate gates | **Confirmed.** The harness hashed its inputs but did not tie them to a pin, and the checks counted lines only (`min`). Inputs are now identified before timing (ROMs against `tools/fetch-rom-elfs.sh`, hello images against the committed files, sketch images against `SHA256SUMS`) and a mismatch stops a pinned campaign. Checks take `max` and `sequence`: exactly one start (or `Hello world!`) line, ticks 1..19 with 999–1001 ms (busy-poll) or 1000–1001 ms (`delay()`) steps, countdown 10..3. Each workload pins its console SHA-256 beside its instruction total. Pins hold by default. `--candidate` accepts a changed instruction total when the console is byte-identical and every run of a workload agrees: the gate an exact time-skip has to pass. No time-skip is implemented. All 30 retained captures pass the new checks and match the console pins. |
| 3. Modeled cycle reference, classic JIT metric, board/clock metadata | **Confirmed.** "Retires an instruction every cycle" is corrected to 99.0% and 99.8% of the modeled cycles. The ≥1.0× reference is labelled as the modeled rate. `esp32sim_block_jit_insns` read only the S3's cores and reported 0 on the classic; it now reads both Xtensa chips (unit test; `wasm-test.mjs` fails an S3 or classic manifest whose JIT compiled blocks while the counter stayed 0). Captures and summaries keep board, flash, PSRAM, clock and the JIT instruction count, and a run whose board or memory differs from its definition is refused. |
| 4. Load gate, in-run load, order, browser consistency; rerun | **Confirmed.** `--max-load` accepted any number and waited without a bound; the order was the same in every round; browser and V8 were compared per workload only. Now `--max-load` must be positive and waits at most `--max-wait` seconds (default 900), and the load is sampled during each capture. The order rotates one place per round (the default 6 rounds put each workload in each position once), and browser, V8 and WASM must stay the same across the campaign. The December 4 data stay as shared-host evidence. Not rerun for an uncontended baseline: during the follow-up the 1-minute load was 5.4 to 28 on 11 cores, so no rerun would support that claim. |
| 5. Receipt schema and provenance, native S3 PSRAM, poll length, fixture reproduction | **Confirmed.** `browser-summary.json` is a hand-reduced copy of the harness summary (stated above); new campaigns write `receipt.json`, the summary without local paths (schema `run-realtime-v2`). The native S3 runs used 2 MB PSRAM; with `--psram-mb 0` the totals and census are identical ([review-native.txt](review-native.txt)). The example's run command now passes `--psram-mb 0`. The poll length is 120 (classic) and 118 (S3) instructions in the benchmark images, not 127 and 122. Fixture: a fresh clone of `a085839c` rebuilt all 12 images and matched `SHA256SUMS` (`pio run -d examples/arduino-busy-poll`, then `shasum -a 256 -c SHA256SUMS`: 15 OK). Only macOS arm64 with PlatformIO's darwin-arm64 toolchains was tried. |

### Functional check of the changed harness

`python3 tools/browser-benchmark/run-realtime.py <out> --rounds 1` at `856d7ae0` on a clean tree, Chrome
158.0.8127.108, V8 15.8.62.84: [review-smoke-receipt.json](review-smoke-receipt.json). It records
`treeDirty: false`, `wasmOrigin: built` and `wasmCommit` `856d7ae0`; the timing-artifact check (4,985,073
bytes, no DWARF, name section kept, no diagnostic export); each input identified against its pin. All
six workloads matched their instruction and console pins, the same totals as the December 4 campaign.
The classic's JIT instruction counter now reads 1,005,768 (hello), 1,726,167,589 (busy-poll) and
12,812,145 (`delay()`). One round on a loaded host (1-minute load 5.4 to 8.4 during the captures, 11
cores): its ratios (busy-poll 0.409× classic, 0.638× S3) check that the harness runs, not the timing.

### Acceptance check: an instrumented `--wasm` from a dirty revision

From a clean checkout B, `run-realtime.py --wasm` with an instrumented WASM built at a dirty revision
A must stop with a nonzero exit and no summary that attributes production timing to B. A: `a085839c`
with an uncommitted edit to `wasm/src/lib.rs`, built with `--features cpu-profile` under
`tools/wasm-rustflags.sh` (export `esp32sim_kernel_census`), passed bare and with a build record
beside it that names A, `treeDirty: true` and `cpu-profile`.

- B = `1518e410`: both exited 1 with no `summary.json` or `receipt.json`, but through an uncaught
  `CalledProcessError` after all six arms were prepared, their `build.json` naming `1518e410`,
  `treeDirty: false` and `wasmCommit: null`; with the record, a `ValueError` after the first arm. The
  check came after the ROM and image lookup, so without those inputs it never ran.
- B = `027aed35`, which checks a supplied WASM and its matching build record right after the
  arguments: both exit 1 with `not a timing artifact: Timing WASM carries diagnostic exports:
  esp32sim_kernel_census`, print nothing and create no output directory.

`test_run_realtime.SuppliedWasmTests` repeats the case without ROMs, images or Chrome: a clean git
checkout of the harness, a dirty revision with a run-pairs build record, a census-exporting module
with and without that record, and a record that names `cpu-profile`. On `1518e410`'s harness it fails
(exit 2 on a missing input, output directory created). The December 4 timings stay shared-host
evidence; nothing here re-measures them.
