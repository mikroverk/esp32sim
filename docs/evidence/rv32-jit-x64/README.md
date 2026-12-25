# EX285: the RV32 JIT on x86-64

**In short:** on x86-64 Linux the C3, C6, P4 and S31 now compile their hot blocks to native code. CoreMark
runs 1.6 to 2.4 times faster than on main, Wi-Fi and BLE images use 14 to 31 % less CPU (with a `--hostfwd` listener 14 % less to 2 % more), and the guest does exactly
the same work. One workload of twenty is about 2 % slower on two of four CPUs.

Before this change `riscv-rv32/src/jit.rs` had AArch64 and WebAssembly backends, and x86-64 hosts ran the decoded
blocks through the interpreter. `jit/x64.rs` mirrors the AArch64 emitter; `jit/host.rs` holds the executable memory,
the helper table and the call into compiled code for both.

Main is `60e94fc3`. The backend is `f07b2394`, two more tests are `61bd54f3`, and `783aaace` keeps `Blocks::flush` inline
on x86-64 (see "Code layout"). Speed and identity below are `783aaace`; thresholds, layout and AArch64 are `f07b2394`,
whose emitter is the same; the attribute does not apply on AArch64.

## Correctness

- **Same work on every workload.** `identity.txt`: 20 workloads, five arms each (main, `RV32_JIT=0`, `--no-jit`,
  thresholds 32 and 0), 100 runs on x86-64 Linux. Both trees carry `census.patch`, which reports the instructions each
  core executed and a hash over the cycle, core, line and instruction count of every interrupt and exception. (The CLI's
  own `insns` counts slept cycles too, so it is the weaker check.) Instructions, trap hash, interrupt and exception
  counts, console SHA-256 and end-of-run report are equal in all five arms of every workload.
- **Every timed run too:** 2,604 runs for the speed table, 7,440 for the thresholds, 1,470 for the layout and 2,754 on
  AArch64 have the same report and console within their workload, all with exit status 0.
- **Differential tests** (`riscv-rv32/tests/blocks_differential.rs`), compiled code against the interpreter, pass on both
  native backends. New: every native instruction on 17 x 17 edge operands, with `rd` equal to either source and x0;
  the six branches on edge operands; loads and stores of every width, sign and alignment on RAM, a device and unmapped
  memory; `jalr` through its own link register; an atomic that rewrites the next instruction of its block.
- **Mutants:** 24 faults in the x86-64 emitter (`mutate.py`, `mutants.txt`). The tests of `f07b2394` killed 22. The two
  survivors, linking before reading the base of `jalr` and no version check after `h_exec`, were real gaps; the last
  two tests above were added for them and kill both.
- **Encoder:** 19 encodings were added to `emu-core/src/jit_x64.rs`; all 263 match clang's assembler.
- **CI** on the contributor's fork at `f07b2394`: the full workflow passed, 2,877 tests on x86-64 and 248 on AArch64.
  Goldens are unchanged and none was regenerated.

## Speed

`bench.py` on GitHub `ubuntu-24.04` runners, rustc 1.101.0. Each job alternates main, the branch with `RV32_JIT=0` and the
branch, 7 rounds (3 for CoreMark and Scintilla), the order rotating every round. Ten jobs were started; three failed to
download the ROMs and measured nothing. Change of the median user time against main:

| workload | AMD EPYC 7763 (1 job) | AMD EPYC 9V45 (1 job) | AMD EPYC 9V74 (1 job) | Intel Xeon 6975P-C (4 jobs) |
|---|---|---|---|---|
| c3-coremark | 20.39 s, -52.2 % | 10.81 s, -53.8 % | 16.45 s, -55.1 % | 12.56 s, -46.2 % |
| c6-coremark | 20.49 s, -58.8 % | 10.08 s, -58.1 % | 15.33 s, -59.1 % | 11.59 s, -50.7 % |
| p4-coremark | 24.55 s, -45.7 % | 13.03 s, -49.2 % | 20.03 s, -47.9 % | 16.62 s, -37.6 % |
| p4-scintilla | 10.77 s, -16.6 % | 5.87 s, -21.9 % | 8.43 s, -13.2 % | 9.11 s, -12.1 % |
| c3-http | 0.51 s, -21.9 % | 0.28 s, -25.5 % | 0.40 s, -24.9 % | 0.33 s, -14.9 % |
| c6-http | 0.60 s, -28.9 % | 0.32 s, -30.1 % | 0.47 s, -30.7 % | 0.39 s, -19.7 % |
| c3-gatt | 0.29 s, -21.4 % | 0.15 s, -21.3 % | 0.22 s, -17.6 % | 0.18 s, -14.0 % |
| c6-gatt | 0.33 s, -25.5 % | 0.16 s, -19.8 % | 0.24 s, -20.0 % | 0.20 s, -17.1 % |
| c3-gatt-flood | 1.66 s, -20.7 % | 0.91 s, -27.6 % | 1.26 s, -20.4 % | 1.08 s, -15.2 % |
| c6-gatt-flood | 1.74 s, -25.2 % | 0.93 s, -26.4 % | 1.28 s, -23.0 % | 1.11 s, -18.5 % |
| c3-wifi-station | 0.46 s, -21.0 % | 0.26 s, -23.4 % | 0.36 s, -23.6 % | 0.30 s, -14.1 % |
| c6-wifi-station | 0.52 s, -26.2 % | 0.28 s, -29.0 % | 0.40 s, -29.5 % | 0.33 s, -17.2 % |
| c3-station-hostfwd | 2.92 s, +1.9 % | 1.57 s, -3.1 % | 2.24 s, -2.7 % | 2.04 s, +2.1 % |
| c6-station-hostfwd | 2.36 s, -13.8 % | 1.00 s, -8.0 % | 1.50 s, -8.0 % | 1.28 s, -6.7 % |
| c3-crypto-tls | 1.46 s, -34.4 % | 0.80 s, -38.6 % | 1.11 s, -36.3 % | 0.92 s, -25.0 % |
| c6-crypto-tls | 0.61 s, -28.1 % | 0.32 s, -28.7 % | 0.47 s, -29.3 % | 0.38 s, -19.2 % |
| c3-hello | 0.17 s, -28.5 % | 0.09 s, -25.8 % | 0.13 s, -26.2 % | 0.10 s, -17.3 % |
| c6-hello | 0.18 s, -31.6 % | 0.09 s, -30.7 % | 0.14 s, -32.6 % | 0.10 s, -21.2 % |
| p4-hello | 32.25 s, -13.6 % | 16.46 s, -2.5 % | 25.84 s, -1.6 % | 31.69 s, -0.8 % |
| s31-mosaico | 9.73 s, -19.6 % | 5.19 s, -18.9 % | 7.46 s, -20.7 % | 6.17 s, -9.3 % |

The seconds are main's. `speed.txt` has every sample; `table.py speed.txt` prints this with the `RV32_JIT=0` arm and the
number of pairs the branch was slower in.

- The JIT was slower than main in no pair of eighteen workloads. `p4-hello`, where the P4 mostly idles, was slower
  in some pairs on two CPUs and faster in the median on all four.
- `c3-station-hostfwd` is +1.9 % on the EPYC 7763 (7 of 7 pairs) and +2.1 % on the Xeon 6975P-C (28 of 28), and faster on
  the other two. A `--hostfwd` listener keeps the 64-cycle idle steps (EX283), so nearly all of that run is the machine
  loop, which this change does not edit; see "Code layout".
- `RV32_JIT=0` is between -14 % and +5 % against main: on main the x86-64 build had no JIT to switch off.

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
  (+1.9 % on the EPYC 9V74 in that run, -1.6 % in the speed run). `c3-station-hostfwd` pays 1 to 2 % on four CPUs.

So `783aaace` restores main's inlining on x86-64 only. This is a property of these builds, not a guarantee: the next
change to the machine loop can move it again.

## AArch64

`aarch64.txt`: three `ubuntu-24.04-arm` jobs (Neoverse-N2), main against `f07b2394`, with a second run of main's binary
as the A/A arm. The AArch64 code generator is untouched, and its memory and helpers moved to `jit/host.rs`. 19 workloads are
within -1.0 and +1.0 % (A/A -0.3 to +0.4 %). `p4-hello` is +1.8 % (27 of 27 pairs); with aligned blocks main and the branch are
+0.6 and +0.7 % there, so it is layout too. The attribute of `783aaace` is x86-64 only: on AArch64 it made `p4-hello` 1 % slower.

## Limits

- Shared cloud runners; one or a few jobs per CPU, and which CPU a job gets is GitHub's choice.
- No speed was measured on x86-64 macOS. The tests ran there under Rosetta 2, which is no measurement host (EX277).
- Windows keeps the interpreter: another calling convention.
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
