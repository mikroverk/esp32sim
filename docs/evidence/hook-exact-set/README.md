# EX279: the machine tests a bloom hit against the exact hook pcs

[EX279](../../experiments.md#ex279). Base: main `150539ed`. Measured code: `f2e5b0fd`.

## The change

At every block start (`Machine::step_blocks`) and every single step (`step_core`), the machine
tests the pc against a 64-bit bloom (`pc_bit(pc) = 1 << ((pc >> 2) & 63)`) of the stub, probe and
chip-hook pcs, and on a bloom hit looks the pc up in `fn_probes`, then the chip's hook map
(`Soc::function_hook`: `ble::intercept`, a `HashMap<u32, Hook>` with std's SipHash on every chip),
then `stubs`. With `--ble` the chips install 9 to 11 hook pcs, which set 8 to 11 of the 64 bits.
Hot guest code lands in those buckets, so 36-87% of block starts passed the bloom, and nearly every
one hashed the pc with SipHash to find no hook (the census below).

The machine now keeps every pc in `stubs`, `fn_probes` and `Soc::function_hooks` in one sorted
`Vec<u32>`, `hook_pcs`, rebuilt with the blooms at the start of each run (`rebuild_hooks`, which
the four places that rebuilt the blooms now call: `run_unmodeled`, `run_until_cycle`,
`run_approximate_jit_frontiers`, `run_modeled`). A pc that passes the bloom reaches the maps only
if a binary search finds it in `hook_pcs`. On a hit nothing changes: the probe prints, the chip's
hook is asked, then the stub runs, in that order, on both paths. The single-step path used to
test the probe bloom and the stub bloom separately; it now makes the block path's test, so at a
probe's pc it also asks `function_hook`, which answers false at any pc that is not a hook (the
`Soc::function_hook` contract, now written down). The cores' block boundaries still use the 64-bit
bloom (`set_boundaries`), unchanged.

Hook addresses come from the guest ELF the user passes with `--ble`, stubs from `--stub` and
probes from `--trace-fn`: none of them is input the guest controls at run time, so SipHash's
protection against chosen keys bought nothing here.

## Census: block starts, bloom passes, exact hits

Counters added to `step_blocks` (`census-main.patch` on main for the hook counts and bloom bits,
`census-wide.patch` on the branch for the rest; the counted quantities do not depend on the
change). ESP-IDF v5.5.4's `gatt_server`, unchanged, with `--ble`; "flood" adds `flood.txt`: the
virtual peer connects at 0.5 s and, from 1.0 s, sends a 20-byte ATT Write Command to the
characteristic at 0x002a every 10 ms, which the guest logs. 60 emulated seconds.

| Chip, workload | Hook pcs | Bloom bits set | Block starts | Bloom passes | Share | Exact hits | False positives |
| --- | --- | --- | --- | --- | --- | --- | --- |
| classic, idle | 11 | 11 | 17,023,824 | 7,860,868 | 46.2% | 6,106 | 99.92% |
| S3, idle | 11 | 10 | 15,469,219 | 5,563,441 | 36.0% | 6,120 | 99.89% |
| C6, idle | 9 | 9 | 4,001,183 | 3,193,172 | 79.8% | 6,059 | 99.81% |
| classic, flood | 11 | 11 | 190,238,651 | 79,372,486 | 41.7% | 29,717 | 99.96% |
| S3, flood | 11 | 10 | 237,436,289 | 95,810,186 | 40.4% | 29,731 | 99.97% |
| C6, flood | 9 | 9 | 88,773,472 | 77,352,188 | 87.1% | 17,864 | 99.98% |

In the main census runs every exact hit was a hook that ran (`function_hook` returned true); no
stubs or probes were set and no single steps were taken (no observers). The classic and S3 guests
sleep in `waiti` most of the time, which starts no blocks (the classic's idle skip,
[EX274](../../experiments.md#ex274), jumps it); the C6's idle task does not sleep (every cycle
retires an instruction), and its JIT chains blocks, so its block starts are few but most pass.
`census.txt` has the raw lines.

### A wider bloom instead

`census-wide.patch` also counts how many block starts would pass a bloom of 256, 1024 or 4096
bits indexed by `(pc >> 1)` (the C6's compressed instructions are 2-byte aligned):

| Chip, workload | 64 bits (today) | 256 bits | 1024 bits | 4096 bits |
| --- | --- | --- | --- | --- |
| classic, idle | 46.2% | 11.7% | 2.90% | 0.29% |
| S3, idle | 36.0% | 12.1% | 1.09% | 0.10% |
| C6, idle | 79.8% | 26.4% | 4.05% | 1.12% |
| classic, flood | 41.7% | 10.5% | 2.98% | 0.42% |
| S3, flood | 40.4% | 11.1% | 2.17% | 0.20% |
| C6, flood | 87.1% | 22.3% | 8.26% | 3.48% |

Even at 4096 bits, 59-99% of the passes are false positives (exact hits are 0.013-0.15% of block
starts), so a wider bloom still needs an exact test behind it; with the exact test, it would only
save the binary search on fewer pcs. Not pursued.

## Profile

`samply` 0.13.1 at 4 kHz, `analyze.py` (symbols from `dsymutil` of each build): a sample is in the
hook test when, from the leaf, a frame of the slice binary search, `function_hook`, the BLE
`intercept`, std's `HashMap` or SipHash comes before the first `Machine::step_blocks`/`step_core`
frame with no CPU execution frame between them. Shares are of all
samples of the process (JIT code included). Raw summaries in `profiles.txt`.

| Workload | Emulated s | main | branch |
| --- | --- | --- | --- |
| classic, idle | 600 | 7.47% | 1.99% |
| S3, idle | 600 | 4.88% | 1.21% |
| C6, idle | 120 | 0.31% | 0.14% |
| classic, flood | 120 | 8.48% | 2.01% |
| S3, flood | 120 | 9.30% | 2.37% |
| C6, flood | 120 | 6.13% | 1.45% |

What remains on the branch is mostly the binary search itself and the hits. The C6's idle task
spins in a few JIT-chained blocks, so it reaches the machine rarely and the test never mattered
there; with traffic it did.

## Variants

All exact, all with identical instructions, interrupts, exceptions, console, `[irq]` and `[ble]`
hashes. Five rounds, the order rotated each round (`rounds.sh`), user CPU medians
(`screen-classic.txt`, `screen-c6.txt`):

| Variant | classic, flood, 60 s | C6, flood, 30 s |
| --- | --- | --- |
| main | 6.444 | 4.752 |
| V1: sorted `Vec`, binary search (adopted) | 5.794 (-10.1%) | 4.351 (-8.4%) |
| V2: the same `Vec`, linear `contains` | 6.075 (-5.7%) | 4.338 (-8.7%) |
| V3: no `Vec`; the hook maps keyed with a multiplicative hash instead of SipHash (`variant-v3-pchash.patch`) | 6.021 (-6.6%) | 4.398 (-7.4%) |

V1 was the fastest on the classic chip and within noise of the best on the C6. V3 leaves the map
lookup on every false positive; it would also speed up the hit path, which is rare (the census).

## CPU time

Apple M2 Pro (10 cores), macOS 27.2.1, rustc 1.100.1, `cargo build --release --bins` of main
`150539ed` and of `f2e5b0fd`, built one after the other in the same directory. User CPU seconds,
seven pairs, main first in odd rounds and the branch first in even ones, one process at a time
(`campaign.sh`, `campaign.txt`). The 1-minute load average before a run was 2.09 to 5.86 (median
4.22): the machine was in use.

| Workload | Emulated s | main median | branch median | Change | Branch slower | Median paired difference |
| --- | --- | --- | --- | --- | --- | --- |
| classic `gatt_server --ble`, idle | 300 | 2.314 | 2.120 | -8.4% | 0/7 | -0.188 |
| S3 `gatt_server --ble`, idle | 300 | 3.447 | 3.241 | -6.0% | 0/7 | -0.213 |
| C6 `gatt_server --ble`, idle | 60 | 4.899 | 4.863 | -0.7% | 0/7 | -0.045 |
| classic `gatt_server --ble`, flood | 60 | 6.285 | 5.684 | -9.6% | 0/7 | -0.578 |
| S3 `gatt_server --ble`, flood | 60 | 7.051 | 6.426 | -8.9% | 0/7 | -0.643 |
| C6 `gatt_server --ble`, flood | 30 | 4.539 | 4.173 | -8.1% | 0/7 | -0.340 |
| classic hello | 30 | 0.209 | 0.208 | -0.5% | 2/7 | -0.001 |
| S3 hello | 30 | 0.371 | 0.370 | -0.3% | 2/7 | -0.002 |
| C3 hello | 30 | 4.112 | 4.094 | -0.4% | 0/7 | -0.018 |
| C6 hello | 30 | 2.353 | 2.401 | **+2.0%** | **7/7** | +0.049 |

Guest counts of every pair (identical on main and the branch):

| Workload | Instructions | Exceptions | Interrupts | Console | `[ble]` |
| --- | --- | --- | --- | --- | --- |
| classic, idle, 300 s | 99,535,697 + 37,015,604 | 436,019 | 90,380 | `fe21e5322a77` | `8cd114953fde` |
| S3, idle, 300 s | 103,121,894 + 39,040,508 | 436,630 | 90,404 | `4f9979b25d15` | `373e7c2e5f49` |
| C6, idle, 60 s | 9,600,000,000 | 0 | 12,145 | `344f6cf28f54` | `3a08ccebef2d` |
| classic, flood, 60 s | 446,291,238 + 8,375,202 | 2,000,893 | 36,095 | `e8e4d5c2e67e` | `6da5a3998875` |
| S3, flood, 60 s | 556,106,750 + 9,648,444 | 2,095,926 | 36,121 | `b3259e9ee917` | `5ff28a0f0d0c` |
| C6, flood, 30 s | 4,800,000,000 | 0 | 14,861 | `bb686ec2cf71` | `0710b9f8649b` |
| classic hello, 30 s | 16,634,667 + 4,500,635 | 27,408 | 6,016 | `79376f4b3332` | none |
| S3 hello, 30 s | 11,925,252 + 6,774,203 | 27,223 | 6,030 | `09142b1d52e2` | none |
| C3 hello, 30 s | 4,800,000,000 | 0 | 3,028 | `3b9d8d3eb053` | none |
| C6 hello, 30 s | 4,800,000,000 | 0 | 3,029 | `bd69fbb9ac5c` | none |

The console, `[irq]` table and `[ble]` hashes are SHA-256 prefixes (`run.sh`); the classic and S3
hello demos give the same instruction counts as in [EX274](../../experiments.md#ex274).

### The C6 hello

Without `--ble` the bloom is 0 and the new test is never reached, yet the C6 hello was slower in
7 of 7 pairs, and in 9 of 9 more (`c6-hello-recheck.txt`: 2.344 → 2.384 s, +1.7%). `time -l`
(`cycles.sh`, `c6-hello-layout.txt`, seven rotated rounds): the host retires the same instructions
(4.886×10¹⁰ on both, within 0.01%) in 1.6% more cycles. Two other builds of main-equivalent code
move the same workload the other way: main with an unused `Vec<u32>` field added to `Machine`
-0.84% cycles, and the branch with the exact test moved into an `#[inline(never)]` function
(`variant-v1a-noinline.patch`) -0.95%. So the C6 hello moves by one to two percent with the
layout of the machine's code alone, which this change shifts.

The out-of-line variant (V1a) is neutral on the C6 hello, but costs the BLE workloads what the
call costs (`layout-hellos.txt`, `layout-flood.txt`, five rounds, cycles against main):

| Workload | V1 (adopted) | V1a (`#[inline(never)]`) |
| --- | --- | --- |
| classic hello | -0.60% | +0.02% |
| S3 hello | -0.48% | +1.36% |
| C3 hello | -0.29% | -0.46% |
| C6 hello | +1.63% | -0.78% |
| classic, flood | -9.10% | -6.85% |
| S3, flood | -8.44% | -6.36% |
| C6, flood | -7.32% | -6.83% |

V1 is kept: V1a gives up 2 to 2.5 points on the classic and S3 BLE workloads to move layout noise
from the C6 hello to the S3 hello.

## Correctness

Every pair: identical per-core instruction counts, exception and interrupt counts, console
SHA-256, the `[irq]` table's SHA-256 and the `[ble]` lines' SHA-256 (`campaign.txt`). No golden
was regenerated.

`esp-soc/tests/hook_set.rs`, on a one-core synthetic chip that walks a 4 KiB loop and ends blocks
at bloom pcs as the real cores do, on the block path and the single-step path (an `INSN`
observer), in each of the four run modes (`run`, `run_until_cycle`, approximate JIT timing, its
frontiers):

- `every_hook_stub_and_probe_pc_is_hit_and_bloom_collisions_reach_no_map`: two hooks, a stub and a
  probe; five pcs in their bloom buckets; over two laps `function_hook` is asked at exactly the
  hooked pcs, twice each, the probe and the stub run twice each, and the colliding pcs reach
  nothing;
- `hooks_stubs_and_probes_changed_between_runs_take_effect_at_the_next_run`: the chip's hooks
  replaced (as a second `enable_ble` does), a stub and a probe added and removed, a stub at a
  hook's pc (the hook still answers first).

`esp32/src/ble.rs`, `machine_follows_a_second_enable_restore_flash_patch_and_stubs_between_runs`:
the classic ESP32's VHCI hooks enabled at one address set, then at another; the old entry runs the
guest's code, the new one is hooked, `restore_flash_patch` keeps it hooked, and a stub added and
removed between runs is honoured.

Mutants (`mutate.py`), each applied alone:

| Mutant | `hook_set.rs` | classic `machine_*` tests |
| --- | --- | --- |
| no exact test on the block path | killed | survived (no guest-visible effect) |
| no exact test on the single-step path | killed | survived (no guest-visible effect) |
| set never filled | killed | killed |
| set not cleared before a rebuild | killed | survived (stale pcs only cost a lookup) |
| set without the chip hooks | killed | killed |
| set without the stubs | killed | killed |
| set without the probes | killed | survived (no probe in those tests) |
| no rebuild in `run_unmodeled` | killed | killed |
| no rebuild in `run_until_cycle` | killed | survived (they use `run`) |
| no rebuild in `run_approximate_jit_frontiers` | killed | survived (they use `run`) |

`mutations.txt` has the output.

The classic tests catch what a guest would see; the synthetic chip also sees which pcs reach
`function_hook`, so it catches every mutant. `run_modeled` rebuilds the set too, but modeled
execution refuses stubs and hooks, so only its probes use it; no test covers that call.

## Checks

Run on `f2e5b0fd`, rustc 1.100.1:

- `cargo clippy --workspace --all-targets -- -D warnings`: clean (exit 0);
- `cargo clippy --release --target wasm32-unknown-unknown -p esp32sim-wasm --features jit-tests -- -D warnings`: clean;
- `ESP32SIM_ROM_DIR=web/wasm/fw cargo test --release -p esp-soc -p esp32 -p esp32s3 -p esp32c3 -p esp32c6 -- --include-ignored --skip external_`: 1,591 passed, 0 failed;
- `cargo test --release -p esp32sim --test goldens` with the same flags: 55 passed; no golden regenerated;
- `node tools/check-evidence-privacy.mjs`: pass.

The whole workspace test run and the browser (`tools/wasm-test.mjs`) were left to CI.

## Reproduce

```sh
# inputs: tools/fetch-demo-assets.sh --no-linux (ROMs, hello demos); ESP-IDF v5.5.4 for the rest
docs/evidence/hook-exact-set/build.sh <out>
python3 -I docs/evidence/hook-exact-set/flood.py 600 10 > flood.txt
export ROM_DIR=$PWD/web/wasm/fw
export FW_DIR=$ROM_DIR/public WL_DIR=<out> FLOOD=$PWD/flood.txt
docs/evidence/hook-exact-set/campaign.sh <main bins> <branch bins> 7 > campaign.txt
python3 -I docs/evidence/hook-exact-set/summarize.py campaign.txt
docs/evidence/hook-exact-set/prof.sh <bins> classic-gatt 120 prof.json.gz --script flood.txt
python3 -I docs/evidence/hook-exact-set/analyze.py prof.json.gz <bins>/esp32sim
python3 -I docs/evidence/hook-exact-set/mutate.py .            # and: mutate.py . classic
```

`<main bins>` and `<branch bins>` hold `esp32sim`, `esp32sim-c3` and `esp32sim-c6` from
`cargo build --release --bins` of each tree, built in the same directory one after the other.

Inputs (`inputs.sha256`): the mask ROMs of `tools/fetch-rom-elfs.sh`; the hello demos of
`web/wasm/fw/public`; the `gatt_server` builds (ESP-IDF v5.5.4
`735507283d5b2f9fb363a1901172dbd9e847945d`, toolchains esp-14.2.0_20260121, default sdkconfig of
the example for each target). IDF builds embed their build path, so a rebuild elsewhere gives
other hashes for the `.bin`/`.elf`; the instruction counts and console hashes in `campaign.txt`
pin what ran.

## Limits

- One machine (Apple M2 Pro), in use during the runs (load 2.1 to 5.9).
- The C6 hello is 1.6 to 2.0% slower in host cycles with identical host instructions, a layout
  effect (above); the other hello demos are within ±0.6%.
- The cores' block boundaries still come from the 64-bit bloom, so a block still ends before every
  pc that collides with a hook. Ending blocks only at exact hook pcs needs the cores' block code
  (`xtensa-lx7/src/block.rs` and the JIT, which open pull requests #502 and #503 change, and
  `riscv-rv32/src/block.rs`), so it is left out; its gain is not measured. At most it concerns the
  36-87% of block starts at bloom pcs, some of which are block starts anyway.
- The "busy" workload is BLE traffic: 100 writes a second keep the classic and S3 guests at 3-4%
  of their cycles (446 and 556 million instructions in 60 s at 240 MHz); the C6's idle task spins
  regardless. A guest that computes without sleeping pays the bloom at the rate its hot code hits
  hook buckets, which depends on the image.
- Not measured: the C3 with `--ble` (the same machine path and VHCI code as the S3); many stubs or
  `--trace-fn` probes (the search is logarithmic in their number); pocket-tank (it installs no
  hooks and the S3 core is unchanged); the browser build and x86-64.
- The census and the wider-bloom counts come from instrumented builds (the patches here); the CPU
  table from the unmodified builds.
