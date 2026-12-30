# Native Xtensa cores run consecutive blocks in one call

Base: upstream `60e94fc3`. [EX287](../../experiments.md#ex287).

A decoded block is short, and after each one a native Xtensa core returned to `Machine::step_blocks`, which
tests the hook bloom, finishes the step and calls the core again. The RV32 core has long looped over blocks
inside `Core::run`. This receipt counts why Xtensa blocks end, prices the ways to make the step from block
to block cheaper, and measures the one adopted here: the same loop for the Xtensa core on native hosts.

## Workloads

The images, their SHA-256 and the command lines are those of [EX282's receipt](../classic-fast-mem/README.md)
(`inputs.sha256`, `wl.sh`, `run.sh`): crypto (mbedTLS in software), gatt (`gatt_server --ble` under writes),
http (`http_request --wifi`), busy (an Arduino busy `loop()`), hello, and lcd (the T-Display sketch).

## Census: how long blocks are and why they end

`census/`: counters compiled into main (`dispatch-census.patch`), `census.sh`, all tables in `census.txt`. The
census build gives the same instruction, exception and interrupt counts and the same console and `[irq]`
hashes as main on all eight workloads.

| classic ESP32 | crypto | gatt | http | busy |
|---|---:|---:|---:|---:|
| instructions per dispatch | 4.87 | 2.38 | 4.97 | 3.40 |
| dispatches of one instruction | 19.5 % | 47.5 % | 27.6 % | 24.8 % |
| ended by a branch, taken or not | 66.7 % | 34.5 % | 35.9 % | 50.9 % |
| ended by a jump, call or return | 22.5 % | 23.5 % | 34.5 % | 39.4 % |
| cut at a bloom bit that is no hook | 0 | 30.8 % | 0 | 0 |
| cut by the 64-instruction quantum | 6.2 % | 2.2 % | 6.3 % | 3.8 % |
| cut by CCOMPARE | 0.0002 % | 0.0000 % | 0.0002 % | 0.0010 % |
| ended with the interrupt lines dirty | 0.1 % | 1.0 % | 2.5 % | 2.8 % |

A block that ends at a branch, a call or a return needs nothing from the machine.

## Candidates

`probes/make-probe.py` compiles one candidate at a time into main; it leaves out observers and pricing, so
these are estimates. Host cycles against the same tree without a probe, five alternating rounds, medians
(crypto / gatt / http / busy; raw rows in `probes/`):

| candidate | AArch64 | x86-64 |
|---|---|---|
| loop over blocks in `Core::run` | −10 / −4 / −5 / −11 % | −12 / −3 / −7 / −13 % |
| nearest CCOMPARE cached (EX168's event-s1, WASM only today) | −5 / −4 / −3 / −5 % | −3 / +2 / −2 / −4 % |
| blocks cut at the exact hook pcs only (in #537) | 0 / −19 / +1 / +2 % | −4 / −22 / 0 / −4 % |
| no JIT entry tests | −1 / −1 / −1 / 0 % | not measured |
| the first three together | −14 / −28 / −9 / −15 % | −18 / −32 / −7 / −15 % |
| compiled blocks chain by a lookup in generated code | −27 / −12 / −11 / −34 % | below |

- With no hooks installed the exact cut changes no host instruction, so its −4 % on x86-64 crypto and busy is noise.
- Chaining on x86-64 was measured on main with #537 merged locally (`make-probe537.py`), so with exact cuts in
  both: −31 / −20 / −14 / −39 %; the loop with the cached deadline on that base −12 / −14 / −2 / −10 %.
- Negative: under Rosetta 2 chaining was slower on http (+11 %), classic hello (+7 %) and S3 hello (+5 %), one
  run each. On the x86-64 host the classic hello gains 26 % and http 14 %, so this is probably the cost of
  translating the larger blocks. The S3 has no x86-64 timing with chaining.

## The change

`block::run_blocks` is `Core::run` on native hosts. It goes on to the next block until

- the budget is used up or a trap was taken;
- the bus reports a possible interrupt line change (`block_break`; a reset request raises it too);
- a device access was deferred (`Bus::deferred`, virtual quanta). That dispatch may have run no instruction. A
  loop without this exit hangs with `ESP32SIM_VQ_NATIVE=1 ESP32SIM_VQ=1024`;
- the core sleeps in WAITI;
- the next pc hits the stub/probe bloom, where the machine looks first (since #537: it is a stub, probe or hook).

Every block still starts with the interrupt test and gets its own CCOMPARE limit. A core with a BLOCK or
TRAP_PC observer, approximate timing or priced control flow runs one block per call, because the machine acts
on or charges for each. Approximate timing has its own flag: its CPI may be 1, the value without it.
WASM keeps `run_block`: EX152 found no gain there and EX153 already chains in its wrapper.

What an embedder can see: `on_trap` for an observer that wants TRAP alone, and `Stop::Simcall`, name the pc where the
call started. That was the head of the block; it can now be an earlier block of the same round, as it
already can on RV32 and in the browser. The CLI prints that pc in `[emu] stop: Simcall(...)`. `cpu.pc` is then the
address after the `simcall`, so the exact address is `cpu.pc - 3`, on main as well.

## Result

Seven alternating pairs on an M2 Pro (`pairs.sh`, `pairs-a64.txt`), medians. "Slower" counts pairs in which the branch
used more host cycles:

| AArch64 | main, user s | branch | host instructions | cycles | slower |
|---|---:|---:|---:|---:|---:|
| classic crypto, 1 s | 0.85 | 0.74 | −12.6 % | −10.3 % | 0/7 |
| classic gatt, 8 s | 0.77 | 0.73 | −3.6 % | −3.5 % | 0/7 |
| classic http, 12 s | 0.44 | 0.42 | −7.6 % | −5.9 % | 0/7 |
| classic busy, 1 s | 1.62 | 1.46 | −11.5 % | −11.0 % | 0/7 |
| classic hello, 20 s | 0.12 | 0.11 | −10.1 % | −6.2 % | 0/7 |
| classic lcd, 1 s | 0.69 | 0.61 | −10.8 % | −9.4 % | 0/7 |
| S3 crypto, 1 s | 1.07 | 0.94 | −11.5 % | −11.7 % | 0/7 |
| S3 gatt, 8 s | 0.95 | 0.91 | −3.0 % | −4.4 % | 0/7 |
| S3 http, 12 s | 0.96 | 0.94 | −2.3 % | −3.4 % | 0/7 |
| S3 busy, 1 s | 1.52 | 1.36 | −10.6 % | −10.2 % | 0/7 |
| S3 hello, 30 s | 0.38 | 0.35 | −4.1 % | −6.5 % | 0/7 |
| S3 pocket-tank, 1 s | 1.34 | 1.26 | −5.5 % | −5.7 % | 0/7 |

GitHub's `ubuntu-24.04` runners, x86-64: six jobs of 11 rounds (`runners/pairs-*.txt`), one on an AMD EPYC 9V74, two on an
EPYC 9V45, three on an Intel Xeon 6975P-C. User CPU time, since these VMs were not asked for hardware counters; "null" is a
second copy of main and shows the noise. Medians of the per-round ratios:

| x86-64 runners | main, user s | branch | change | quartiles | slower | null |
|---|---:|---:|---:|---:|---:|---:|
| classic crypto, 1 s | 1.07 | 0.96 | −9.9 % | −10.5 to −9.1 | 0/66 | −0.1 % |
| classic gatt, 8 s | 1.00 | 0.97 | −2.3 % | −3.1 to −1.3 | 4/66 | +0.2 % |
| classic http, 12 s | 0.54 | 0.51 | −5.9 % | −6.5 to −5.1 | 2/66 | +0.1 % |
| classic busy, 1 s | 1.90 | 1.77 | −6.2 % | −6.9 to −1.3 | 12/66 | 0.0 % |
| classic hello, 60 s | 0.41 | 0.37 | −9.6 % | −10.5 to −8.8 | 1/66 | 0.0 % |
| classic lcd, 1 s | 0.84 | 0.79 | −6.4 % | −6.9 to −3.7 | 5/66 | +0.1 % |
| S3 crypto, 1 s | 1.34 | 1.24 | −8.1 % | −9.6 to −7.6 | 0/66 | 0.0 % |
| S3 gatt, 8 s | 1.21 | 1.18 | −2.6 % | −3.8 to −1.7 | 1/66 | −0.1 % |
| S3 http, 12 s | 1.02 | 1.01 | −1.7 % | −2.3 to −1.3 | 2/66 | +0.1 % |
| S3 busy, 1 s | 1.84 | 1.73 | −6.1 % | −9.0 to −5.7 | 0/66 | 0.0 % |
| S3 hello, 60 s | 0.83 | 0.79 | −4.1 % | −4.6 to −3.8 | 0/66 | 0.0 % |
| S3 pocket-tank, 1 s | 1.64 | 1.57 | −4.6 % | −5.6 to −4.3 | 0/66 | 0.0 % |

By CPU, classic busy gains 6.7 % on the EPYC 9V74 and the Xeon but nothing that shows on the EPYC 9V45 (−0.6 %, 9 of 22 slower).
`runners/` holds the workflow and its scripts, which build the images from the recipes of EX282's receipt
(`inputs.sha256`: the image and binary hashes; the images differ from the local ones, so the counts do too).

A Linux laptop CPU with two cores and four threads (i5-7200U) that was compiling something else meanwhile,
21 pairs (`pairs-x86.sh`, `pairs-x64-21a.txt`, `pairs-x64-21b.txt`), medians of the per-pair ratios:

| x86-64 | host instructions | cycles | slower | fastest run against fastest run |
|---|---:|---:|---:|---:|
| classic crypto, 0.5 s | −10.2 % | −8.2 % | 4/21 | −6.9 % |
| classic gatt, 4 s | −1.8 % | +0.6 % | 13/21 | +0.5 % |
| classic http, 8 s | −6.0 % | −5.1 % | 3/21 | −5.0 % |
| classic busy, 0.5 s | −9.5 % | −15.3 % | 6/21 | −7.7 % |
| classic hello, 20 s | −9.0 % | −7.0 % | 6/21 | −7.1 % |
| S3 crypto, 0.5 s | −9.9 % | −4.5 % | 8/21 | −5.1 % |
| S3 gatt, 4 s | −2.7 % | +1.2 % | 12/21 | +0.9 % |
| S3 pocket-tank, 0.5 s | −4.6 % | −1.9 % | 5/21 | −2.0 % |

The other S3 workloads in a later session on the same host, 15 pairs (`pairs-x64-s3.txt`):

| x86-64 | host instructions | cycles | slower |
|---|---:|---:|---:|
| S3 http, 8 s | −2.4 % | −3.8 % | 1/15 |
| S3 busy, 0.5 s | −9.3 % | −5.7 % | 2/15 |
| S3 hello, 20 s | −3.7 % | −4.8 % | 3/15 |

- One binary's instructions per cycle ranged from 1.3 to 2.9 there, with whatever ran on the other thread of
  its core. The first seven pairs (`pairs-x64-7.txt`, longer runs, also S3 hello) could not resolve the cycles:
  0 % on crypto and busy with the same instruction counts. The host instructions are the firm number.
- gatt gains least on x86-64, 2 % on the runners and nothing that shows on the laptop: 31 % of its dispatches end at a
  false bloom hit, where the loop must stop. That goes away with exact boundaries (#537), below.
- Negative, first version: the loop called `run_block` out of line. That kept half of the gain (x86-64 host
  instructions −5.6 % on crypto, −5.2 % on busy) and cost gatt +2.3 % (`first-version-x64.txt`). The adopted
  version inlines the block run into the loop.

RV32 chips do not run this code; seven pairs (`pairs-riscv.txt`): host instructions within 0.1 %, cycles −1.4 % to +0.5 %.

## Together with exact boundaries (#537)

#537 (`9ba2e06e`) merged locally into the base and into the branch. In the branch `run_blocks` then stops at
`cuts_block(cpu, cpu.pc)` instead of at the bloom. Base with #537 against branch with #537, 7 pairs on the M2 Pro
(`pairs-m537-a64.txt`) and 11 on the x86-64 host (`pairs-m537-x64.txt`):

| | AArch64 cycles | slower | x86-64 host instructions | cycles | slower |
|---|---:|---:|---:|---:|---:|
| classic crypto | −10.9 % | 0/7 | −10.0 % | −7.4 % | 0/11 |
| classic gatt | −8.7 % | 0/7 | −8.6 % | −6.7 % | 0/11 |
| classic http | −5.9 % | 0/7 | −5.9 % | −5.0 % | 0/11 |
| classic busy | −12.6 % | 0/7 | −9.4 % | −8.6 % | 0/11 |
| classic hello | −9.9 % | 0/7 | | | |
| classic lcd | −10.3 % | 0/7 | | | |
| S3 crypto | −9.4 % | 0/7 | | | |
| S3 gatt | −5.8 % | 0/7 | −9.2 % | −8.9 % | 0/11 |
| S3 http | −2.4 % | 0/7 | | | |
| S3 busy | −9.2 % | 0/7 | | | |
| S3 hello | −4.9 % | 0/7 | | | |
| S3 pocket-tank | −3.0 % | 0/7 | | | |

On the runners, 66 rounds (`runners/pairs537-*.txt`), user time: classic crypto −10.9 %, gatt −8.5 %, http −6.6 %; S3 gatt
−8.5 %, busy −8.6 %; none slower in any of the 330 pairs.

`exact-m537.txt` (`exact-pair.sh`): the guest results of the two are the same on the twelve workloads, with and without
`--no-jit`, and on the S3 also with `ESP32SIM_VQ_NATIVE=1`.

## Correctness

- `exact.txt`: main and the branch, each with and without `--no-jit`, on twelve workloads: the instruction counts
  of both cores, emulated time, exceptions, interrupts, console SHA-256 and `[irq]` table are the same in all four
  runs of each. The same holds for every run in the pair files.
- `vq.txt`: the S3 with virtual quanta and round batches on: same results, and the same counts of virtual
  runs, quanta and stops at a register.
- `xtensa-lx7/tests/block_loop.rs`: each exit above; a CCOMPARE due at 1 to 39 cycles into a run; a line a device
  raises inside a run; a store into the block that runs next; a window overflow at a block edge.
- `jit_differential.rs`, `consecutive_blocks_match_one_block_per_call`: 300 random programs on two buses with a device that
  toggles an interrupt line and two CCOMPAREs, against one block per call: every trap, every point where
  the machine looks at the bus, and the final state.
- `virtual_stops.rs` and `approximate_timing.rs`: a register read behind a block edge in a virtual run; a block's
  price in CCOUNT before the next block, at CPI 1.
- `mutants.txt` (`mutate.py`): each of the eight conditions dropped in turn; every one fails a test.
- No golden changed. They pass natively on AArch64 and, with the x86-64 backend, under Rosetta 2.

## Conditions and limits

- rustc 1.100.1, release profile, on both machines and 1.101.0 on the runners. Load averages: 4.9 to 8.4 on the Mac (6.3 to 7.1 for the RV32 pairs),
  2.5 to 4.6 on the x86-64 host for the pairs, and 7.8 to 15 for its probes; 2.8 to 5.5 and 4.1 to 5.5 for the later
  pairs (S3, #537); recorded per run.
- The runners are shared VMs and GitHub picks the CPU; one to three jobs per CPU.
- The probe tables are against a build without a probe, not against main, and predate the change.
- Rows of `probes/probes537-hello-x64.txt` for the S3 were removed: its ROM was missing there and nothing ran. Paths of
  the build machine were replaced by variables in the scripts. No measured value was changed.
