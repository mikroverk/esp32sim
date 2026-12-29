# EX286: the RV32 JIT on x86-64

**In short:** on x86-64 Linux the C3, C5, C6, P4 and S31 now compile their hot blocks to native code. CoreMark
runs 1.6 to 2.4 times faster than on main, Wi-Fi and BLE images use 11 to 30 % less CPU, and the guest does exactly
the same work. That is against main `60e94fc3`. On the main this was merged with later (`4c1fbc68`) the gains hold, but `p4-hello`,
which mostly idles, is 7 to 19 % slower: code layout, with the same host instructions per idle second (see "After #537").

Before this change `riscv-rv32/src/jit.rs` had AArch64 and WebAssembly backends, and x86-64 hosts ran the decoded
blocks through the interpreter. `jit/x64.rs` mirrors the AArch64 emitter; `jit/host.rs` holds the executable memory,
the helper table and the call into compiled code for both.

Main is `60e94fc3`. The backend is `f07b2394`, two more tests are `61bd54f3`, and `783aaace` keeps `Blocks::flush` inline
on x86-64 (see "Code layout"). `ad7cb8c6` only adds a CI step. Speed and identity below
are `783aaace`; thresholds, layout and most AArch64 runs are `f07b2394`, whose emitter is the same (the attribute does not apply
on AArch64).

## Correctness

- **Same work on every workload.** `identity.txt`: 20 workloads, five arms each (main, `RV32_JIT=0`, `--no-jit`,
  thresholds 32 and 0), 100 runs on x86-64 Linux. Both trees carry `census.patch`, which reports the instructions each
  core executed and a hash over the cycle, core, line and instruction count of every interrupt and exception. (The CLI's
  own `insns` counts slept cycles too, so it is the weaker check.) Instructions, trap hash, interrupt and exception
  counts, console SHA-256 and end-of-run report are equal in all five arms of every workload.
- **C5 and S31 hello** are not in that file. With the same patch on x86-64 macOS (Rosetta 2), `RV32_JIT=0`, `--no-jit` and thresholds 32
  and 0 agree too: `c5-hello`, 12 s with its restart, 6,773,321 instructions and 1,213 interrupts; the S31's hello, 5 s, 5,839,399 and
  3,711,026 instructions and 1,007 interrupts. Trap hash and console are equal within each. CI's goldens cover both against main's values.
- **Every timed run too:** 7,564 runs for the speed table, 7,440 for the thresholds, 1,470 for the layout and 4,242 on
  AArch64 have the same report and console within their workload, all with exit status 0.
- **Differential tests** (`riscv-rv32/tests/blocks_differential.rs`), compiled code against the interpreter, pass on both
  native backends. New: every native instruction on 17 x 17 edge operands, with `rd` equal to either source and x0;
  the six branches on edge operands; loads and stores of every width, sign and alignment on RAM, a device and unmapped
  memory; `jalr` through its own link register; an atomic that rewrites the next instruction of its block.
- **Mutants:** 24 faults in the x86-64 emitter (`mutate.py`, `mutants.txt`). The tests of `f07b2394` killed 22. The two
  survivors, linking before reading the base of `jalr` and no version check after `h_exec`, were real gaps; the last
  two tests above were added for them (`61bd54f3`), and with them all 24 are killed.
- **Encoder:** 19 encodings were added to `emu-core/src/jit_x64.rs`; all 263 matched clang's assembler, and all 316 do with
  the encodings main has gained since.
- **The block interpreter keeps its test.** Until now the x86-64 CI job ran these tests without a JIT. With one on every native
  host, a fault in `block::run` (the `plain_end` test dropped, so a self-loop can skip the interrupt test) passed 13 of 13; with
  `RV32_JIT=0` the random programs catch it. CI now runs the file that way too.
- **Goldens** are unchanged and none was regenerated.

## Speed

`bench.py` on GitHub `ubuntu-24.04` runners, rustc 1.101.0. Each job alternates main and the branch
(and other arms), 7 rounds (3 for CoreMark and Scintilla), the order rotating every round. Two runs of ten jobs; three jobs
failed to download the ROMs and measured nothing, which leaves 17. Change of the median user time against main:

| workload | AMD EPYC 7763 (3 jobs) | AMD EPYC 9V45 (4 jobs) | AMD EPYC 9V74 (5 jobs) | Intel Xeon Platinum 8573C (1 job) | Intel Xeon 6975P-C (4 jobs) |
|---|---|---|---|---|---|
| c3-coremark | 20.52 s, -52.3 % | 11.08 s, -52.5 % | 16.44 s, -54.8 % | 16.23 s, -46.0 % | 12.56 s, -46.2 % |
| c6-coremark | 20.08 s, -58.0 % | 10.32 s, -57.7 % | 15.33 s, -59.1 % | 15.06 s, -50.0 % | 11.59 s, -50.7 % |
| p4-coremark | 24.55 s, -45.7 % | 13.25 s, -49.9 % | 20.03 s, -47.9 % | 20.46 s, -39.0 % | 16.62 s, -37.6 % |
| p4-scintilla | 10.86 s, -16.6 % | 5.90 s, -19.7 % | 8.44 s, -13.3 % | 10.30 s, -9.2 % | 9.11 s, -12.1 % |
| c3-http | 0.51 s, -22.2 % | 0.28 s, -25.1 % | 0.40 s, -24.8 % | 0.43 s, -14.3 % | 0.33 s, -14.9 % |
| c6-http | 0.60 s, -28.4 % | 0.33 s, -30.2 % | 0.47 s, -30.4 % | 0.50 s, -18.6 % | 0.39 s, -19.7 % |
| c3-gatt | 0.29 s, -21.4 % | 0.16 s, -20.0 % | 0.22 s, -17.1 % | 0.23 s, -10.9 % | 0.18 s, -14.0 % |
| c6-gatt | 0.33 s, -25.4 % | 0.17 s, -20.7 % | 0.24 s, -21.0 % | 0.25 s, -15.4 % | 0.20 s, -17.1 % |
| c3-gatt-flood | 1.66 s, -20.0 % | 0.94 s, -24.9 % | 1.26 s, -20.7 % | 1.40 s, -15.3 % | 1.08 s, -15.2 % |
| c6-gatt-flood | 1.74 s, -24.6 % | 0.97 s, -27.2 % | 1.29 s, -23.4 % | 1.44 s, -18.4 % | 1.11 s, -18.5 % |
| c3-wifi-station | 0.46 s, -21.0 % | 0.26 s, -23.1 % | 0.36 s, -23.5 % | 0.39 s, -13.9 % | 0.30 s, -14.1 % |
| c6-wifi-station | 0.51 s, -25.9 % | 0.28 s, -28.2 % | 0.40 s, -29.0 % | 0.43 s, -17.1 % | 0.33 s, -17.2 % |
| c3-station-hostfwd | 2.92 s, +1.8 % | 1.57 s, -2.5 % | 2.24 s, -2.6 % | 2.76 s, +2.0 % | 2.04 s, +2.1 % |
| c6-station-hostfwd | 2.37 s, -14.1 % | 1.02 s, -8.0 % | 1.51 s, -7.4 % | 1.81 s, -3.3 % | 1.28 s, -6.7 % |
| c3-crypto-tls | 1.46 s, -34.5 % | 0.81 s, -37.4 % | 1.11 s, -36.2 % | 1.17 s, -24.5 % | 0.92 s, -25.0 % |
| c6-crypto-tls | 0.61 s, -28.1 % | 0.33 s, -29.3 % | 0.47 s, -28.8 % | 0.49 s, -19.5 % | 0.38 s, -19.2 % |
| c3-hello | 0.17 s, -27.9 % | 0.09 s, -24.3 % | 0.13 s, -26.0 % | 0.13 s, -15.3 % | 0.10 s, -17.3 % |
| c6-hello | 0.18 s, -33.0 % | 0.09 s, -30.7 % | 0.13 s, -31.3 % | 0.13 s, -20.3 % | 0.10 s, -21.2 % |
| p4-hello | 32.53 s, -13.4 % | 17.91 s, -8.7 % | 25.36 s, +0.3 % | 33.85 s, -10.1 % | 31.69 s, -0.8 % |
| s31-mosaico | 9.77 s, -20.0 % | 5.25 s, -18.9 % | 7.48 s, -20.9 % | 7.94 s, -11.0 % | 6.17 s, -9.3 % |

The seconds are main's. `speed.txt` and `speed-2.txt` have every sample; `table.py speed.txt speed-2.txt` prints this
as arm `h32`, with the other arms and the number of pairs each was slower in.

- The JIT was slower than main in no pair of eighteen workloads. `p4-hello`, where the P4 mostly idles, is +0.3 %
  on the EPYC 9V74 (slower in 21 of 35 pairs) and 1 to 13 % faster on the other four.
- `c3-station-hostfwd` is +1.8 % on the EPYC 7763, +2.0 % on the Xeon 8573C and +2.1 % on the Xeon 6975P-C, slower in
  every one of 56 pairs, and 3 % faster on the other two. A `--hostfwd` listener keeps the 64-cycle idle steps (EX283), so nearly all of that run is the machine
  loop, which this change does not edit; see "Code layout".
- `RV32_JIT=0` (seven jobs) is between -14 % and +5 % against main: on main the x86-64 build had no JIT to switch off. It is
  slower on `c3-station-hostfwd` (up to +4.7 %) and, on the Xeon 6975P-C, on `s31-mosaico` (+3.5 %, 27 of 28 pairs).

Workloads: `*-hello`, `*-wifi-station`, `*-crypto-tls` and `s31-mosaico` are the committed demo images, `p4-scintilla` is
fetched by `tools/fetch-p4-firmware.sh`; `http`, `gatt` and `coremark` are ESP-IDF v5.5.4 builds of
`protocols/http_request`, `bluetooth/bluedroid/ble/gatt_server` and Espressif's `test_apps/coremark` (EX270). `http` joins the
emulated network, but its TCP connection is refused (`--net none`), so no page is transferred. `gatt-flood` is the same
image with a scripted 20-byte write every 10 ms, a synthetic load.

## The hot threshold

`thresholds-1.txt` and `thresholds-2.txt`: ten jobs on five CPUs, `RV32_JIT_HOT` 0, 8, 32 and 128. 32 stays the default.

- **0** compiles every block on its first run and loses to main on short runs: `c3-hello` +11 to +18 % on AMD and
  +30 to +37 % on Intel, `c6-crypto-tls` up to +29 %. The boot code it compiles never runs again.
- **8** is up to 7 points behind 32 on the short runs and within 3 on the long ones.
- **128** is within 5 points of 32, mostly 1 or 2 better on short runs, but for two workloads on the Xeon 6973P-C (one job):
  `c6-crypto-tls` 8 better, `c3-crypto-tls` 7 worse. That is no reason to differ from AArch64.

## Code layout

`f07b2394` was slower than main on `p4-hello` (4 to 10 % on all five CPUs) and on `c6-station-hostfwd` (6 and 18 % on two
of them), with `RV32_JIT=0` as well. Compiled code is not the cause: these runs are nearly all idle rounds of
`Machine::run`. Comparing the binaries, that function had lost 2 KB, because `Blocks::flush` (cold) had grown past the
inliner's limit and was now called. `layout.txt` (x86-64, ten jobs, six CPUs) and `layout-aarch64.txt` test this with four more
builds: main with `flush` never inlined (`main-out`), the branch with it always inlined (`branch-in`), and both with
blocks aligned to 32 bytes (`main-al`, `branch-al`, `-C llvm-args=-align-all-nofallthru-blocks=5`).

- main moves by -9 to +36 % when only that attribute changes, and by up to -19 % with aligned blocks.
- The branch with `flush` inlined is faster than main on `c6-station-hostfwd` on all six CPUs, and on `p4-hello` on five
  (+1.9 % on the EPYC 9V74 in that run, +0.3 % in the speed runs). `c3-station-hostfwd` pays for it: 1 to 2 % slower than main on four CPUs, where
  `f07b2394` was 0 to 5 % faster (`branch` in `layout.txt`, `h32` in the threshold files).

So `783aaace` restores main's inlining on x86-64 only.

**Tried instead, not kept:** `#[cold] #[inline(never)]` on `State::forget` and no attribute on `flush`, on every architecture. The
compiler then inlines `flush` by itself. Arm `cold` in `speed-2.txt` and `aarch64-2.txt`, in the same jobs as `783aaace`: it removes the
loss on `c3-station-hostfwd` (-0.5 to -5.7 % against main on four CPUs) but gives up part of the gain on `p4-hello` (EPYC 9V45 +2.8 %
against main, `783aaace` -9.0 %) and `p4-scintilla`, and on the Neoverse-N2 it puts `p4-coremark` at +2.9 % against main (`783aaace` +1.5 % in the
same jobs), `s31-mosaico` at +1.7 % (-0.7 %) and `p4-scintilla` at +1.5 % (0.0 %). AArch64 was to stay as it is, so the x86-64 attribute stays.

The layout is a property of these builds, not a guarantee: the next change to the machine loop can move it again. It did:

## After #537

Main gained #537 (Windows for the Xtensa JIT, and a new way to hand the cores their boundaries) before this was merged. `after-537.txt`
compares main `4c1fbc68` with the merge `6071d270` (`merged`): 20 jobs, 3,170 runs, all with the same report and console within their
workload. Eight workloads, `p4-hello` at a quarter of its length. Change of the median user time against main:

| workload | AMD EPYC 7763 (5 jobs) | AMD EPYC 9V45 (4 jobs) | AMD EPYC 9V74 (6 jobs) | Intel Xeon Platinum 8573C (1 job) | Intel Xeon 6975P-C (4 jobs) |
|---|---|---|---|---|---|
| c3-coremark | -54.9 % | -56.2 % | -56.5 % | -48.1 % | |
| p4-coremark | -44.0 % | -42.5 % | -46.6 % | | -33.7 % |
| c3-http | -25.8 % | -29.8 % | -27.5 % | -17.8 % | -17.0 % |
| c6-gatt | -24.6 % | -21.3 % | -19.3 % | -15.1 % | |
| s31-mosaico | -21.2 % | -18.2 % | -20.3 % | -11.8 % | |
| c3-station-hostfwd | -9.7 % | -14.3 % | -11.3 % | -13.6 % | -4.1 % |
| c6-station-hostfwd | -7.8 % | -7.6 % | -7.6 % | -3.1 % | -6.3 % |
| **p4-hello** | **+11.1 %** | **+18.8 %** | **+8.4 %** | **+15.2 %** | **+6.9 %** |

The loss on `c3-station-hostfwd` is gone and `p4-hello` has one, in all 130 pairs. It is not work the JIT adds:

- **Same instructions.** `callgrind-537.txt`: between two lengths of `p4-hello` main executes 8.242 G host instructions and the merge
  8.245 G (+0.03 %); over the longer run the merge executes 1.4 % fewer.
- **Same loss without compiled code:** `RV32_JIT=0` (`merged-jit0`) is +6.8 to +25.9 %.
- **It follows the layout.** With blocks aligned to 32 bytes the merge is +0.9 to +8.2 % (`merged-al`), and main itself moves by -3.9 to +13.6 %
  (`main-al`).

Three other builds of the merge, none adopted:

- **No attribute on `flush`** (`noattr`, four CPUs): `p4-hello` +11 to +16 %, and nearly all of the gain on `c3-station-hostfwd` is lost.
- **`State::forget` out of line** (`cold`, four CPUs): `p4-hello` +5 to +17 %, `c6-station-hostfwd` +17.9 % on the EPYC 9V74.
- **`cold` with aligned blocks** (`cold-al`, four CPUs): the best build measured, `p4-hello` -0.2 to -3.7 % and the other four workloads
  5 to 49 % faster than main. But the flag applies to the whole binary and every chip, and it was not measured on the Xtensa chips, on AArch64
  or for size. As the best of several builds it may also owe something to chance. It needs an experiment of its own.

## AArch64

`aarch64.txt` and `aarch64-2.txt`: six `ubuntu-24.04-arm` jobs, main against the branch (arm `h32`: `f07b2394` in the first file, `783aaace`
in the second); `main2` is a second run of main's binary. The AArch64 code generator is untouched, and its memory and helpers moved to
`jit/host.rs`. On the Neoverse-N2 (five jobs) 19 workloads are within -0.6 and +1.0 % (A/A -0.3 to +0.4 %), and `p4-hello` is +1.8 %, slower in
all 41 pairs. With aligned blocks main and the branch are +0.6 and +0.7 % there, so it is layout too. On the Neoverse-V3 (one job) all are
within -2.6 and +1.4 %, `p4-hello` -0.9 %. Forcing `flush` inline on AArch64 as well made `p4-hello` 1 % slower.

## Limits

- Shared cloud runners; one or a few jobs per CPU, and which CPU a job gets is GitHub's choice.
- No speed was measured on the C5, which runs the same blocks and code generator.
- No speed was measured on x86-64 macOS. The tests ran there under Rosetta 2, which is no measurement host (EX277).
- Windows keeps the interpreter for the RISC-V chips: another calling convention.
- Raw runner logs are not kept here. The sample files hold every user time; the per-run hashes are in `identity.txt` only
  for the census runs.

## Reproduce

```sh
tools/fetch-rom-elfs.sh roms && tools/fetch-p4-firmware.sh
python3 docs/evidence/rv32-jit-x64/bench.py --roms roms --fw web/wasm/fw/public --images <dir of <example>-<chip>/build> \
  --arm main=<main>/esp32sim --arm nojit=<branch>/esp32sim,RV32_JIT=0 --arm h32=<branch>/esp32sim --rounds 7 > raw.txt
python3 docs/evidence/rv32-jit-x64/table.py raw.txt             # put `# <CPU model>` on its first line
python3 docs/evidence/rv32-jit-x64/mutate.py $PWD <work dir>    # the mutants
```

`http_request` was built with `CONFIG_EXAMPLE_CONNECT_WIFI=y`, `CONFIG_EXAMPLE_CONNECT_IPV6=n` and the network name and
password in `bench.py`; the others as shipped. The `gatt_server` ELFs, read for symbols only, were stripped of debug
information. SHA-256 of the images: `inputs.sha256`.
