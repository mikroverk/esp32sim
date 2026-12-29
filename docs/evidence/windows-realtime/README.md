# EX284: a two-chip S3 voice toy at real time on Windows

Base `692b0e7c` plus the uncommitted change this receipt arrives with. Host: Intel i9-12900, Windows 11, Rust 1.100.1,
`--release` (fat LTO, one codegen unit). The desktop was in use; no other load was recorded.

## Workloads

- **Probe:** a speech front-end firmware on one S3, 7.466 emulated s, microphone from a WAV, `--exit-on`.
- **Offline board:** voice master and display slave, two processes, `--uart1-link`, `--net none`, 30 emulated s.
- **Connected board:** the same pair with `--net nat --realtime` against live servers, 60 or 110 emulated s.

The firmwares are private, so neither they nor their hashes are published; the numbers cannot be repeated without them.

## Samples (wall seconds)

| Workload | Build | Samples |
| --- | --- | --- |
| Probe | before exact boundaries (no hooks in this image) | 2.9 |
| Probe | exact boundaries | 2.9, 2.8, 2.9 |
| Probe | exact boundaries, PGO | 2.0, 2.0, 2.0 |
| Offline board | before exact boundaries | 17.7, 17.5 |
| Offline board | exact boundaries | 16.8, 16.3 (alternating with the row above); later 16.8, 17.2 |
| Offline board | exact boundaries, 200 us spin (dropped) | 16.2, 16.9 (alternating with the later pair) |
| Offline board | exact boundaries, PGO | 13.1 |
| Connected, 110 s | before exact boundaries | 158.7 |
| Connected, 60 s | exact boundaries | 63.7 |
| Connected, 110 s | exact boundaries, PGO | 112.0 |

Process CPU (kernel + user, s), offline board, master: before 9.4, 9.0; exact boundaries 7.6, 7.7. Virtual quanta under
`--realtime` (dropped), master: without 10.1, 9.6; with 9.8, 9.6.

One group of four offline runs, started before the new build had finished, was discarded.

## Work checks

Probe: core 0 44656828, core 1 493727674 instructions in every run. Offline board: master core 1 42990831, slave
679809783 and 869269522 in every run; master core 0 one of 253419212, 253419216, 253419382, 253419386, 253419552. Builds
from before this change also gave more than one of these values, so the spread is not from it; its cause was not found.
Connected runs differ in work because servers and timing differ.

## Profile of the connected master before exact boundaries

Linux `perf` (WSL 2, same host, 50 emulated s, 499 Hz, 25 K samples): `Cpu::run` 26.4 %, `run_unmodeled` 13.7 %,
`function_hook` 7.2 %, `hash_one` 7.0 %, `tick_impl` 3.2 %, SipHash `write` 1.6 %.

## PGO

`python tools/pgo-build.py TRAIN...` builds with `-Cprofile-generate`, runs TRAIN with the emulator in `ESP32SIM_EXE`,
merges and rebuilds with `-Cprofile-use`. The samples above come from the same steps done by hand, trained on one offline
board run and one probe run.

## Public demos against main

Main `7b6559d7` against this change (with the FP fixes it is stacked on), same host, plain `cargo build --release`, no PGO,
`--no-dump`, output piped. User CPU seconds: median (range). Instruction counts per core and stdout SHA-256 were identical in
every run. "EcoQoS" starts both builds as Windows does, windowless, so only this change lifts the throttling (5 rounds of
seven builds, order reversed every round). "Full speed" lifts it for both from the harness (7 rounds of six builds).

| Demo (emulated s) | EcoQoS, main | EcoQoS, change | Full speed, main | Full speed, change |
| --- | --- | --- | --- | --- |
| S3 `hello` (120) | 3.250 (3.141-3.375) | 1.250 (1.141-1.328) | 1.359 (1.328-1.406) | 1.266 (1.172-1.312) |
| `c3-hello` (30) | 7.156 (7.078-7.297) | 3.922 (3.750-4.016) | 3.891 (3.797-4.141) | 3.906 (3.719-4.078) |
| `c6-hello` (30) | 4.328 (4.234-4.562) | 2.094 (2.000-2.141) | 2.188 (2.141-2.219) | 2.094 (1.953-2.203) |
| pocket-tank (2) | 16.000 (15.766-16.375) | 2.750 (2.609-2.906) | 5.125 (4.453-5.188) | 2.766 (2.609-2.922) |

The RISC-V chips have no JIT on this host: their gain is EcoQoS alone. Windows' CPU times have a 15.6 ms resolution.
All samples above predate two later changes: the merge with EX280, and dropping the machine's own search of the boundary
pcs on a bloom hit, which EX280 made redundant.

## AArch64, measured by the reviewer of #537

Apple silicon, alternating rounds, guest instruction counts and console hashes identical. Medians against the base; the raw
samples were not published. Exact boundaries with the machine's search, against main `7b6559d7`, 9 rounds, load about 10:

| Demo (emulated s) | User time | Host instructions | Cycles |
| --- | --- | --- | --- |
| S3 `--ble` candle (60) | -14.7 % | -10.6 % | -15.4 % |
| S3 `hello` (300) | +0.3 % | +0.5 % | +2.6 % (slower in 6 of 9) |
| `c6-hello` (30) | -0.5 % | 0.0 % | -1.1 % |

On top of #507 (EX280), 11 rounds, load about 5, user time:

| Variant | S3 `hello` | S3 `--ble` candle |
| --- | --- | --- |
| with the machine's search | +2.6 % (cycles higher in 10 of 11) | -11.1 % |
| without it (kept) | +0.3 % (5 of 11) | -12.5 % |
