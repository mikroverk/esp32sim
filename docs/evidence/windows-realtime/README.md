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
