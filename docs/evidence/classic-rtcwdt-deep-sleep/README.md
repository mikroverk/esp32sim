# The RTC watchdog during classic ESP32 deep sleep (EX276)

What the classic ESP32's RTC watchdog (RWDT) does when a stage expires while the chip is in deep
sleep, and what RTC_CNTL holds after each kind of reset. Two farm boards were measured, and the same
images ran in esp32sim before and after the change. This extends [EX233](../../experiments.md#ex233)
(classic deep sleep, its EXT0 and RTC timer wakes).

Two differences from main started it. With a stage 0 RESET_SYSTEM armed into a 10 s timer sleep,
a board slept on to the timer wake (cause 5) where esp32sim rebooted after about 1 s with cause 9.
With RESET_RTC both rebooted with cause 16, but at `app_main` the board read STATE0.SLEEP_EN = 0 and
DIG_PWC.DG_WRAP_PD_EN = 0 and esp32sim read both as 1. The three-boot probe below reproduces both.

## Inputs

| | |
| --- | --- |
| Boards | A and B: ESP32-D0WDQ6, chip revision v1.0 (esptool and `efuse_hal_chip_revision()` = 100), 40 MHz crystal, 4 MB flash, CH340 UART bridge, on a boardyard farm. No ECO3 (v3.x) board was available. |
| ESP-IDF | v5.5.5 (`b774170f`), toolchain `esp-14.2.0_20260121`, `CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ_160` |
| Emulator | main `dbd421ae`; branch `f6ed51bb` (this change; the runs used an earlier revision with the same model code, whose only code difference was one bit in the S3/C3 unit test). ROM `esp32_rev300_rom.elf` from esp-rom-elfs `20241011`, SHA-256 `920b7063…8cca31` |
| Headers | IDF v5.5.5 `soc/esp32/register/soc/rtc_cntl_reg.h`, `hal/include/hal/wdt_types.h`, `esp_rom/esp32/include/esp32/rom/rtc.h`; compared with v4.4.8 (Arduino-ESP32 2.x), whose bits and values are the same (line numbers below) |
| Manual | ESP32 Technical Reference Manual v5.9 (PDF SHA-256 `1007b90e…02340a64b82`) |

### Probes

- [`probe-3boot/`](probe-3boot/) (complete sources), built twice: the default (stage 0
  RESET_SYSTEM) and `CONFIG_PROBE_RESET_RTC=y`. Three boots: power-on arms a 10 s
  timer wake and RWDT stage 0 at 150,000 slow-clock ticks with WDT_PAUSE_IN_SLP cleared, then sleeps;
  boot 2 sleeps 1 s with no watchdog; boot 3 is that control's wake.
- [`probe/`](probe/) (complete sources) extends it to five boots and dumps RTC_CNTL twice per
  boot: `RTCDUMP BL` from a `bootloader_before_init` hook, before the second-stage bootloader writes
  anything, and `RTCDUMP APP` at `app_main` entry. Each dump is offsets 0x00..0xd4 and DATE (0x13c).
  `PROBE` lines add the reset reason of both CPUs, the wake cause, a marker in RTC slow memory
  written by the previous boot, the chip revision and the RTC slow-clock counter. Boot 1 (power-on)
  arms the scenario and a 10 s timer wake; boot 2 records the result and sleeps 1 s (control);
  boot 3 (cause 5) arms RESET_SYSTEM awake and spins (cause 9); boot 4 arms RESET_RTC awake
  (cause 16 while running); boot 5 prints `PROBE done`. Scenarios, chosen in `menuconfig`:

| Scenario | Stage 0 | Stage 1 | WDT_PAUSE_IN_SLP |
| --- | --- | --- | --- |
| `SYS` | RESET_SYSTEM, 150,000 ticks | off | 0 |
| `RTC` | RESET_RTC, 150,000 ticks | off | 0 |
| `CPU` | RESET_CPU, 150,000 ticks | off | 0 |
| `SYS_RTC` | RESET_SYSTEM, 150,000 ticks | RESET_RTC, 300,000 ticks | 0 |
| `INT_RTC` | INTERRUPT, 150,000 ticks | RESET_RTC, 300,000 ticks | 0 |
| `RTC_PAUSED` | RESET_RTC, 150,000 ticks | off | 1 (the HAL default) |

`build.sh OUT_DIR` builds all eight images. SHA-256 of the measured application and bootloader images
(the partition table is `7f00b6c0…5bb7c820` for all). The images were built from these sources in
another directory. The two `3boot-*` images were rebuilt from `probe-3boot/` and compared: same
lengths and code, differing only in build-identity fields, namely the application descriptor
(version, build time, ELF hash), the bootloader descriptor's build time, and each image's checksum
and appended SHA-256. Rebuild SHA-256, app and bootloader: `3boot-sys`
`5fce9e7d6f3db6f0168249a73d27128080a4cccb5926c5d48bf90dc0c9a3b932`,
`c44262d1a273415b48dbd6a824f90903587f090314b613e515c40ea5b030bd96`; `3boot-rtc`
`003cdf9b18f4097e22bb2c4fff88a94cb780758ab8c8fae019d2ee2462f1ada8`,
`6a0415fb7d6196df765b8f1708ff20fa0c5646baf78aa22648159f690f0d8c3d`. The six `probe/` images were
not rebuilt; since the measurement only their header comment changed, line count unchanged.

| Image | App | Bootloader |
| --- | --- | --- |
| `3boot-sys` | `7dcbbb11657270aea347339328b157eaad0e68bb5829a853e29c53fab995194f` | `30bbb6a5e42977a9a9a42a960985bb14cf633d6de6819986961440e22e98d617` |
| `3boot-rtc` | `816cc29b933fc7c434810b2cd6e9e42ac8df943b9f5663df5a4ee0394a7db6b5` | `d37ab32c481dfc30afc90dddd221a6de9dd3b7115a159d60b39c318064316e6d` |
| `SYS` | `2f383ada8e3ca108ed49d98a51647b887d7a208527763b106206919ee7b5dd14` | `6c609626b0ac8383fa7369d853f9c4a5f9547f69047ca5bce423ad9799987b41` |
| `RTC` | `57b6f5103304243a8e75cac3cf09e988a14d284833ac90ec94a0f79e561b3e5f` | `68f835d9a7c4eb5483ebec50711e8fa932e99a8c37f49e4a41998cb70252f3a5` |
| `CPU` | `eae4cd8768b1e9ba8f2acf61daa9e76c5e088eeb097aa856e1db757b30fa7e9b` | `ca147c8f3e6df218a11a4c785978eb6dcefe4c6a575f7e1bc88304ff7e1a3639` |
| `SYS_RTC` | `84ec74b07726b43e390c488850adbf1052f2402cbe782bf2b840df0de4f346c5` | `202665ca5825eb79b3dd51561407b1d8904840c498794b59c54342ae267c52a1` |
| `INT_RTC` | `0c59f89a25db0c8e66e2d2897565dfd1284d655d851a3abf38ae922514966ec8` | `48281b5192745665a4d7ad4ab5721f07a33df3dc967e0a872d3f7087daa4d0c1` |
| `RTC_PAUSED` | `c8f652b62764532b6b83167d7a917e9805bda7c2f056cdd74cda7a3393ac15db` | `700643409bfc19b7dd11cd61e0b7acf3d09a713f5673c1bbd497a5a5ad5d6f83` |

## Commands

Boards: each board's whole flash was read first (`esptool read_flash 0 0x400000`), each image was
flashed with `by flash LEASE BUILD_DIR --capture 22s --json` (16 s for the two `3boot-*` images), which
resets the board through EN (power-on reset, cause 1) and records UART0 at 115200 baud with host
timestamps, and `tolog.py` turned each capture into seconds since that reset. Afterwards the saved
image was written back with `--after no_reset`, `esptool verify_flash` matched it, and only then was
the board reset. (A first restore that let the board boot before the check differed in the nvs
partition, a data partition at 0x90000 and the sector at 0x3fc000, which that board's own firmware
writes at boot; the second restore verified byte for byte.)

Emulator, for each image and for both revisions: `sim.sh target/release/esp32sim BUILD_DIR 22`.
`dumps.py BL|APP LOG...` tabulates the dumps.

## Results

Times are host seconds from the EN reset on board A (board B within 0.13 s). `wake=4` is
`ESP_SLEEP_WAKEUP_TIMER`.

| Scenario | Boards A and B | esp32sim main `dbd421ae` | esp32sim branch `f6ed51bb` |
| --- | --- | --- | --- |
| `3boot-sys`, `SYS` (RESET_SYSTEM asleep) | no reset; timer wake at 10.29 s, cause 5 | cause 9 at 1.035 s | timer wake at 10.04 s, cause 5 |
| `CPU` (RESET_CPU asleep) | no reset; timer wake at 10.42 s, cause 5 | cause 13 at 1.037 s | timer wake at 10.04 s, cause 5 |
| `3boot-rtc`, `RTC` (RESET_RTC asleep) | cause 16 at 1.30 s / 1.44 s | cause 16 at 1.035 s | cause 16 at 1.035 s |
| `SYS_RTC` | cause 16 at 3.26 s (A), 3.18 s (B) | cause 9 at 1.037 s | cause 16 at 3.037 s |
| `INT_RTC` | cause 16 at 3.26 s (A), 3.18 s (B) | cause 16 at 3.037 s | cause 16 at 3.037 s |
| `RTC_PAUSED` | no reset; timer wake at 10.43 s, cause 5 | cause 16 at 1.037 s | timer wake at 10.04 s, cause 5 |
| SLEEP_EN, DG_WRAP_PD_EN at `app_main` after cause 16 | 0, 0 (all 20 cause-16 boots) | 1, 1 | 0, 0 |
| RTC slow counter at `app_main` after cause 16 | 81,000–83,400 ticks, as after power-on | carried on (161,232) | 5,596, as after power-on (5,593) |
| RTC slow-memory marker after cause 16 | kept | kept | kept |

- **RESET_SYSTEM and RESET_CPU do nothing in deep sleep, on both boards and every run.** The
  watchdog is not stopped: in `SYS_RTC` the RESET_RTC of stage 1 comes 2.73 s (A) / 2.65 s (B) after
  boot 1's line, three times the 0.91 s / 0.89 s that `RTC` takes for stage 0 alone (150,000 vs
  150,000 + 300,000 ticks), and the same as `INT_RTC`. So a RESET_SYSTEM stage expires on time, has
  no effect, and the next stage counts from its expiry. The model now does that for RESET_CPU (2) and
  RESET_SYSTEM (3).
- **WDT_PAUSE_IN_SLP holds the RWDT in deep sleep** (`RTC_PAUSED`). The model ignored the bit; it
  now honours it while the classic chip is in deep sleep. IDF's `wdt_hal_init` sets it (v5.5.5
  `hal/wdt_hal_iram.c:56`, v4.4.8 `:58`), so this matters to any firmware that leaves a watchdog
  armed into deep sleep, e.g. one built with `CONFIG_BOOTLOADER_WDT_DISABLE_IN_USER_CODE`.
- Awake, both boards give cause 9 for RESET_SYSTEM and 16 for RESET_RTC; the model already did.

### RTC_CNTL after each reset

Twelve power-on dumps and eighteen cause-16 dumps before the bootloader, on both boards: **after
cause 16 every register reads as after power-on except RESET_STATE (the cause) and STORE5, which
the ROM rewrites with its crystal estimate on every boot (it varies between power-ons too).** STORE0–7
are cleared: the RTC calibration in STORE1, the wake-stub address in STORE7 and, by the same token,
the reset hint in STORE6. TIME0/1 read 0 and the slow counter restarts. RTC slow memory, outside
RTC_CNTL, kept the marker. After causes 5 and 9 RTC_CNTL keeps its values, including an armed
WDTCONFIG0.

The ESP32 TRM v5.9 agrees. 7.1.1: "System reset: Resets all the registers on the chip, including
those of the RTC" and "None of these reset levels clear the RAM"; table 7.1-1 lists 0x10 "RWDT
System Reset" as a System Reset and 0x09 "RWDT Core Reset", 0x05 "Deep Sleep Reset" as Core Resets,
whose definition is "Resets all the digital registers … The RTC is not reset". 11.3.2 describes
RESET_SYSTEM as resetting "the main system … The RTC is an exception". The manual says nothing
about stage actions during sleep; for RESET_SYSTEM and RESET_CPU in deep sleep the boards are the
only source, and they agree with each other.

Selected offsets before the bootloader, board A `RTC` run (all values hex; B's power-on and cause-16
columns are identical bar STORE5). Rows are offsets where any column differs:

| Offset | Register | A: power-on | A: cause 16 | B: cause 16 | A: cause 5 | A: cause 9 | main: cause 16 | branch: power-on | branch: cause 16 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x00 | OPTIONS0 | `1c492000` | `1c492000` | `1c492000` | `1c164540` | `1c124000` | `00164540` | `00000000` | `00000000` |
| 0x04 | SLP_TIMER0 | `00000000` | `00000000` | `00000000` | `0003c1ea` | `0003c1ea` | `0016fa89` | `00000000` | `00000000` |
| 0x0c | TIME_UPDATE | `00000000` | `00000000` | `00000000` | `40000000` | `40000000` | `c0000000` | `40000000` | `40000000` |
| 0x10 | TIME0 | `00000000` | `00000000` | `00000000` | `000142f0` | `0004c6c8` | `00000000` | `00000000` | `00000000` |
| 0x18 | STATE0 | `20300000` | `20300000` | `20300000` | `20300000` | `20300000` | `80000000` | `00000000` | `00000000` |
| 0x1c | TIMER1 | `28140403` | `28140403` | `28140403` | `14050503` | `14050143` | `14050500` | `00000000` | `00000000` |
| 0x20 | TIMER2 | `01080000` | `01080000` | `01080000` | `01080000` | `01080000` | `00000000` | `00000000` | `00000000` |
| 0x24 | TIMER3 | `14160a08` | `14160a08` | `14160a08` | `02010201` | `02010201` | `02010201` | `00000000` | `00000000` |
| 0x28 | TIMER4 | `10200a08` | `10200a08` | `10200a08` | `02010201` | `02010201` | `02010201` | `00000000` | `00000000` |
| 0x2c | TIMER5 | `12148001` | `12148001` | `12148001` | `02018001` | `02018001` | `02018000` | `00000000` | `00000000` |
| 0x30 | ANA_CONF | `00800000` | `00800000` | `00800000` | `00800000` | `00800000` | `00800000` | `00000000` | `00000000` |
| 0x34 | RESET_STATE | `00003381` | `00003390` | `00003390` | `00003385` | `00003389` | `00000410` | `00000041` | `00000410` |
| 0x38 | WAKEUP_STATE | `00006000` | `00006000` | `00006000` | `00004008` | `00004008` | `00004000` | `00006000` | `00006000` |
| 0x3c | INT_ENA | `00000000` | `00000000` | `00000000` | `00000080` | `00000080` | `00000080` | `00000000` | `00000000` |
| 0x40 | INT_RAW | `00000004` | `00000004` | `00000004` | `00000005` | `00000014` | `00000000` | `00000000` | `00000000` |
| 0x50 | STORE1 | `00000000` | `00000000` | `00000000` | `0030e148` | `0030cbda` | `003551ec` | `00000000` | `00000000` |
| 0x54 | STORE2 | `00000000` | `00000000` | `00000000` | `ffffffee` | `ffffffee` | `fffffffb` | `00000000` | `00000000` |
| 0x58 | STORE3 | `00000000` | `00000000` | `00000000` | `ffffffff` | `ffffffff` | `ffffffff` | `00000000` | `00000000` |
| 0x64 | SLP_REJECT_CONF | `00000000` | `00000000` | `00000000` | `0c000000` | `0c000000` | `0c000000` | `00000000` | `00000000` |
| 0x70 | CLK_CONF | `00003210` | `00003210` | `00003210` | `21580090` | `29580090` | `21580080` | `00000000` | `00000000` |
| 0x74 | SDIO_CONF | `02a00000` | `02a00000` | `02a00000` | `02a00000` | `02a00000` | `00200000` | `00000000` | `00000000` |
| 0x78 | BIAS_CONF | `00000000` | `00000000` | `00000000` | `63000000` | `63000000` | `63000000` | `00000000` | `00000000` |
| 0x7c | REG | `a9002400` | `a9002400` | `a9002400` | `183fe000` | `193fe000` | `183fe000` | `00000000` | `00000000` |
| 0x80 | PWC | `00012925` | `00012925` | `00012925` | `00112005` | `00100000` | `00112005` | `00000000` | `00000000` |
| 0x84 | DIG_PWC | `00155550` | `00155550` | `00155550` | `c0020000` | `c0020000` | `c0020000` | `00000000` | `00000000` |
| 0x88 | DIG_ISO | `aaaa5000` | `aaaa5000` | `aaaa5000` | `10000000` | `10000000` | `10000400` | `00000400` | `00000400` |
| 0x8c | WDTCONFIG0 | `00004c80` | `00004c80` | `00004c80` | `4001fb80` | `b001fb80` | `00000000` | `00000000` | `00000000` |
| 0x90 | WDTCONFIG1 | `0001f400` | `0001f400` | `0001f400` | `00149970` | `000124f8` | `000249f0` | `00000000` | `00000000` |
| 0x94 | WDTCONFIG2 | `00013880` | `00013880` | `00013880` | `00013880` | `00013880` | `00000000` | `00000000` | `00000000` |
| 0x98 | WDTCONFIG3 | `00000fff` | `00000fff` | `00000fff` | `00000fff` | `00000fff` | `00000000` | `00000000` | `00000000` |
| 0x9c | WDTCONFIG4 | `00000fff` | `00000fff` | `00000fff` | `00000fff` | `00000fff` | `00000000` | `00000000` | `00000000` |
| 0xa4 | WDTWPROTECT | `50d83aa1` | `50d83aa1` | `50d83aa1` | `00000000` | `00000000` | `00000000` | `00000000` | `00000000` |
| 0xb0 | STORE4 | `00000000` | `00000000` | `00000000` | `00280028` | `00280028` | `00280028` | `00000000` | `00000000` |
| 0xb4 | STORE5 | `25682568` | `25722572` | `25382538` | `26252625` | `4c4b4c4b` | `26252625` | `18cb18cb` | `18cb18cb` |
| 0xb8 | STORE6 | `00000000` | `00000000` | `00000000` | `00000000` | `00000000` | `50000028` | `00000000` | `00000000` |
| 0xbc | STORE7 | `00000000` | `00000000` | `00000000` | `3fb45451` | `3fb45451` | `d8f49994` | `00000000` | `00000000` |
| 0xc0 | LOW_POWER_ST | `08140151` | `08140151` | `08140151` | `08140131` | `08140131` | `00280028` | `00000000` | `00000000` |
| 0xc4 | DIAG1 | `53cf4000` | `53cf4000` | `53cf4000` | `53060000` | `53ce4000` | `26252625` | `18cb18cb` | `18cb18cb` |
| 0xc8 | HOLD_FORCE | `00000000` | `00000000` | `00000000` | `00000000` | `00000000` | `50000028` | `00000000` | `00000000` |
| 0xcc | EXT_WAKEUP1 | `00000000` | `00000000` | `00000000` | `00000000` | `00000000` | `d8f49994` | `00000000` | `00000000` |
| 0xd4 | BROWN_OUT | `13ff0000` | `13ff0000` | `13ff0000` | `43ffc000` | `43ffc000` | `43ffc000` | `00000000` | `00000000` |
| 0x13c | DATE | `01604280` | `01604280` | `01604280` | `01604280` | `01604280` | `00000000` | `00000000` | `00000000` |

The branch's cause-16 column equals its own power-on column (bar RESET_STATE), as on silicon. The
power-on values themselves still differ from silicon in the rows where the silicon power-on column
and the branch power-on column differ (OPTIONS0, STATE0 `0x20300000`, TIMER1–5, ANA_CONF, CLK_CONF,
SDIO_CONF, REG, PWC, DIG_PWC, DIG_ISO, WDTCONFIG0–4, WDTWPROTECT, LOW_POWER_ST, DIAG1, BROWN_OUT,
DATE). They are left for a separate change: by `app_main` after power-on IDF has written the
fields it relies on (model and silicon agree there on DIG_PWC, WDTCONFIG0/1, BIAS_CONF and
CLK_CONF's clock selection), and changing power-on values would touch every classic boot.

## Unit tests and checks

- `esp32/src/sleep.rs`: `a_system_reset_stage_in_deep_sleep_resets_nothing_and_the_next_stage_runs`,
  `a_cpu_reset_stage_in_deep_sleep_resets_nothing`, `an_rtc_reset_stage_ends_deep_sleep`,
  `pause_in_sleep_holds_the_rtc_watchdog_until_the_timer_wake`,
  `awake_the_rtc_watchdog_still_resets_the_system_with_pause_in_sleep_set`.
- `esp32/src/bus.rs`: `an_rtc_watchdog_reset_returns_rtc_cntl_to_power_on`, `core_resets_keep_rtc_cntl`.
- `esp-periph/src/rtc_cntl.rs`: `s3_and_c3_deep_sleep_keeps_the_rtc_watchdog_system_reset` pins the
  S3 and C3 model, which shares `RtcCntl::wdt_tick` and sets `RtcCntl::deep_sleep` in its own deep
  sleep: a RESET_SYSTEM stage still resets, with their WDT_PAUSE_IN_SLP (bit 9) set. It keeps the
  model unchanged; it is not a silicon result.
- Mutations, each run against the unit tests of `esp32` and `esp-periph`: dropping the stage guard
  fails two tests, dropping the pause check one, keeping RTC_CNTL on cause 16 one, and applying the
  guard to the S3 and C3 too (without `deep_sleep_regs.is_none()`) one.

## CPU

`ab.sh MAIN_BIN_DIR BRANCH_BIN_DIR ROM_DIR PAIRS [DEMOS]` alternates two builds on the hello demos
for 30 emulated seconds (`--no-dump`) and prints user CPU seconds, instruction counts and a console
hash. Samples in [`cpu.txt`](cpu.txt); load average 3–9 on a shared machine. Main `dbd421ae` was
built in the branch's own worktree path ("main-here"): a main built in another path (the first
measurements) made the C3 look 0.5–0.9 % slower in every series, while two A/A series of main
against itself showed no order effect (4.30 against 4.28 s, and 4.44 against 4.43 s across the two
paths).

| Demo | main-here | branch `f6ed51bb` | Branch slower | Instructions and console |
| --- | --- | --- | --- | --- |
| classic hello | 0.64 s | 0.63 s | 0/7 | identical |
| S3 hello | 0.38 s | 0.38 s | 2/7 | identical |
| C3 hello | 4.45 s | 4.48 s | 6/7 | identical |
| C6 hello | 2.65 s | 2.66 s | 3/7 | identical |

Three more C3 series against main-here gave medians 4.39 → 4.38, 4.42 → 4.39 and 4.41 → 4.40 s,
branch slower in 2, 5 and 5 of 7 pairs. Over all four C3 series the branch was slower in 18 of 28
pairs, with medians from −0.7 % to +0.7 %: not shown neutral, and at most about 0.7 %. The C3's
code differs from main only in the match guard, which runs when a watchdog stage expires; an
earlier variant that added a field to `RtcCntl` measured the same.

## Limits

- Two boards, both D0WDQ6 v1.0. No v3.x (ECO3) silicon, the
  revision whose ROM the emulator runs; the third classic farm board was offline.
- Light sleep is not modelled; neither is a watchdog interrupt waking the chip (none was seen: the
  `INT_RTC` stage 0 interrupt did not end the sleep on the boards).
- SENS and RTC_IO are kept across every reset, cause 16 included. The TRM's system reset covers
  them too. RTC_IO (0x00–0xc8) was sampled at `app_main` on every boot (`RTCIODUMP APP`): all 60
  dumps, on both boards, after power-on and causes 5, 9 and 16 alike, are identical. The probe writes
  nothing to RTC_IO before a reset, so this does not show whether cause 16 resets it, and the lines
  are not used (see Redactions). SENS was not sampled.
- The S3 and C3 were not measured. Their model still resets at a RESET_SYSTEM or RESET_CPU stage in
  deep sleep and does not model their WDT_PAUSE_IN_SLP (bit 9), as before this change. IDF's
  `wdt_hal_init` sets that bit on every chip, so an RTC watchdog left armed into deep sleep resets an
  emulated S3 or C3; what their silicon does is unknown.
- Brown-out (15) is a system reset in the TRM too; the model never raises it.
- A RESET_CPU stage awake (cause 13) still reboots the whole emulated chip, as before; untested here.
- Seen in the dumps and left alone: the model reads LOW_POWER_ST, DIAG1, HOLD_FORCE and EXT_WAKEUP1
  (0xc0–0xcc) as STORE4–7, because `ClassicRtc::off` stores STORE4–7 at those offsets; the APP CPU's
  reset cause is 14 on silicon after every reset here and equals the PRO CPU's in the model; the
  model clears WDTCONFIG0 on every reboot, where silicon keeps it across core resets.

## Redactions

The committed logs (`board-A.log`, `board-B.log`, `emu-main.log`, `emu-branch.log`) keep the
`rst:`, `RTCDUMP`, `PROBE` and `[emu] chip reset` lines of each run, with their timestamps. Left
out: the rest of the console (ROM, bootloader and IDF banners), the `RTCIODUMP APP` lines (RTC_IO at
`app_main`, identical in all 60 boots; no conclusion uses them, and they took the files past 50 KB), the farm's board
identifiers (A is the first board measured, B the second) and the capture JSON's farm metadata. No
console line held a MAC address. Original capture JSON SHA-256 (not committed):

| Run | A | B |
| --- | --- | --- |
| `3boot-sys` | `402983b4acb8e4702e7baf9348573586810744a5603de8f6f3e639db8c884a37` | `265ff9b16e69e7f1921aa821eae41954a33ae86b9edf4a254e03a728ff9785a9` |
| `3boot-rtc` | `bdfe83ea4f5765d7d3c2c419dae21d0d23afd35637b9781bb848f933e0817cef` | `823bb5bc3fd2be0d395b0822617caa93348eaa4c6b6d71de3d00fe42ea60094b` |
| `SYS` | `2b2192586ebaeb9769e50ee9d3b7a3f3aa7f9aebd73a6773d36c1342b86e8934` | `2fb25ae1e1786e4d5a449361dd5c07d6f0c3ef92f74c0c8473f1e2999a95c30f` |
| `RTC` | `4309907171c77b3c6b51d9f3c1e177e4a0f982b3f51fee0ae8e2facc735b2f29` | `f522394a99046437840733cb5083c3ffe5850f71383012886e6b529ca38f3242` |
| `CPU` | `2f281d97cb9a01320de48d0dd1498790e5e12a5c71372fe2f6f4e46ed0a5d069` | `747c839c4c8e8c31e227bb5d877f1fbeba71b5c8713f64fe3a508b62ba698df8` |
| `SYS_RTC` | `441e8f9901f872dad502bd8e3f30fbf793ac57335296477522ef64937aaca42e` | `aa075aaf2c4ca750833ada82572f1d52ca82fd755bf7853e285624308f10e005` |
| `INT_RTC` | `5a0a8cbc4af99f8b59f0aa7976e82066af571c3eef8af53268ca4a50b6dde763` | `1d3839846a30c04421bcb9d62e4de542c8d749a6eac1b17d8161d0de0883a581` |
| `RTC_PAUSED` | `3776483ab421276b02ce6b5c3e17b676f281b3966a4a8980ddb066c11cdd5751` | `7c892ef41d840f33ac9869059a74966999f335d5419169ee01a6a0d0bca03bdf` |

## Header references

| Fact | IDF v5.5.5 | IDF v4.4.8 |
| --- | --- | --- |
| STATE0 0x18, SLEEP_EN bit 31 | `soc/esp32/register/soc/rtc_cntl_reg.h:246,249` | `soc/esp32/include/soc/rtc_cntl_reg.h:259,262` |
| DIG_PWC 0x84, DG_WRAP_PD_EN bit 31 | `:1281,1284` | `:1298,1301` |
| WDTCONFIG0 0x8c, WDT_PAUSE_IN_SLP bit 7 | `:1615,1694` | `:1632,1711` |
| RTC_WDT_STG_SEL_RESET_CPU/SYSTEM/RTC = 2/3/4 | `:1702-1704` | `:1719-1721` |
| RTCWDT_SYS_RESET 9, RTCWDT_CPU_RESET 13, RTCWDT_RTC_RESET 16 | `esp_rom/esp32/include/esp32/rom/rtc.h:83,87,90` | `esp_rom/include/esp32/rom/rtc.h:93,97,100` |
