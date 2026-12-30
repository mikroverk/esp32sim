# Virtual quanta on the classic ESP32

Base: upstream `60e94fc3`. [EX285](../../experiments.md#ex285).

`run_unmodeled` interleaves the classic ESP32's cores in quanta of 64 instructions and closes a round after
each. Mostly one core is busy and the other sleeps, so the cut interleaves nothing. The browser S3 runs such a core over many
quanta and closes the rounds afterwards ([EX133](../../experiments.md#ex133)). This receipt measures how often the
classic chip is in that state and what the same thing saves there, natively.

## Workloads

The five classic workloads of [classic-fast-mem](../classic-fast-mem/README.md) (EX282): its `build.sh`,
`build-arduino.sh`, `wl.sh`, `run.sh` and `inputs.sha256` apply unchanged. crypto is mbedTLS in software for 2 emulated
seconds, gatt is `gatt_server` with a write every 2 ms for 10 s, busy an Arduino `loop()` that polls GPIO for 1 s, http
is `http_request` over the emulated Wi-Fi for 20 s, hello the repository's demo for 30 s.

## What main does

`census.patch` counts the rounds by which cores are busy (`census.txt`):

| | rounds with a busy core | one core busy | of those, rounds with a register access |
|---|---:|---:|---:|
| crypto | 4,950,464 | 99.8 % | 0.5 % |
| gatt | 1,245,793 | 98.3 % | 19.7 % |
| busy | 3,630,021 | 99.0 % | 78.1 % |
| http | 974,277 | 98.1 % | 13.9 % |
| hello | 316,424 | 95.1 % | 21.0 % |

`split-x64.txt` is the CPU split on the x86-64 host. The time per round goes mostly to block dispatch, which every
cut restarts, and to guest code; the round loop, the interrupt lines and the device ticks follow.

## The change

- `SocBus::can_run_ahead` and `run_ahead_limit` let a bus take part in virtual quanta alone. `can_defer` would also
  admit round batches (EX177) and the modeled path's solo batches (EX139).
- The classic limit is `next_deadline`, the Wi-Fi link's next time (`StationLink::quiet_until`, EX283) and, while an LEDC
  channel has a duty update pending or fades, its timer's next wrap (`Ledc::next_duty`). It is 0
  while I2S DMA, MCPWM, the RTC watchdog, deep sleep or a queued Wi-Fi frame is live, with a board on the UART pins that names no
  deadline, and with a board on the pins for the round after an LEDC duty changed, in which the board sees it.
- A board's bytes go into the UART after the devices have the time of the tick, not before: the receive timeout of a
  new byte began with the time of the whole run. This moves the timeout by one round when rounds are single, too.
- The bounds of `vq_quanta` are in CPU cycles, also at 80 and 160 MHz. The console drain is one more bound, because
  `--exit-on` ends a run there.
- A register access stops the run in front of its instruction. The bus refuses it (`Bus::refuses_deferred`), in the branch that
  already tells a register from memory, so the JIT's memory helpers and inline accesses have no new test. An instruction
  that compiled code hands to the interpreter is asked first, if it can access memory (`h_exec_mem`).
- A run stops in front of a VHCI hook: the controller reads the clock.
- The run is out of line for the classic chip only. Its busy loop took 1.4 % more host instructions with a second copy of the
  dispatch in the scheduling loop, the S3's idle loop 1.1 % more host instructions with the call in it. The search for the
  limit stays in the loop and has to be small there: with the wrap of a duty update computed in it busy took 2.1 % more host
  instructions than main on x86-64, with that out of line and only while an update is due 1.2 % (`limit-placement.txt`).
- Native builds close the completed rounds in one step. The device time of the run is delivered there, so no device ever holds
  time the host could see as missing. The browser build closes them one by one, as before (EX177's fold s2 measured
  1.27 % slower there).

The classic browser build keeps single rounds: its memory path is another one and is not measured.

## Result

Native builds of `60e94fc3` and `0295b2cf` with rustc 1.100.1. "In pairs" is the median over the rounds of the branch
against main in the same round (`paired.py`); "slower" counts the rounds in which the branch used more user CPU. `rounds` is
the branch with `rounds-one-by-one.patch`, so virtual quanta without the single closing step.

M2 Pro, nine alternating rounds, load 7 to 14 from other work (`pairs-m2.txt`):

| classic ESP32 | main, user s | branch | in pairs | host cycles | host instructions | slower | `rounds`, in pairs |
|---|---:|---:|---:|---:|---:|---:|---:|
| crypto, 2 s | 1.74 | 1.41 | −19.3 % | −19.7 % | −15.0 % | 0/9 | −14.0 % |
| http, 20 s | 0.54 | 0.49 | −5.9 % | −7.0 % | −7.1 % | 2/9 | −3.6 % |
| hello, 30 s | 0.20 | 0.18 | −10.5 % | −7.6 % | −3.6 % | 0/9 | −5.3 % |
| busy, 1 s | 1.72 | 1.72 | −1.6 % | −1.5 % | −0.1 % | 3/9 | +3.1 % |
| gatt, 10 s | 1.02 | 0.95 | +1.0 % | +2.7 % | +0.3 % | 5/9 | +1.1 % |

busy and gatt are not resolved from zero. 21 more rounds of the two on `811703ac`, the commit before
(`pairs-m2-near-zero.txt`), gave −0.6 % and −2.0 % in pairs, slower in 9 and 7 of 21; the medians of all runs differ by
+2.3 % and +2.8 %, because the load moved between rounds. `paired.py` was written after those were seen, so both are given.

x86-64, a Core i5-7200U under Linux, seven alternating rounds (`pairs-x64.txt`, `pairs-linux.sh`). The host is shared, so a round counts only
if other processes used less than 0.35 cores in each of its runs; two were refused and repeated:

| classic ESP32 | main, user s | branch | in pairs | host cycles | host instructions | slower | `rounds`, in pairs |
|---|---:|---:|---:|---:|---:|---:|---:|
| crypto, 2 s | 4.34 | 3.41 | −21.4 % | −21.3 % | −13.8 % | 0/7 | −15.1 % |
| http, 20 s | 1.28 | 1.16 | −9.6 % | −9.6 % | −6.5 % | 0/7 | −6.7 % |
| hello, 30 s | 0.44 | 0.42 | −3.9 % | −3.7 % | −2.4 % | 0/7 | −2.0 % |
| busy, 1 s | 4.14 | 4.08 | −1.4 % | −1.2 % | +0.9 % | 3/7 | −2.0 % |
| gatt, 10 s | 2.39 | 2.37 | −0.9 % | −0.8 % | +1.3 % | 1/7 | +0.5 % |

- busy and gatt took more host instructions here but not more time; for the merged branch see below. Without the single closing step gatt takes 4.0 % more and was slower in 6 of 7,
  which is why native builds have it.
- The limit was first 0.10 cores, which refused every round, and was raised before any was accepted. `pairs-x64-partial.txt` has the stopped
  attempts: /proc/stat, read at once after a 0.45 s run, showed 0.00 or about 1.2 foreign cores for hello, so the script now pauses first.
  What they hold agrees with the table (crypto −18.7 % to −22.3 % in five rounds).
- `pairs-x64-loaded.txt` is a set of `4f348360` without a limit on a busy host: main's own gatt runs took 2.4 to 4.0 s. Only its host
  instructions can be used, and they are the same.

Other chips on the M2 Pro (`pairs-others.txt`), which do not use this natively:

| | rounds | in pairs | host cycles | host instructions | slower |
|---|---:|---:|---:|---:|---:|
| S3 hello | 15 | 0.0 % | +0.4 % | −0.3 % | 7/15 |
| S3 pocket-tank | 15 | −1.0 % | −0.6 % | −0.2 % | 4/15 |
| S3 gatt | 15 | −1.6 % | −1.7 % | −0.3 % | 1/15 |
| S3 crypto | 9 | −1.8 % | −1.7 % | −0.4 % | 0/9 |
| C3 hello | 9 | 0.0 % | −0.3 % | 0.0 % | 1/9 |
| C6 hello | 9 | 0.0 % | +0.9 % | +0.1 % | 1/9 |
| P4 hello | 9 | +0.3 % | +0.5 % | 0.0 % | 5/9 |
| S31 hello | 9 | +0.8 % | +0.4 % | 0.0 % | 6/9 |

The first three rows are `pairs-null.txt`, which has a second build of main (`main-again`) as a control: it read 0.0 % on all three,
slower in 6 or 7 of 15. The run was added because pocket-tank had read +1.4 %, slower in 7 of 9, in `pairs-others.txt`.

The browser module (`pairs-wasm.txt`, seven rounds of `811703ac`, user CPU of Node; the code section of `0295b2cf`'s module is the same): S3 panel −1.0 %, S3 orrery +0.4 %, classic T-Display
−0.2 % in pairs, host instructions within 0.1 %.

## After the review and the merge with #537

The review of #542 found two cases in which a run differed from single rounds (a board's byte, a PWM duty), and #537 changed the
x86-64 JIT on main. `1ff3f577` (the fixes on the merge of `4c1fbc68`) against `4c1fbc68`, rustc 1.100.1, nine rounds on the i5-7200U with the same
gate (`pairs-merged-x64.txt`):

| classic ESP32 | main, user s | branch | in pairs | host instructions | slower |
|---|---:|---:|---:|---:|---:|
| crypto, 2 s | 4.10 | 3.24 | −21.0 % | −14.6 % | 0/9 |
| http, 20 s | 1.21 | 1.10 | −9.3 % | −7.1 % | 0/9 |
| hello, 30 s | 0.40 | 0.39 | −3.7 % | −2.8 % | 0/9 |
| busy, 1 s | 3.78 | 3.86 | +2.1 % | +1.2 % | 7/9 |
| gatt, 10 s | 1.72 | 1.60 | −7.2 % | −4.0 % | 0/9 |

busy is about 2 % slower here now; its extra host instructions are there with `ESP32SIM_VQ=1` as well, so they come from the code of the
loops, not from the attempts. The M2 Pro was too busy for times (load 26 to 52). Its host instructions, three rounds (`pairs-merged-m2.txt`):
crypto −14.6 %, http −6.8 %, hello −3.0 %, busy +1.0 %, gatt −3.0 %; S3 hello −1.1 %, S3 gatt −0.5 %, C3, C6, P4 and S31 hello within 0.1 %.

## After the merge with #544

#544 ([EX287](../../experiments.md#ex287)) lets the core go from block to block within one call. That is on main and in the runs here alike, so
it was timed again: `df21f5be` against main `b198e6ee`, same host, compiler, gate and nine rounds (`pairs-544-x64.txt`):

| classic ESP32 | main, user s | branch | in pairs | host instructions | slower |
|---|---:|---:|---:|---:|---:|
| crypto, 2 s | 3.85 | 2.87 | −25.4 % | −19.5 % | 0/9 |
| http, 20 s | 1.16 | 1.04 | −11.0 % | −8.7 % | 0/9 |
| hello, 30 s | 0.38 | 0.36 | −5.3 % | −4.9 % | 0/9 |
| busy, 1 s | 3.50 | 3.59 | +2.3 % | +0.8 % | 8/9 |
| gatt, 10 s | 1.62 | 1.45 | −10.9 % | −8.0 % | 0/9 |

With `ESP32SIM_VQ=1` busy still takes 0.7 % more host instructions than main (30.174 G against 29.960 G), so nearly all of its extra
is again in the code of the loops.

`same-544-x64.txt` compares the full output of the two on this host: ten classic runs and S3 hello. The runs with `--no-jit` are identical.
With the JIT one host figure differs, the number of compiled blocks (0.1 % to 0.4 % fewer): x86-64 compiles a block at its
32nd entry, and AArch64 as it is decoded, so the comparisons on the M2 do not show it.

## Rejected on the way

- **Lazy device time alone** (`rejected-lazy.txt`): a probe that kept single rounds and collected device time in the bus. x86-64, six
  rounds, load 7 to 9: crypto took less time (−8.7 %, host instructions −5.6 %), gatt and http were slower in 6 of 6 each. The medians, +7.2 % and
  +4.4 %, are not reliable in size: main's own gatt runs differed by half, and host instructions read −1.5 % and +0.3 %.
- **The run inlined in the loop** (`rejected-inlined.txt`): host instructions +1.4 % in busy and +2.5 % in gatt, against −0.1 % and +0.1 % out
  of line. Its user CPU in busy, +1.2 % in five rounds, is not resolved.
- **The call in every chip's loop** (`rejected-called.txt`): S3 hello +1.1 % host instructions in each of 14 rounds.
- **A test in each memory helper**, about +3 % in busy, and **the loop's count passed by value**, no change for S3 hello, were short runs
  whose samples were not kept.

## Exactness

Guest instructions, exceptions, interrupts, the console and the `[irq]` table are those of main in every run of every
file here. `same.sh` compares stdout and stderr of one run each, but for wall-clock figures and the size of the compiled
code (0.5 % to 0.7 % larger: a refusal passes the bus to the fault helper), so also the times of the `[ble]`,
`[script]` and Wi-Fi lines (`same.txt`, and `same-merged.txt` for `1ff3f577` against `4c1fbc68`, both identical; after #544 see above): the five workloads with `--no-jit`; crypto, gatt, gatt with `--debug ble`, http with
`--debug wifi-frames` and the T-Display sketch with the JIT; and hello on the S3, C3, C6, P4 and S31, the S3's crypto, gatt,
busy and http, and pocket-tank. No golden changed.

`esp32/tests/virtual_quanta.rs`, `esp32/src/ble.rs`, `xtensa-lx7/tests/jit_deferral.rs` and `cli/tests/socket_board.rs`
compare runs over several quanta with single rounds: a timer alarm and a CCOMPARE of either core inside a run, an
interrupt for the sleeping core, register accesses of every width on both buses, DMA into memory the core polls, a
byte from a board with its receive timeout, a PWM update and fades as the pin and as a board see them, a
VHCI hook, a script event, the limits, observers, real-time and web pacing, the devices without a deadline and the turns of the
socket board. `mutants.txt`: `mutate.py` removes each guard in turn, and a test fails for 24 of 24.

## Limits

- The gain is that of a lone core that computes. A core that reads registers often gains nothing: busy does so in
  78 % of its rounds, and gatt adds VHCI hooks. The attempts cost host instructions there; `vq_penalty` (EX144) keeps them rare.
- An app that leaves the RTC watchdog on, streams I2S, runs MCPWM or holds a NAT flow open keeps single rounds meanwhile.
- The S3's native runs still go to the interpreter, so its native default stays 1.
- The idle skip (EX274) uses `next_deadline` alone, on main and here: with both cores asleep and no interrupt for it, a new
  LEDC duty reaches its pin at the next thing that is named, not at its wrap.
