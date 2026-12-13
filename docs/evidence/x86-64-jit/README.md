# EX277: the Xtensa JIT on x86-64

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

Inputs (SHA-256): `esp32_rev300_rom.elf` 920b7063…cca31, `esp32s3_rev0_rom.elf` c0ce0f33…34cfd,
`ESP32_GENERIC-20260824-v1.29.0.bin` e67ad601…bd95f6, `public/tdisplay-vfs.bin` d31b0910…d22278,
`public/classic-hello_world.bin` fa4307fe…cc0cdd, `public/classic-wifi_softap.bin` af19a316…438af8,
`public/hello_world.bin` d9142e72…9040c9 (all from `tools/fetch-demo-assets.sh --no-linux` or
committed). The original workflow log, which these lines come from, has SHA-256 4f371970…d5054a.

## Limits

- **One runner, one run.** Within an arm, max − min is 0–7% of the median (see results.txt).
  Shared cloud vCPUs are noisy. The only A/A comparison is main against `--no-jit`, whose medians
  differ by 0–4%.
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
