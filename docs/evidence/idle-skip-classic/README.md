# EX274: the classic ESP32 skips idle time to the next deadline

[EX274](../../experiments.md#ex274). Base: main `dbd421ae`. Measured code: `b27ce4f3` (the
branch's first commit), except the Arduino pairs below, measured on `cc3c0a67`, which moves
`idle_chunk` and `ClassicI2s::streaming` next to their doc comments and makes `idle_chunk` public;
on it, IDF hello and the MicroPython script were rerun with the same instructions and console.

## The change

With every core in `waiti` and nothing pending, `Machine::run_unmodeled` advanced time by at most
`Soc::IDLE_CHUNK` CPU cycles per scheduling round (512 on the classic ESP32), each round paying
for `after_round`: device ticks, an interrupt refresh, script and host checks. The skip was already
cut at the earliest core timer, bus deadline, script event and run limit.

`SocBus::idle_skip_limit` lets a bus lift the chunk while its `next_deadline` covers every device
that keeps time. The default is 0: every other chip keeps its chunk. The classic bus returns a
limit unless one of these runs, since none of them has a deadline:

| Device | Why it needs the chunk |
| --- | --- |
| I2S DMA (clock on and a receive link started) | `i2s_step` moves samples each round |
| MCPWM (a group's clock on) | it ticks with APB time and has no `next_deadline` |
| The Wi-Fi MAC with an access point, virtual station, network or relay attached | `wifi_step` delivers frames and polls the network by time |
| The RTC watchdog (RTC_CNTL_WDTCONFIG0 0x8c, WDT_EN bit 31: IDF v5.5.5 `rtc_cntl_reg.h:1615-1618`, v4.4.8 `:1632-1635`) | `wdt_tick` counts slow ticks; the app disables it at start unless `CONFIG_BOOTLOADER_WDT_DISABLE_IN_USER_CODE` (IDF v5.5.5 `esp_system/startup_funcs.c:180-189`, v4.4.8 `esp_system/startup.c:456-461`); Arduino-ESP32 2.0.17 (`tools/sdk/esp32/sdkconfig:67-68`) and 3.3.4 (its `framework-arduinoespressif32-libs` 5.5.0+sha.8410210c9a, `esp32/sdkconfig:345-346`) leave that option unset |
| Deep sleep | the RTC timer wake is checked in the tick ([EX233](../../experiments.md#ex233)) |

What `next_deadline` covers: the timer groups (T0, T1, LACT), LEDC, RMT, queued UART input, a
held UART interrupt and, with board pins in use, the board's `next_deadline` (its contract is to
report every autonomous transition; the in-tree boards with timed inputs, `ros_driver` and
`aithinker`, and the CLI's socket board implement it).
The classic I2C finishes a transaction at TRANS_START (`I2c::run` with 16 commands), so it has
nothing pending. The skip stays below 2³¹ bus cycles, because `cycles_until_timer` saturates at
`u32::MAX` bus cycles and reads that as "no timer".

The machine keeps the chunk while something watches the rounds in between: observers (`probes`),
real-time pacing (`--realtime`) or the web UI, which poll host input and push the display on round
boundaries.

[EX005](../../experiments.md#ex005) raised the S3's idle step to 2048 cycles for every workload
and changed the Atech WAV (I2S over GDMA, which has no deadline). This change is classic-only, and
it keeps the chunk for every device without a deadline, I2S included.

Related experiments, and what differs here:

- [EX134](../../experiments.md#ex134) is the closest. On the S3 it lengthened device-tick deferral, so that virtual
  quanta reach the next timer deadline, only while no cadence-driven device without a deadline
  runs (its guard list includes the RTC watchdog, I2S/GDMA, Wi-Fi and RMT); as an unguarded
  constant it changed pocket-tank's instruction count. EX274 is the same idea of a guard over the
  devices `next_deadline` misses, applied elsewhere: to the idle chunk of a machine whose cores all
  sleep, not to tick deferral while a core runs; on the classic bus, audited device by device
  (where RMT has a deadline); and in the native CLI only, since the browser build keeps the chunk.
- [EX133](../../experiments.md#ex133) (virtual quanta) lets one busy core run several quanta, bounded by device
  deadlines, script events and the idle peers' timers. EX274 is the branch where no core is busy;
  it uses the same bounds (`idle_budget`).
- [EX257](../../experiments.md#ex257) made `idle_budget`'s per-round core-timer test inline, so each idle round costs
  less. EX274 cuts the number of idle rounds.
- [EX210](../../experiments.md#ex210) skips the Wi-Fi air step in a round when nothing can be due.
  `StationLink::detached` is a coarser test beside it: with nothing attached, nothing is ever due,
  so the MAC needs no chunk.
- `Machine::run_until_cycle` already lets an idle core jump to `next_deadline`, for single-core
  chips and the host's cycle target. EX274 does the same in `run` for the dual-core classic chip,
  behind the guard.

## Correctness

Each classic workload ran once on main and once on the branch (`ab.sh`), with identical per-core
instruction counts and console SHA-256 (first 12 hex digits):

| Workload | Seconds | Instructions (core 0 + core 1) | Console |
| --- | --- | --- | --- |
| IDF `hello_world` | 30 | 16,634,667 + 4,500,635 | `79376f4b3332` |
| IDF `hello_world` | 300 | (per pair, `classic-workloads.txt`) | identical |
| IDF PSRAM app, `--psram-mb 4` | 30 | 29,278,222 + 0 | `c57fc8ff3acf` |
| IDF `wifi_softap` | 20 | 53,048,833 + 3,832,284 | `9d2d303adf5f` |
| IDF `wifi_apsta` | 20 | 62,987,795 + 4,432,575 | `89e6b0b6ba7d` |
| IDF `wifi_apsta`, `--wifi ""` (network attached: chunk kept) | 20 | 65,572,481 + 4,432,470 | `bb8f64f6eb4d` |
| MicroPython v1.29.0 REPL, `micropython.txt`: `machine.Timer` at 7 ms, `PWM` (LEDC), `I2C.scan`, `NeoPixel` (RMT), `sleep_ms`, `sleep`, typed lines into UART0 | 10 | 22,093,210 + 13,267,080 | `efecb3714a2b` |
| Schematik T-Display sketch (Arduino-ESP32 3.3.8), `--board ttgo-tdisplay`, `tdisplay.txt`: GPIO35 presses, GPIO0 into deep sleep and EXT0 wake (two `DEEPSLEEP_RESET` boots) | 12 | 21,668,159 + 2,014,451,539 | `c60fe635358c` |

The goldens and the classic CLI tests pass (`goldens`, `classic_camera`, `classic_i2c_routes`,
`classic_psram_*`, `classic_wifi_option`, `routed_waveform`, `ugv_rover`, `socket_board`), as do
the `esp32`, `esp-soc` and `esp32sim-wasm` crates' tests (992 tests).

`esp32/tests/idle_skip.rs`:

- `a_quiet_bus_lets_an_idle_machine_skip_past_the_chunk`;
- `a_device_without_a_deadline_keeps_the_chunk`: each row of the table above sets the limit to 0
  (Wi-Fi both with an access point and with a virtual station);
  Wi-Fi's clock with nothing attached, an I2S clock alone and a started I2S link without its clock
  do not;
- `an_idle_machine_still_resets_at_the_rtc_watchdog_timeout`: within 4 slow ticks of a 1000-tick
  stage;
- `a_far_timer_alarm_wakes_an_idle_core_within_two_chunks`: a TIMG0 alarm 8×10⁸ CPU cycles (20 s at
  40 MHz) ahead, past the saturation of `cycles_until_timer`, wakes the core from `waiti` within
  two chunks of its cycle;
- `a_host_that_watches_the_rounds_keeps_the_chunk`: `Machine::idle_chunk` with real-time pacing,
  the web UI (`WebServer::queued`, as the browser build sets it) and an observer, which then sees at least
  one round per chunk of an idle run.

Not caught by a test: `run_unmodeled` using `S::IDLE_CHUNK` instead of `self.idle_chunk()`, which
only loses the speed-up (the CPU tables show it).

Mutants, each run against these tests: on the bus, dropping the MCPWM, Wi-Fi, I2S, RTC watchdog or
deep-sleep condition; Wi-Fi's clock without the attached-link test; the virtual-station term of
`StationLink::detached`; testing only I2S's clock or only its link; the cap raised past the
saturation (`u32::MAX * 8` bus cycles); a limit of 0. In `Machine::idle_chunk`, dropping the
observer, real-time or web UI condition. All fourteen fail a test. The network, relay and
`eth_rx` terms of `detached` are not pinned: natively the network comes with an access point,
frames wait in `eth_rx` only behind one of those, and the relay is browser-only, where the
chunk stays anyway.

## CPU time

Apple M2 Pro, macOS 27.0.1, rustc 1.100.1, `cargo build --release --bins` of both trees. User CPU
seconds, alternating main and branch, one process at a time. Load average 2.6 to 4.2 during the
runs.

### Hello demos (`bench-hello.txt`), seven pairs, 30 emulated seconds

The demos and command lines of CONTRIBUTING.md; instructions identical in every pair.

| Demo | main median | branch median | Change | Branch slower |
| --- | --- | --- | --- | --- |
| classic | 0.60 | 0.19 | -68.3% | 0/7 |
| S3 | 0.36 | 0.36 | 0.0% | 3/7 |
| C3 | 4.19 | 4.20 | +0.2% | 3/7 |
| C6 | 2.51 | 2.51 | 0.0% | 3/7 |

### pocket-tank (S3, `bench-pt.txt`), seven pairs, 30 emulated seconds

The image of [EX233](../../experiments.md#ex233)'s S3, C3 and C6 deep-sleep receipt
(`--flash-image`, model at 0x290000, `--board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8`).
Every run: 4,391,915,504 + 6,139,361,632 instructions, console `305dfcc60e96`, 32 `tok/s` lines.
Median 56.18 → 56.72 s (+0.96%), median paired difference +0.31 s, branch slower in 5 of 7.

The S3's scheduler is unchanged in machine code: the `run_unmodeled` of the S3, C3, C6, S31 and P4
(rev ≥ 3) disassemble to the same instructions in both `esp32sim` binaries once addresses are
masked (`objdump -d --no-show-raw-insn`, hex immediates and symbol names replaced). Over the whole
binary, 8 of 4,284 functions differ under that masking: the classic `Machine`'s `run`,
`run_unmodeled` and `web_push_due`, and five whose differences are in unmasked address arithmetic
(`esp32c3` `uart_route`, the S31's LEDC `cycles_until_step`, `set_camera_image`, a `hashbrown`
rehash and a `OnceCell` initializer); one function is new (the classic `idle_skip_limit`). This
was compared on `b27ce4f3` and again on `d2f4ccfc`, with the same result. The pocket-tank difference
is layout or noise, not code the S3 runs.

### Classic workloads (`classic-workloads.txt`), five pairs

| Workload | Seconds | main median | branch median | Change | Branch slower |
| --- | --- | --- | --- | --- | --- |
| IDF `hello_world` | 300 | 6.021 | 1.886 | -68.7% | 0/5 |
| IDF PSRAM app | 30 | 0.501 | 0.147 | -70.7% | 0/5 |
| IDF `wifi_softap` | 20 | 0.713 | 0.400 | -43.9% | 0/5 |
| IDF `wifi_apsta` | 20 | 0.838 | 0.527 | -37.1% | 0/5 |
| IDF `wifi_apsta`, `--wifi ""` | 20 | 0.894 | 0.901 | +0.8% | 4/5 |
| MicroPython REPL script | 10 | 0.624 | 0.335 | -46.3% | 0/5 |

The T-Display sketch keeps core 1 busy (2.0×10⁹ instructions in 12 s), so it rarely idles: one run
each, 15.58 and 15.50 s.

### Arduino (`arduino-workloads.txt`), five pairs, 30 emulated seconds

`examples/arduino-busy-poll` (Arduino-ESP32 3.3.4 on IDF v5.5.1), the `esp32-delay` and
`esp32-busy-poll` environments, built here byte-identical to its `SHA256SUMS`; `--board esp32dev
--console uart0`. Instructions and console identical in every pair. Load average 4.4 to 6.1.

| Workload | main median | branch median | Change | Branch slower | Instructions (core 0 + core 1) | Console |
| --- | --- | --- | --- | --- | --- | --- |
| `delay(1000)` loop | 1.358 | 0.763 | -43.8% | 0/5 | 48,158,871 + 32,906,901 | `1cefb2a9024d` |
| `millis()` busy-poll loop | 52.918 | 52.877 | -0.1% | 3/5 | 51,508,277 + 7,188,409,491 | `71c4fcc175ef` |

## Reproduce

```sh
# inputs: tools/fetch-rom-elfs.sh, tools/fetch-micropython.sh; the rest is in web/wasm/fw/public
python3 -I docs/evidence/idle-skip-classic/micropython-flash.py \
  web/wasm/fw/ESP32_GENERIC-20260824-v1.29.0.bin micropython-flash.bin
F=web/wasm/fw/public R=<rom dir>
docs/evidence/idle-skip-classic/ab.sh <main>/esp32sim <branch>/esp32sim hello 30 \
  --boot rom --rom $R/esp32_rev300_rom.elf --flash-mb 4 --bootloader $F/classic-hello-bootloader.bin \
  --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin
docs/evidence/idle-skip-classic/ab.sh <main>/esp32sim <branch>/esp32sim mpy 10 \
  --boot rom --rom $R/esp32_rev300_rom.elf --flash-mb 4 --flash-image micropython-flash.bin \
  --script docs/evidence/idle-skip-classic/micropython.txt
docs/evidence/idle-skip-classic/ab.sh <main>/esp32sim <branch>/esp32sim tdisplay 12 \
  --board ttgo-tdisplay --boot rom --rom $R/esp32_rev300_rom.elf --flash-mb 4 \
  --bootloader $F/schematik-tdisplay-bootloader.bin --ptable $F/schematik-tdisplay-ptable.bin \
  --app $F/schematik-tdisplay-app.bin --script docs/evidence/idle-skip-classic/tdisplay.txt
```

The Arduino images: `pio run -d examples/arduino-busy-poll -e esp32-delay -e esp32-busy-poll`
(PlatformIO 6.1.18 under Python 3.13), then `ab.sh ... arduino-delay 30 --board esp32dev --boot rom
--rom $R/esp32_rev300_rom.elf --console uart0 --bootloader .../bootloader.bin --ptable
.../partitions.bin --app .../firmware.bin`.

The PSRAM app adds `--psram-mb 4` with `classic-psram-idf-*`; `wifi_softap` and `wifi_apsta` use
`classic-softap-bootloader.bin`, `classic-softap-ptable.bin` and `classic-wifi_softap.bin` or
`classic-wifi_apsta.bin`.

Input SHA-256:

```
920b70635440517866aab2230964a570d2cf2b676658d93c52fbac108c1cca31  esp32_rev300_rom.elf
c0ce0f338d1de1bdc6efbef1591779a2a42c1ab7d759d3c6ae8ae63a7dd34cfd  esp32s3_rev0_rom.elf
19ac22e08707df926fb0cf4c54795d4067b983fae8635f396ded173a6d78fc3c  esp32c3_rev3_rom.elf
788e1d38724aeb8fd974fa10c4a7b089c02627d35342ce84b9e0b12b239f3551  esp32c6_rev0_rom.elf
faa4ac0961a9ec6c02d865c874c82bfe0a01225491b89d54fe4b7393f712be2a  classic-hello-bootloader.bin
7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820  classic-hello-ptable.bin (and the other *-ptable.bin but Schematik's)
fa4307fe9545e6599155ac38ad61205946b3f56e92890ad10a69c1592e120cdd  classic-hello_world.bin
3b2c9a769751690a86d408a1c6b0514a9fb3e1e90a92f2810990e812d82fadf6  classic-psram-idf-bootloader.bin
bf9a9400110f515d560393d24a2328943814910271ac0ecf3e93b6b0af8ca364  classic-psram-idf-app.bin
9e63604f9601cfd49fbeed2deb5da27a9f6a96459d31d601b493bb108b28df93  classic-softap-bootloader.bin
af19a316afca45afda4a9f6acde35beb516fee1b751101e04c86448bc5638af8  classic-wifi_softap.bin
a227e3ab93f15f1155efb3144810cc06ff7a259e9bc9b4542417afcc6c238214  schematik-tdisplay-bootloader.bin
148b959cbff1c38aa8e1d5c0ba9d612c54997b945e56a63f41223eef650653a1  schematik-tdisplay-ptable.bin
75878d639e1a54b675bdff27b010c31b5b754cd181190c29d666e1f4877afcdb  schematik-tdisplay-app.bin
e67ad6015a0a504c1fec9aa9bbf589d0432ed28e62546f4f8dd8a147f8bd95f6  ESP32_GENERIC-20260824-v1.29.0.bin
23b8b47fdab856b33c44eb5911852e86c96dfeac2f1d2033dba8ddb6c681b0a1  micropython-flash.bin
7efecb4df4463ece11ab286068a505ecd174f66fd4aacc53d887fcb9c18f0579  hello-bootloader.bin
d9142e72453e8b71f6903f4dd869a4ee09c34d94cfafcb4f4309f8d2bf9040c9  hello_world.bin
3eaeaa5fb91d462a6ce6dbd8f8d488c8dc059216bc5841e50b784aea8348eb7b  c3-hello-bootloader.bin
3fd8606fd2fb10d2387ed4d238e16e7f80cd4832f380da02f0128f7bf4e0e8be  c3-hello_world.bin
88fd358b406ebc874cda1f4d14c1fd50d37cd064a1826192ee275ce67741ff75  c6-hello-bootloader.bin
e302a3769d3122759ea85ed6caff857da36f558f83f9bf0eb652276657de0131  c6-hello_world.bin
bcb7857ca00653afbf8cf1223d6b0860d0049426e0c4f7811db2551db7de8ef1  pocket-tank-flash.bin
64f662d003e8f7548abdc368068655a41170758bf0b7bee1687976d027b9c093  arduino-busy-poll esp32-*/bootloader.bin
148b959cbff1c38aa8e1d5c0ba9d612c54997b945e56a63f41223eef650653a1  arduino-busy-poll esp32-*/partitions.bin
1b5bd3beebc7bcc89d4b896e667bddf6b163041883cf7bd7186244c8becd28a1  arduino-busy-poll esp32-delay/firmware.bin
2e4e7462190281259ccd1adfa75e7f57dc8863dabc014f5c874191f204b802fc  arduino-busy-poll esp32-busy-poll/firmware.bin
```

## Limits

- Native CLI only. The browser (wasm32) build always sets `Machine::web` (`wasm/src/lib.rs`,
  `prepare`), so it keeps the chunk and gains nothing; so do native runs with `--web`,
  `--realtime` (also implied by `--uart-tcp`, `--cam-stream` and a `sim=` board) or an observer.
- Native CPU time on one machine.
- Classic only. The S3 has the same 512-cycle chunk; lifting it needs the same audit of the S3's
  devices (its GDMA-fed I2S is what EX005 tripped on).
- The gain depends on how much an image idles. A firmware that keeps a core busy (the T-Display
  sketch) or holds one of the devices above running gains nothing.
- A board model that changes inputs on its own without reporting `next_deadline` would now see
  them late by more than a chunk; that breaks the board contract, which the in-tree boards keep.
- No classic Bluetooth or LEDC fade workload is in the A/B set. The VHCI controller runs when the
  guest calls it (its host task wakes on timer deadlines), and the classic LEDC's `next_deadline`
  is the next timer wrap, which a fade steps on. This is from reading the code, not from a run. The
  classic RMT models transmit only (its running channels are in `next_deadline`).
