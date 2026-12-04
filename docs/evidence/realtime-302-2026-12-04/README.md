# Realtime workloads: busy-poll and delay() on the classic ESP32 and S3 — December 4, 2026

The browser bench item of [#302](https://github.com/mikroverk/esp32sim/issues/302): emulated over wall
time per chip in Chrome for hello, a busy-polling Arduino sketch and the same sketch with `delay()`.
This round adds the workloads and measures them; it changes no emulator code. Catalog row:
[EX272](../../experiments.md#ex272).

## Inputs

- Emulator: upstream main `bb830068`. The branch changes only the browser harness
  (`battery.mjs` takes a board per workload; six `workloads.json` entries; `run-realtime.py`).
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
- ROMs: `tools/fetch-demo-assets.sh --no-linux` (`esp32_rev300_rom.elf`, `esp32s3_rev0_rom.elf`).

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
The milestone's ≥1.0× needs about 241 M on either chip, 2.7× and 1.76× the measured rates.

## Native CLI reference

`native-summary.json`: the same images and guest seconds on `target/release/esp32sim` (upstream
`bb830068`), three interleaved rounds. Instruction totals differ slightly from the browser's because
the native scheduling quantum is 64, not 256.

| Workload | Instructions | Wall median s [min–max] | Realtime median |
| --- | ---: | --- | ---: |
| busy-poll-esp32 | 4,824,191,897 | 33.110 [31.475–36.528] | 0.604× |
| busy-poll-s3 | 4,833,638,335 | 27.104 [25.824–29.730] | 0.738× |
| delay-esp32 | 55,668,042 | 0.901 [0.829–0.926] | 22.2× |
| delay-s3 | 58,104,077 | 0.590 [0.548–0.597] | 33.9× |

The hello runs take 0.1–0.4 s natively, so process start dominates them.

## Where the instructions go (deterministic)

`census-*.txt`: `--profile-blocks` over 5 guest seconds, native. `polls.txt`: the poll rate from the
`-DWORKLOAD_COUNT_POLLS` diagnostic build.

- **busy-poll**: core 1 retires an instruction every cycle (237.7 M/s classic, 239.6 M/s S3); core 0
  sleeps in `waiti`. 98.7% (classic) and 98.8% (S3) of the instructions are in the poll's functions: `loopTask` → `loop` → `millis` →
  `esp_timer_get_time`, 127 instructions per poll on the classic, 122 on the S3.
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
