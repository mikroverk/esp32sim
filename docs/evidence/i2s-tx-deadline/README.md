# EX134: a transmitting I2S controller sleeps until its next frame

**In short:** S3 firmware that plays audio is flushed at each audio frame instead of every 256 cycles.
ORRERY, a synthesizer, takes 12.9% less native user CPU and 9.4% fewer host instructions. Firmware
without audio does the same work: S3 hello takes −0.1% CPU cycles and pocket-tank +0.6%.

While I2S TX ran, `cadence_active` held device ticks to `MAX_TICK_DEFER` (256 cycles), which also keeps
virtual quanta to one round. At 240 MHz and 44.1 kHz a frame is due every 5,442 cycles.
`I2s::tx_deadline` gives the cycles to the next one; `refresh_tick_budget` stops there, and neither a
transmit-only controller nor the GDMA OUT channel that feeds it holds the cadence. RX, duplex and GDMA
OUT to any other peripheral hold it as before.

## Native CPU

Base main `7b6559d7`, change `aed4276d`; Apple M4 Pro, rustc 1.100.1, `cargo build --release`; base and
change alternate. Load average 9.2 at the start (the build just ended), 4.3 at the end.
`bench.sh BASE NEW FW OUT orrery-play.txt`; every sample is in [samples.txt](samples.txt).

| workload | pairs | user s, median | | change slower in | host instructions |
|---|---|---|---|---|---|
| ORRERY, Cardputer ADV, playing, 4 s | 3 | 9.50 → 8.27 | −12.9% | 0/3 | −9.39% |
| S3 hello, 30 s | 5 | 1.63 → 1.74 | +6.7% | 3/5 | +0.14% |
| pocket-tank, 2 s | 5 | 14.87 → 15.54 | +4.5% | 4/5 | +0.02% |
| C3 hello, 10 s | 5 | 5.80 → 6.02 | +3.8% | 3/5 | −0.00% |
| C6 hello, 10 s | 5 | 3.58 → 3.63 | +1.4% | 4/5 | +0.00% |

The machine was not idle and the ranges of the last four overlap. The C3 and C6 do not run the changed
code, so their +3.8% and +1.4% show the size of the noise. S3 hello and pocket-tank were therefore
repeated with the order swapped every round (`bench-pairs.sh BASE NEW FW OUT`, load average 3.4 to 4.0,
[samples-pairs.txt](samples-pairs.txt)). CPU cycles are given too, since they do not depend on the clock rate:

| workload | pairs | user s, median | CPU cycles | host instructions |
|---|---|---|---|---|
| S3 hello, 30 s | 10 | 1.85 → 1.78 (−3.8%, slower 3/10) | −0.11%, more in 5/10 | +0.20% |
| pocket-tank, 2 s | 5 | 16.32 → 15.57 (−4.6%, slower 3/5) | +0.57%, more in 5/5 | +0.02% |

The first run's slowdown did not repeat. Pocket-tank's +0.57% in cycles is small but in every pair, with
nearly the same host instructions; its cause was not looked for. Guest instructions of those four are identical on both sides. ORRERY's differ
(core 0 182,787,066 → 182,787,648, core 1 297,140,559 → 297,146,090): its interrupts come at other cycles.

Browser engine under Node, ORRERY playing steadily, host instructions per emulated second, single runs on
base `5f5bc341`: 10.3 → 7.4 G (−28%). Browser wall time was not compared.

ORRERY is `orrery-cardputer-adv` of the public repository joakimeriksson/esp32 at `6614951`; the image has
SHA-256 `ba5f5c47986bbe939bf7200d180ad2c7a89bdd27b049be3ec98597622b230b6b`.

## Output

A frame, and the end-of-descriptor interrupt it causes, used to come up to 256 cycles late; now it comes
at its cycle. Five golden tests pin that timing. Compared on base `5f5bc341`:

| golden | instructions | output |
|---|---|---|
| `atech-script1` (JIT, `--no-jit`, observers) | 319,611,328 → 319,617,723 | console and WAV identical |
| `atech-sid` | 338,480,672 → 338,471,122 | WAV identical |
| `panel-sid` | 406,615,230 → 406,374,243 | the audio starts 5 frames (0.23 ms) earlier, 29,260 overlapping samples all equal; three console timestamps move 1–3 ms; interrupts 47,910 → 47,820 |

The full native suite with `--include-ignored --skip external_` failed only in those five before they were
regenerated and in none of them after. Sixteen firmware tests on the WebAssembly engine pass.
`i2s_tx_sleeps_until_its_next_frame` checks, for both controllers and four phases, that no frame is due a
cycle before the deadline and one is at it; `quiet_backstop_keeps_the_original_cadence_for_active_devices`
covers RX, duplex and GDMA to another peripheral. Not compared with a board.
