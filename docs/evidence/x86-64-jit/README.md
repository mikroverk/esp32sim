# EX277: the Xtensa JIT on x86-64

**In short:** with the default threshold of 32 entries (below), x86-64 runs the classic ESP32 and S3
workloads with 4–29% less CPU than main on five GitHub runner CPUs, with identical results.

Before this change the Xtensa block compiler (`xtensa-lx7/src/jit`) had AArch64 and WebAssembly
backends; on x86-64 hosts, which include GitHub's `ubuntu-latest` runners, the classic ESP32 and
the S3 ran the block interpreter only. This adds an x86-64 emitter (`jit/x64.rs`) that mirrors the
AArch64 one, an x86-64 encoder (`emu-core/src/jit_x64.rs`) and moves the code both backends share
into `jit/host.rs`.

## Correctness

- **Encoder:** every encoding was compared with clang's assembler (Apple clang, `--target=x86_64-unknown-linux-gnu`,
  Intel syntax). `external_encodings_match_clang` regenerates the fixture;
  `encodings_match_fixture` checks it on every run: 244 instructions, all identical.
- **Differential tests** (`xtensa-lx7/tests/jit_differential.rs`), native code against the block
  interpreter, with the TLB mapped, unmapped, and with the bus ending every block. They compare
  address registers, pc, window, ps, sar, loop registers, br, exccause, excvaddr, ccount, epc,
  instruction count, every trap, data memory and page write versions.
  - **Random programs:** 400 programs over 105 instructions (the 103 the emitters compile, RETW
    included, plus RSR and WSR, which go to the interpreter), 462,909 instructions per architecture.
  - **Edge sweep:** every pair of 10 edge operands, six shift amounts for the variable shifts, and
    loads and stores at each page boundary of the mapped data.
  - Both tests pass on AArch64 (native, Apple M-series) and on x86-64 (the same Mac, x86_64-apple-darwin under Rosetta 2).
- **Mutants:** eight deliberate faults were put in the x86-64 emitter: SLL out-of-range select,
  SRC shift mask, QUOS by −1, BBC condition, store page-edge bound, NSAU of 0, MOVLTZ condition,
  TLB lower bound. The tests kill the seven that change behaviour. The survivor sends `addr == lo`
  to the slow path, which gives the same result (only speed changes).
- **Goldens:** `cargo test --release -p esp32sim --test goldens -- --include-ignored --skip external_`
  passed (53 tests) for `x86_64-apple-darwin` under Rosetta 2 with the JIT on by default. CI's x86
  `test` job runs the same goldens on Linux x86-64.
- Existing `jit_divide`, `jit_memory`, `jit_retw` and `semantics` tests now also run on x86-64 and pass.

## Speed (GitHub `ubuntu-latest`)

Host: AMD EPYC 9V74, 4 vCPUs, Linux x86-64, rustc 1.100.1, `cargo build --release`. Base main
`09d66784`, branch commit `396a5ed4`. Command:
`docs/evidence/x86-64-jit/bench.sh ../main/target/release/esp32sim target/release/esp32sim 5`.
There were five rounds, each running main, branch `--no-jit` and branch JIT in that order. User
CPU seconds, median of 5:

| workload | main | `--no-jit` | JIT | JIT vs main |
|---|---|---|---|---|
| classic hello_world, 30 emulated s (21.1M insns) | 0.32 | 0.32 | 0.28 | −12.5% |
| classic T-Display MicroPython v1.29.0, 8 s (137.4M insns) | 2.18 | 2.16 | 1.90 | −12.8% |
| classic Wi-Fi softAP + station, 6 s (51.5M insns) | 0.85 | 0.83 | 0.62 | −27.1% |
| S3 hello_world, 30 s (18.7M insns) | 0.54 | 0.56 | 0.50 | −7.4% |

All 15 runs of each workload give the same instruction counts and the same console SHA-256 prefix.
Every run is in [results.txt](results.txt). The JIT compiles every block it decodes (16,432 to
43,712 blocks, 13 to 32 MB of code). Compile time is included in the JIT column.

Inputs, from `tools/fetch-demo-assets.sh --no-linux` or committed under `web/wasm/fw/` (SHA-256):

| file | SHA-256 |
|---|---|
| `esp32_rev300_rom.elf` | 920b70635440517866aab2230964a570d2cf2b676658d93c52fbac108c1cca31 |
| `esp32s3_rev0_rom.elf` | c0ce0f338d1de1bdc6efbef1591779a2a42c1ab7d759d3c6ae8ae63a7dd34cfd |
| `ESP32_GENERIC-20260824-v1.29.0.bin` | e67ad6015a0a504c1fec9aa9bbf589d0432ed28e62546f4f8dd8a147f8bd95f6 |
| `public/tdisplay-vfs.bin` | d31b091077b6ce8082a401da6d14e3ea0f70ad735e4d359773959ecdd7d22278 |
| `public/classic-hello-bootloader.bin` | faa4ac0961a9ec6c02d865c874c82bfe0a01225491b89d54fe4b7393f712be2a |
| `public/classic-hello-ptable.bin` | 7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820 |
| `public/classic-hello_world.bin` | fa4307fe9545e6599155ac38ad61205946b3f56e92890ad10a69c1592e120cdd |
| `public/classic-softap-bootloader.bin` | 9e63604f9601cfd49fbeed2deb5da27a9f6a96459d31d601b493bb108b28df93 |
| `public/classic-softap-ptable.bin` | 7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820 |
| `public/classic-wifi_softap.bin` | af19a316afca45afda4a9f6acde35beb516fee1b751101e04c86448bc5638af8 |
| `public/hello-bootloader.bin` | 7efecb4df4463ece11ab286068a505ecd174f66fd4aacc53d887fcb9c18f0579 |
| `public/hello-ptable.bin` | 7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820 |
| `public/hello_world.bin` | d9142e72453e8b71f6903f4dd869a4ee09c34d94cfafcb4f4309f8d2bf9040c9 |

`results.txt` is the 60 result lines of one GitHub Actions run on the contributor's fork, whose
workflow ran the loop now in `bench.sh` inline (before the `rc=` column was added). That log is
not part of this repository; its SHA-256 is
4f371970454c260085b9448cca645dbafe4b799c8dce10b254607c81d6d5054a.

## A second runner: Intel, and slower on classic hello

A later run of the same kind on another `ubuntu-latest` runner, an Intel Xeon 6975P-C with
4 vCPUs, measured only the classic hello_world, at 3 and 30 emulated seconds. It used branch
commit `292c6c0a` against main `09d66784`, with five alternating rounds. User CPU seconds, median:

| workload | main | `--no-jit` | JIT | JIT vs main |
|---|---|---|---|---|
| classic hello_world, 3 s | 0.06 | 0.06 | 0.06 | below the 10 ms resolution |
| classic hello_world, 30 s | 0.25 | 0.25 | 0.27 | **+8%** |

On this host the JIT is slower on the one workload with a long run: 0.27–0.28 s against 0.25 s in
all five rounds. The instruction counts are identical in all 30 runs. That workflow's loop differed from
`bench.sh`: it ran only `hello3` and `hello30` and recorded neither a console hash (`out=`) nor
the exit status (`rc=`), so the console was not compared on this host. The runs are in
[intel-hello.txt](intel-hello.txt), from a log with SHA-256
10b32fe36b7bbd27359963aa17c16ff0e7f261a8633c77da8816160c3baa86f1. Most of this image's 16,432
blocks are boot code that runs once, and the JIT compiles every block it decodes, so compile time
is the likely cause. That is a hypothesis: it was not profiled. The T-Display, softAP and S3
workloads were not run on this host. GitHub assigns either CPU to `ubuntu-latest`, so a CI run may
get either result.

## Compile at the 32nd entry on x86-64 (`XTENSA_JIT_HOT`)

The results above compile every block as it is decoded. Branch commits `e26d6e48` and
`29fd421b` add `XTENSA_JIT_HOT=N`, which compiles a block at its Nth entry (a resumed
continuation after a budget cut counts). The RV32 JIT does the same with `RV32_JIT_HOT`: EX269
adopted 32 whole runs for its native regions. EX137 measured 32 against 8 for the WASM regions,
and 8 was 2% slower. What differs here: a new backend, and blocks rather than regions. The default is 32 on x86-64 and 0 on AArch64, which stays unchanged.
Two GitHub Actions runs on the contributor's fork measured it against main `09d66784`. Both gave
the same instruction counts and console in every run (800 runs in B, all with `rc=0`). The values
are in [hot-thresholds.txt](hot-thresholds.txt). The logs are not in this repository; their
SHA-256 are below.

- **Run A:** four jobs, all on AMD EPYC 7763. Thresholds 0, 8, 32 and 128 against main and
  `--no-jit` on `bench.sh`'s workloads plus the classic hello at 3 s (10 runs per value), and the
  goldens test's wall time. 8, 32 and 128 are within 2% of each other and all beat 0. The goldens
  took about 163 s (main), 162 s (h0) and 160 s (h32): their time is spent elsewhere.
- **Run B:** ten jobs on five CPUs, threshold 0 and 32 against main and `--no-jit`. User CPU
  seconds, median, change against main:

| CPU (jobs) | classic hello 30 s, h0 / h32 | T-Display 8 s | softAP 6 s | S3 hello 30 s |
|---|---|---|---|---|
| AMD EPYC 7763 (4) | −7% / −14% | −7% / −10% | −24% / −27% | −8% / −11% |
| AMD EPYC 9V45 (2) | −9% / −18% | −9% / −11% | −19% / −24% | −3% / −4% |
| AMD EPYC 9V74 (2) | −12% / −22% | −14% / −17% | −27% / −29% | −7% / −11% |
| Intel Xeon 6973P-C (1) | **+16%** / −4% | −6% / −9% | −15% / −20% | −2% / −7% |
| Intel Xeon 6975P-C (1) | **+8%** / −4% | −9% / −12% | −15% / −20% | −2% / −7% |

With 32, the JIT is at least as fast as main on every workload and CPU, −4% to −29%. On the Intel
hosts' classic hello the margin is one 10 ms timer tick (0.24 against 0.25 s), but it holds in every
round. The JIT also compiles 4–7 times fewer blocks (classic hello: 2,848 instead of 16,432). This confirms the hypothesis about the
Intel loss above: compiling every block at once costs more there than it gains on boot code that
runs once.

`--no-jit` on x86-64 is 0–4% slower than main in run B (one +12%, S3 hello on the 9V45). On main
the x86-64 build compiled the JIT out, and now `--no-jit` checks it at run time, which is what
AArch64 already pays. In both runs the main and `--no-jit` arms ran with `XTENSA_JIT_HOT=0`. With
the default of 32, `--no-jit` also evaluates `code == NONE && jit_active()` once per block run and
allocates the 256 KiB run counters per core; that was not measured.

The lazy path is covered by `late_compiled_native_code_matches_the_interpreter`, but no test fills
the code cache, so the flush after a short cache (`warm` → `short` → `run_block_inner`) is not
executed by any test.

On AArch64 (Apple M-series, load average about 4) main and `29fd421b` (threshold 0) took 0.20 /
0.20 s (classic hello), 1.26 / 1.27 s (T-Display) and 0.37 / 0.37 s (S3 hello), with identical
instructions and console: [aarch64-neutral-hot.txt](aarch64-neutral-hot.txt). pocket-tank (S3,
`waveshare-amoled18-v2`, 16 MB flash, 8 MB PSRAM; a flash image of the committed bootloader at 0x0,
partition table at 0x8000, app at 0x10000 and `tools/fetch-pocket-tank.sh`'s model, SHA-256
b200bf87c78dc85c4d727f68941ac0b83cced9827037cc169cd2122d71002c2a, at 0x290000; 10 emulated
seconds, five alternating rounds, load average about 3) took 15.00 s on main `09d66784` and 14.91 s
on the branch at `29fd421b` (AArch64 code identical up to `b4a57a16`), with identical instructions and console in 10/10 runs:
[aarch64-pocket-tank.txt](aarch64-pocket-tank.txt). A threshold of 32
there measured −1% to −8% in one noisy local run. It is not adopted here.

Log SHA-256, run A (four jobs): 2b72455606a21d02057d122bcdbb8140e360de91ce5175e486c9c32473636da1,
07e7f9020971f697ba34b742367944a8f36a6cb88418651d83e6b0c923f4b04e,
c019550a6981c25b4488222e42ef3b184738524fbc88ac1f6f8880d8da62222e,
a0ad8118b161a2f5a6b74b4c1c725a6583ea73f3ebc2cd48da0be4a0dcaf3352; run B:
3993ddfcb4894e92d2e40643b16a6f0340caba3e5e5ca5592d91153b34e93c37.

## Review: the threshold's cost on AArch64, and three test gaps (`42b32439`)

**AArch64 cost.** A reviewer measured S3 hello on AArch64 (threshold off there) 3.4–6% slower than
main over 300 emulated seconds. Host instructions grew only 0.3%. The cost was traced to the two
per-block tests the lazy path added (`short` in `run_block_inner`, `hot != 0` before `warm`).
Gating both on the backend's constant `jit::HOT != 0` (`block::LAZY`) brought it back to main.

That is what this branch now does. The lazy path is built only on x86-64, and `XTENSA_JIT_HOT` is
x86-64-only. Measured again, main `09d66784` against the branch at `42b32439` on an Apple M-series Mac, native,
S3 hello at 300 emulated seconds, five alternating rounds, load average 7–9:

| | user s, median [range] | host instructions, median |
|---|---|---|
| main | 3.91 [3.77–3.93] | 70.10 G |
| branch | 3.81 [3.66–3.87] | 70.12 G |

The branch was faster or equal in 4 of 5 rounds, with identical guest instructions and console in
all 10 runs: [aarch64-s3-hello-300.txt](aarch64-s3-hello-300.txt). The load was high, so the
difference is within noise; what the table shows is that the earlier +3–6% is gone.

**The code cache is unmapped.** `CodeCache` had no `Drop`, so every `Cpu` kept its 256 MB
reservation and the pages it wrote. The edge-operand sweep reached a 1.58 GB peak footprint. With
`munmap` in `Drop`, the `jit_differential` binary peaks at about 16 MB on AArch64. On x86-64
macOS the mapping is kept (`696dc052`). The reviewer found that under Rosetta 2 the x86-64
`jit_differential` binary failed when its tests ran in parallel: of three runs, one had 1 failure,
one had 3, and one ended in a SIGBUS. It passed with `--test-threads=1`, and it passed in parallel
without the `munmap`. Six parallel runs here (2 and 4 threads) passed with the `munmap`, so the
failure is intermittent. Its cause is not established; Rosetta's translation cache is the likely
one. Intel Macs are the only other hosts that keep the mapping. The goldens and test counts
reported under Rosetta 2 above predate the `munmap`.

**Tests added:**
- `jit_memory::read_only_mapping_sends_stores_to_the_bus`: a TLB entry with `writable: 0`, and a
  bus that refuses the store.
- `jit_differential::native_code_ends_the_block_where_a_device_asks`: a block break raised by an
  access to a device word and cleared at the next block, with every `run_block` call's result and
  pc compared. LSI and SSI were added to the instruction pool so a break is also raised from
  inside `h_exec`.

These kill the reviewer's three surviving mutants on x86-64 (store ignoring `writable`, break
ignored after a load/store helper, break ignored after `h_exec`) and the matching ones on AArch64.

## AArch64 unchanged

The AArch64 backend's helpers, code cache and `run` moved into `host.rs`. To check that the move
cost nothing, main `09d66784` was compared with this branch (`292c6c0a`) on an Apple M-series Mac
(macOS, AArch64 native, JIT on). The runs were alternated, five rounds each, with load average
2.7–3.3; the workloads were `bench.sh`'s, with the classic softAP left out. User CPU seconds,
median:

| workload | main | branch |
|---|---|---|
| classic hello_world, 30 s | 0.19 | 0.19 |
| classic T-Display MicroPython, 8 s | 1.25 | 1.25 |
| S3 hello_world, 30 s | 0.36 | 0.36 |

The instruction counts and the console SHA-256 are identical in all 30 runs. Every run is in
[aarch64-neutral.txt](aarch64-neutral.txt). pocket-tank was not measured.

## Limits

- **Two runners, one run each.** On the AMD runner, max − min within an arm is 0–7% of the
  median (see results.txt). Shared cloud vCPUs are noisy. The only A/A comparison is main against
  `--no-jit`, whose medians differ by −2.4% to +3.7%; S3 hello `--no-jit` was slower than main in
  5/5 rounds. On the Intel runner only classic hello was measured, and the JIT lost there.
- **Rosetta 2 is not a measurement host for this backend.** On an Apple M-series Mac the
  x86_64-apple-darwin build was 2.5x slower with the JIT (T-Display 6.1–7.1 s against 2.4–2.7 s with
  `--no-jit`), because Rosetta translates every block of generated x86 code again. The native
  AArch64 JIT on the same Mac took 1.32 s against 1.80 s, and its code size is the same order
  (30.2 MB against 32.1 MB on x86-64).
- **Windows is not supported.** It uses a different calling convention, so it keeps the block interpreter.
- **RV32 chips are unchanged.** The C3, C6, P4 and S31 RV32 JIT has no x86-64 backend.
- **Fewer pinned registers.** x86-64 has six callee-saved registers against AArch64's ten, so
  `cpu.lend` is compared in memory on every fall-through instruction and the page-version pointer is
  read from the stack on stores.
