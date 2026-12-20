# EX280: the machine tests a bloom hit against the exact hook pcs

[EX280](../../experiments.md#ex280). Measured code: `ea17d24e`, the branch merged with main
`724394f2` (base of the CPU table); then `1319437b`, the same code merged with main `493978b5`,
which has #502 (`6f4faebf`): see "On main after #502" below. Earlier revisions and what they taught
are in "Placement of the test" below.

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
if a binary search finds it in `hook_pcs`. On a hit the order is unchanged: the probe prints, the
chip's hook is asked, then the stub runs, on both paths. One difference: the single-step path used
to test the probe bloom and the stub bloom separately; it now makes the block path's test, so at a
probe's pc it also asks `function_hook`, which answers false at any pc that is not a hook (the
`Soc::function_hook` contract, now written down). The modeled path (`step_core_modeled`) already
tested exactly (`stubs.contains_key` or `function_hooks().contains`, to refuse them) and is left
as it was. The cores' block boundaries still use the 64-bit bloom (`set_boundaries`), unchanged.

Related: [EX274](../../experiments.md#ex274) (the classic idle skip; its receipt's images and
counts are reused here) and [EX168](../../experiments.md#ex168) (moving rare paths out of the
dispatch; tried here for the hit body and not kept, below).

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
frame with no CPU execution frame between them. Shares are of all samples of the process (JIT code
included); main is `150539ed` (the hook test is the same code on `724394f2`), the branch is
`ea17d24e`. Raw summaries in `profiles.txt`. The idle runs are 600 emulated seconds on the classic
and S3 and 120 on the C6, which runs every cycle (no `waiti`) and so costs about as much CPU per
emulated second as the others do in ten.

| Workload | Emulated s | main | branch |
| --- | --- | --- | --- |
| classic, idle | 600 | 7.47% | 1.69% |
| S3, idle | 600 | 4.88% | 1.21% |
| C6, idle | 120 | 0.31% | 0.10% |
| classic, flood | 120 | 8.48% | 1.92% |
| S3, flood | 120 | 9.30% | 2.53% |
| C6, flood | 120 | 6.13% | 1.42% |

What remains on the branch is mostly the binary search itself and the hits. The C6's idle task
spins in a few JIT-chained blocks, so it reaches the machine rarely and the test never mattered
there; with traffic it did.

## Variants

All exact, all with identical instructions, interrupts, exceptions, console, `[irq]` and `[ble]`
hashes.

### The exact test

Five rounds on main `150539ed`, the order rotated each round (`rounds.sh`), medians of user CPU
seconds and their change against main (`screen-classic.txt`, `screen-c6.txt`):

| Variant | classic, flood, 60 s | C6, flood, 30 s |
| --- | --- | --- |
| main | 6.444 | 4.752 |
| sorted `Vec`, binary search (adopted) | 5.794 (-10.1%) | 4.351 (-8.4%) |
| the same `Vec`, linear `contains` | 6.075 (-5.7%) | 4.338 (-8.7%) |
| no `Vec`; the hook maps keyed with a multiplicative hash instead of SipHash (`variant-v3-pchash.patch`) | 6.021 (-6.6%) | 4.398 (-7.4%) |

The binary search was the fastest on the classic chip and within noise of the best on the C6. The
hash variant leaves the map lookup on every false positive; it would also speed up the hit path,
which is rare (the census). It would have been safe: hook addresses come from the ELF given with
`--ble`, stubs from `--stub` and probes from `--trace-fn`, none of them chosen by the guest at run
time.

### Placement of the test

Without hooks the bloom is 0 and the new code is never reached, but where it sits moves the code
around it. Medians of host instructions retired and cycles (`time -l`, `cycles.sh`, `cyclesum.py`)
against main, five rotated rounds unless stated.

1. **Hit body inline in both paths** (`f2e5b0fd`, on `150539ed`; `campaign-f2e5b0fd.txt`): the
   C6 hello slower in 7 of 7 pairs (+2.0%) and 9 of 9 more (`c6-hello-recheck.txt`, +1.7%), with
   the same host instructions (4.886×10¹⁰) in 1.6% more cycles (`c6-hello-layout.txt`); main with
   only an unused `Vec<u32>` field moved it -0.84%: layout.
2. **The test alone in an `#[inline(never)]` function** (`variant-v1a-noinline.patch`,
   `layout-*.txt`): the C6 hello -0.78% cycles, but the classic and S3 BLE floods 2 to 2.5 points
   less gain (the call on every bloom pass).
3. **The hit body in a `#[cold] #[inline(never)]` method** (`1eb10c57`, on `150539ed`; `cold-*.txt`,
   `campaign-1eb10c57.txt`): the C6 hello -1.13% cycles and the BLE gains kept, so it was adopted
   first. The receipt then said that the hello demos retire host instructions within 0.3% of main;
   that was wrong: `cold-hellos.txt` itself shows the S3 hello at +1.26% (5/5), and the reviewer
   measured +1.2% (10/10) on the merged tree. The extra instructions grow with emulated time
   (about 3.3 million per emulated second, some seven per idle round) and come from the code of
   `run_unmodeled`'s round loop; dropping `#[cold]` (+1.2%), keeping `step_core`'s body inline
   (+1.2%) and keeping `rebuild_hooks` out of line (+1.2%) did not change it.
4. **Both placements again on the tree merged with `724394f2`** (`merged-*.txt`, host instructions /
   cycles against `724394f2`):

| Workload | hit body inline | hit body `#[cold] #[inline(never)]` |
| --- | --- | --- |
| classic hello | -0.27% / +0.40% | -0.06% / +0.32% |
| S3 hello | +0.26% / -0.62% | +1.22% / +0.38% |
| C3 hello | +0.06% / -0.85% | -0.14% / -0.85% |
| C6 hello | -0.03% / -0.17% | +0.13% / -0.21% |
| classic, flood 30 s | -8.84% / -8.04% | -8.54% / -8.94% |
| S3, flood 30 s | -8.82% / -9.44% | -8.34% / -8.74% |
| C6, flood 30 s | -4.86% / -7.46% | -5.18% / -7.05% |

On the new base the inline body no longer moves the C6 hello, and it costs the S3 hello a quarter
of the out-of-line version's instructions, so `ea17d24e` puts the body back inline. Its own seven
pairs are below; host instructions, seven rounds (`final-hellos-time-l.txt`, three for pocket-tank
in `final-pt-time-l.txt`): classic hello -0.31%, S3 hello +0.24%, C3 hello +0.09%, C6 hello
-0.00%, pocket-tank -0.45%.

## CPU time

Apple M2 Pro (10 cores), macOS 27.2.1, rustc 1.100.1, `cargo build --release --bins` of main
`724394f2` and of `ea17d24e`, built one after the other in the same directory. Medians of user CPU
seconds, seven pairs, main first in odd rounds and the branch first in even ones, one process at a
time (`campaign.sh`, `campaign.txt`). The 1-minute load average before a run was 3.74 to 11.55
(median 5.88): the machine was in use.

| Workload | Emulated s | main median | branch median | Change | Branch slower | Median paired difference |
| --- | --- | --- | --- | --- | --- | --- |
| classic `gatt_server --ble`, idle | 300 | 2.287 | 2.102 | -8.1% | 0/7 | -0.182 |
| S3 `gatt_server --ble`, idle | 300 | 3.414 | 3.240 | -5.1% | 0/7 | -0.182 |
| C6 `gatt_server --ble`, idle | 60 | 4.900 | 4.887 | -0.3% | 2/7 | -0.016 |
| classic `gatt_server --ble`, flood | 60 | 6.254 | 5.757 | -7.9% | 0/7 | -0.529 |
| S3 `gatt_server --ble`, flood | 60 | 7.116 | 6.453 | -9.3% | 0/7 | -0.708 |
| C6 `gatt_server --ble`, flood | 30 | 4.531 | 4.223 | -6.8% | 0/7 | -0.322 |
| classic hello | 30 | 0.210 | 0.211 | +0.5% | 3/7 | +0.000 |
| S3 hello | 30 | 0.375 | 0.371 | -1.1% | 1/7 | -0.004 |
| C3 hello | 30 | 4.151 | 4.140 | -0.3% | 2/7 | -0.010 |
| C6 hello | 30 | 2.365 | 2.356 | -0.4% | 3/7 | -0.001 |
| pocket-tank (S3) | 30 | 59.278 | 59.268 | -0.0% | 5/7 | +1.385 |

Without hooks the new code never runs, so the hello and pocket-tank rows are noise, not gains or
losses; pocket-tank's paired differences are wide under this load, and its host instructions are
-0.45%. The deterministic cost without hooks is the S3 hello's +0.24% host instructions.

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
| pocket-tank, 30 s | 4,391,915,504 + 6,139,361,632 | 1,050,578 | 100,352 | `305dfcc60e96` | none |

The console, `[irq]` table and `[ble]` hashes are SHA-256 prefixes (`run.sh`). pocket-tank and the
classic and S3 hellos match the instruction counts and console recorded in EX274's receipt, so the
images are the same as there; pocket-tank prints 32 `tok/s` lines. pocket-tank is the image of
`pocket-tank-image.py` with `--board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8`.

### On main after #502

#502 (the Xtensa JIT's x86-64 backend, merged as `6f4faebf`) changes no file this change touches,
but it moves the code around it. Review measured, on the PR merged with `6f4faebf` (rustc 1.100.0,
an Apple M5 Max, 15 pairs at load 4.9 to 6.0): the S3 hello +3.8% user time
(slower in 15 of 15 pairs), +3.6% cycles and +0.43% host instructions; the other hellos and
pocket-tank -1.0% to +0.5%, the `--ble` gains held (-2.0% to -8.5%).

Measured here, on the Apple M2 Pro (`main-6f4faebf/`, `time -l`, alternating rounds; the branch is
the inline hit body):

| Builds | Rounds | S3 hello host instructions | S3 hello cycles | Branch cycles higher |
| --- | --- | --- | --- | --- |
| main `493978b5` vs `1319437b`, rustc 1.100.1 (`s3-r1.txt`) | 15 | +0.41% | -0.97% | 4/15 |
| the same, rustc 1.100.0 (`s3-r0.txt`) | 15 | +0.40% | -1.42% | 3/15 |
| review's trees: `6f4faebf` vs `48bc842f` merged with it, rustc 1.100.0 (`s3-rv.txt`) | 15 | +0.50% | +0.64% | 10/15 |
| `493978b5` vs `1319437b` built in another directory, rustc 1.100.1 (`s3-otherdir.txt`) | 15 | +0.45% | -0.33% | 2/15 |

Review then timed four builds on the M5 Max (`493978b5` vs `47415bcb` in two build directories,
one of them in two series, and its `6f4faebf` pair again; 15 pairs each, rustc 1.100.0, load 5.0
to 10.4): S3 hello +2.7% to +3.2% user time (slower in 13 to 15 of 15), +2.67% to +2.95% cycles,
+0.44% to +0.51% host instructions; the classic hello +0.7% to +0.9% cycles at -0.3% host
instructions (+1.0% to +1.4% user); pocket-tank +0.35% cycles at -0.41% host instructions.

So the cost follows the host, not the build. The S3 hello's +0.4-0.5% host instructions are the
same on both. On the M2 Pro its cycles moved by -1.4% to +0.6% over four builds; on the M5 Max
they rose by +2.7% to +3.6% and its user time by +2.7% to +3.8% over four builds from two mains
and two build directories. An earlier version of this receipt put the difference down to the
build directory; review's builds rule that out. User time on the M2 Pro, `493978b5` vs
`1319437b`, alternating pairs at load 3.6 to 11.0 (`new-user.txt`): S3 hello 0.411 → 0.411 s
(+0.0%, slower 9/15), classic -0.5% (5/15), C3 -0.1% (7/15), C6 -0.1% (8/15), pocket-tank -0.2%
(3/7); identical guest counts and hashes.

The two other placements on the same base (`new-hellos.txt`, `new-flood.txt`, `new-pt.txt`, seven
rounds for the hellos, five for the floods, three for pocket-tank; host instructions / cycles
against `493978b5`):

| Workload | inline (kept) | hit body `#[cold] #[inline(never)]` (`variant-cold.patch`) | the test in an `#[inline(never)]` function (`variant-noinline.patch`) |
| --- | --- | --- | --- |
| S3 hello | +0.43% / +0.32% | +1.22% / +1.22% | +0.97% / +1.32% |
| classic hello | -0.35% / +0.07% | +0.14% / -0.10% | +0.70% / +0.06% |
| C3 hello | +0.10% / +0.75% | -0.10% / +0.10% | +0.10% / +0.09% |
| C6 hello | +0.00% / +0.03% | +0.15% / -0.08% | +0.00% / +0.05% |
| pocket-tank | -0.41% / -0.41% | -0.11% / +2.20% | +0.04% / +0.39% |
| classic, flood 30 s | -8.85% / -8.38% | -8.37% / -8.62% | -7.38% / -6.13% |
| S3, flood 30 s | -8.74% / -10.37% | -8.29% / -9.93% | -7.72% / -5.77% |
| C6, flood 30 s | -4.86% / -8.11% | -5.18% / -7.59% | -4.53% / -6.92% |

Neither moves the S3 hello less than the inline body, and the out-of-line test still gives up 2 to
4.6 points of the BLE gain, so the inline body stays and the S3 hello's cost is stated as a known
trade-off against the `--ble` gains: +0.4-0.5% host instructions on both hosts; on the M5 Max
+2.7% to +3.8% user time and +2.7% to +3.6% cycles, on the M2 Pro -1.4% to +0.6% cycles.

## Correctness

Every pair: identical per-core instruction counts, exception and interrupt counts, console
SHA-256, the `[irq]` table's SHA-256 and the `[ble]` lines' SHA-256 (`campaign.txt`). No golden
was regenerated.

`esp-soc/tests/hook_set.rs`, on a one-core synthetic chip that walks a 4 KiB loop of two-byte
instructions (as compressed RISC-V code does) and ends blocks at bloom pcs as the real cores do, on
the block path and the single-step path (an `INSN` observer), in each of the four run modes
(`run`, `run_until_cycle`, approximate JIT timing, its frontiers):

- `every_hook_stub_and_probe_pc_is_hit_and_bloom_collisions_reach_no_map`: two hooks, a stub and a
  probe; five pcs in their bloom buckets; over two laps `function_hook` is asked at exactly the
  hooked pcs, twice each, the probe and the stub run twice each, and the colliding pcs reach
  nothing;
- `on_a_hit_the_probe_prints_then_the_hook_is_asked_then_the_stub_runs`: a probe and a stub at
  a pc that is no hook log probe, hook, stub, in that order, at each visit; a probe at a hook's pc
  logs probe, hook, and no stub is looked for;
- `a_halfword_hook_is_hit_and_its_word_neighbour_is_not`: a hook at 0x0c2 and a stub at 0x1c2 (2
  mod 4, as the C6's hooks are: IDF v5.5.4 `gatt_server` has `esp_vhci_host_send_packet` at
  0x4203c84e) are hit, and 0x0c0 and 0x1c0, in the same bloom buckets, are not;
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
| block path tests `pc & !3` | killed | survived (word-aligned hooks) |
| single-step path tests `pc & !3` | killed | survived (word-aligned hooks) |
| block path: stub before the chip hook | killed | survived (no stub at a hook's pc there) |
| block path: probe after the chip hook | killed | survived (no probe there) |
| set never filled | killed | killed |
| set not cleared before a rebuild | killed | survived (stale pcs only cost a lookup) |
| set left unsorted | killed | killed |
| set sorted descending | killed | killed |
| set without the chip hooks | killed | killed |
| set without the stubs | killed | killed |
| set without the probes | killed | survived (no probe in those tests) |
| no rebuild in `run_unmodeled` | killed | killed |
| no rebuild in `run_until_cycle` | killed | survived (they use `run`) |
| no rebuild in `run_approximate_jit_frontiers` | killed | survived (they use `run`) |

`mutations.txt` has the output. The classic tests catch what a guest would see; the synthetic chip
also sees which pcs reach `function_hook` and in which order, so it catches all sixteen.
`run_modeled` rebuilds the set too, but modeled execution refuses stubs and hooks, so only its
probes use it; no test covers that call.

## Checks

Run on `ea17d24e`, rustc 1.100.1:

- `cargo clippy --workspace --all-targets -- -D warnings`: clean;
- `cargo clippy --release --target wasm32-unknown-unknown -p esp32sim-wasm --features jit-tests -- -D warnings`: clean;
- `ESP32SIM_ROM_DIR=web/wasm/fw cargo test --release -p esp-soc -p esp32 -p esp32s3 -p esp32c3 -p esp32c6 -- --include-ignored --skip external_`: 1,640 passed, 0 failed;
- `cargo test --release -p esp32sim --test goldens` with the same flags: 55 passed; no golden regenerated;
- `node tools/check-evidence-privacy.mjs`: pass.

The whole workspace test run and the browser (`tools/wasm-test.mjs`) were left to CI.

On `1319437b` (merged with `493978b5`): both Clippy steps clean; the same crate tests 1,645 passed,
0 failed; goldens 55 passed, none regenerated; `node tools/check-evidence-privacy.mjs` pass.

## Reproduce

```sh
# inputs: tools/fetch-demo-assets.sh --no-linux (ROMs, hello demos); ESP-IDF v5.5.4 for the rest
docs/evidence/hook-exact-set/build.sh <out>
python3 -I docs/evidence/hook-exact-set/flood.py 600 10 > flood.txt
export ROM_DIR=$PWD/web/wasm/fw
export FW_DIR=$ROM_DIR/public WL_DIR=<out> FLOOD=$PWD/flood.txt
python3 -I docs/evidence/hook-exact-set/pocket-tank-image.py web/wasm/fw <out>/pocket-tank-flash.bin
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

- Measured here on one Apple M2 Pro, in use during the runs (load up to 11.6 in the final series,
  19.5 in the earlier one); review measured on an Apple M5 Max, and the cost without hooks differs
  between the two (next item).
- Without hooks the dispatch code is not byte-identical to main's: a known trade-off against the
  `--ble` gains. The S3 hello retires 0.24% (on `724394f2`) to 0.5% (after #502) more host
  instructions on both hosts. Its cycles depend on the host: -1.4% to +0.6% on the M2 Pro (four
  builds), +2.7% to +3.6% on the M5 Max (four builds, two mains, two build directories), where its
  user time is +2.7% to +3.8%. On the M5 Max the classic hello is also +0.7% to +0.9% in cycles at
  -0.3% host instructions. The other hellos and pocket-tank are within ±0.5% in host
  instructions. No placement tried leaves the S3 hello unmoved (above).
- The cores' block boundaries still come from the 64-bit bloom, so a block still ends before every
  pc that collides with a hook. Ending blocks only at exact hook pcs needs the cores' block code
  (`xtensa-lx7/src/block.rs` and the JIT, which open pull request #503 changes, and
  `riscv-rv32/src/block.rs`), so it is left out; its gain is not measured. At most it concerns the
  36-87% of block starts at bloom pcs, some of which are block starts anyway.
- The "busy" workload is BLE traffic: 100 writes a second keep the classic and S3 guests at 3-4%
  of their cycles (446 and 556 million instructions in 60 s at 240 MHz); the C6's idle task spins
  regardless. A guest that computes without sleeping pays the bloom at the rate its hot code hits
  hook buckets, which depends on the image.
- Not measured: the C3 with `--ble` (the same machine path and VHCI code as the S3); many stubs or
  `--trace-fn` probes (the search is logarithmic in their number); the browser build and x86-64.
- The census and the wider-bloom counts come from instrumented builds (the patches here, against
  `150539ed` and `f2e5b0fd`); the CPU table from the unmodified builds.
