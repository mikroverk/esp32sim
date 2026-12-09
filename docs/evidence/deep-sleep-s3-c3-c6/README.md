# Deep sleep with an RTC timer wake on the ESP32-S3, C3 and C6

The ESP-IDF `esp_deep_sleep_start()` after `esp_sleep_enable_timer_wakeup()` never came back on
these three chips: the guest set its sleep request and spun forever. This receipt records the
probe, the runs before and after the change, and the same images on silicon. It extends
[EX233](../../experiments.md#ex233) (the classic chip's deep sleep and its RTC timer wake, #336).

## Probe

`probe/` (complete sources) is a three-boot deep-sleep loop. Each boot increments a counter in
`RTC_DATA_ATTR` memory and prints it, with the ROM's reset reason, `esp_sleep_get_wakeup_cause()`
and the RTC time. The first two boots then sleep for 2 s with a timer wake.

Built with ESP-IDF v5.5.5 (`b774170f`), IDF defaults (no `sdkconfig.defaults`), toolchains
`esp-14.2.0_20260121`:

```sh
idf.py -B build set-target <esp32s3|esp32c3|esp32c6> && idf.py -B build build
```

| Chip | `timer_wake.bin` SHA-256 | `bootloader.bin` SHA-256 |
| --- | --- | --- |
| ESP32-S3 | `a1318990437af565f36aa0456a066faa06b62c879a348110ee1b6e40ae5fb510` | `e6762abb0997ded9a80139d4c8ee795979e217604c3228644402a0eb413aa2da` |
| ESP32-C3 | `d51f8054de855b6105220e6d0ab2494d0f3bc79bdeda3d25a1ba80436d98ba72` | `493d7472af1dfbc31c0a8c4755c06b5a3636142000090caacbbf91913b1b2eee` |
| ESP32-C6 | `4b9756969524b2ea0b50685baefb66d5345131d2d9f8c9ce75ca4498aee908f0` | `c390495321df201afb39af116ffa581c1a9bcadd86ef9f2611547fa6ecebe982` |
| ESP32-C3, USB variant (below) | `09b5c2dea747be101a7963fa04d3fc0f29a1081cb01dd812976480615d20e2b1` | `64f0ee6845408e0417bb034a5a1e7e6bea481638cc786f036334762abbc69494` |
| ESP32-C6, USB variant (below) | `45c49c1084477e90adddb659a4ccdcca3bccfde8a5ef65fd23bc12fd0d6a8376` | the C6 one |

`partition-table.bin` is the same for all three:
`7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820`.

The USB variant waits 6 s at the start of `app_main`, so that a USB-Serial/JTAG console that
re-enumerates after each reset is back before the line is printed:

```diff
 #include <stdio.h>
+#include "freertos/FreeRTOS.h"
+#include "freertos/task.h"
@@
     boots++;
+    vTaskDelay(pdMS_TO_TICKS(6000)); /* the USB console reconnects after the reset */
```

## In the emulator

```sh
target/release/esp32sim{,-c3,-c6} --boot rom --bootloader build/bootloader/bootloader.bin \
  --ptable build/partition_table/partition-table.bin --app build/timer_wake.bin --max-seconds 8
```

ROMs: esp-rom-elfs `20241011` (an ESP-IDF install) for the runs on main and the first runs of the
branch; every branch run below was repeated with `20260528` (`tools/fetch-rom-elfs.sh`, as CI uses)
and printed the same lines and values. On main `f788546f` each chip prints the first boot and
`timer_wake: sleeping 2000 ms`, then never boots again. At `--max-seconds 8` the PC is in the
sleep request's wait loop:

| Chip | Where main stops |
| --- | --- |
| ESP32-S3 | `rtc_sleep_start` (`rtc_sleep.c:281`), polling RTC_CNTL_INT_RAW for SLP_WAKEUP/SLP_REJECT |
| ESP32-C3 | `rtc_deep_sleep_start` (`rtc_sleep.c:302`), polling SYSTEM_RTC_FASTMEM_CONFIG for CRC_FINISH, before SLEEP_EN |
| ESP32-C6 | `pmu_sleep_start`, in `pmu_ll_hp_is_sleep_reject` (`pmu_ll.h:507`), polling PMU_HP_INT_RAW |

With this change, every chip prints three boots:

| Chip | boot 1 | boot 2 | boot 3 |
| --- | --- | --- | --- |
| ESP32-S3 | `rom=1 wake=0 rtc_us=1451` | `rom=5 wake=4 rtc_us=2012872` | `rom=5 wake=4 rtc_us=4024300` |
| ESP32-C3 | `rom=1 wake=0 rtc_us=1804` | `rom=5 wake=4 rtc_us=2017303` | `rom=5 wake=4 rtc_us=4032808` |
| ESP32-C6 | `rom=1 wake=0 rtc_us=3018` | `rom=5 wake=4 rtc_us=2022389` | `rom=5 wake=4 rtc_us=4041767` |
| ESP32-C3, USB variant | `rom=1 wake=0 rtc_us=5999710` | `rom=5 wake=4 rtc_us=14013115` | `rom=5 wake=4 rtc_us=22026520` |
| ESP32-C6, USB variant | `rom=1 wake=0 rtc_us=6000911` | `rom=5 wake=4 rtc_us=14018182` | `rom=5 wake=4 rtc_us=22035453` |

`rom=5` is DEEPSLEEP_RESET, `wake=4` is `ESP_SLEEP_WAKEUP_TIMER`. The ROM prints
`rst:0x5 (DSLEEP)` on the S3 and C3 and `rst:0x5 (SLEEP_WAKEUP)` on the C6. The boot counter
in RTC memory (LP SRAM on the C6) survives each wake. The RTC time advances 2.01 to 2.02 s per
sleep and boot.

## On silicon

The same images, flashed onto farm boards with `by run --capture`. Board identifiers are omitted.

- **ESP32-S3**, UART console (USB-UART bridge), IDF image as in the table:
  `rst:0x1 (POWERON)`, `boot=1 rom=1 wake=0 rtc_us=116296`; `rst:0x5 (DSLEEP)`,
  `boot=2 rom=5 wake=4 rtc_us=2404499`; `rst:0x5 (DSLEEP)`, `boot=3 rom=5 wake=4 rtc_us=4692578`;
  `timer_wake: done`.
- **ESP32-C6**, USB-Serial/JTAG console. With the plain image, only the first boot is captured
  (`boot=1 rom=21 wake=0`, the reset after flashing), because the console re-enumerates at each
  wake. The USB variant is captured in full: `boot=1 rom=21 wake=0 rtc_us=444808205577`;
  `boot=2 rom=5 wake=4 rtc_us=444816455580`; `boot=3 rom=5 wake=4 rtc_us=444824709516`;
  `timer_wake: done`. (The RTC timer counts from the board's last power-on.) An earlier run with a
  3 s wait lost boot 2's line to the re-enumeration and caught boot 3 with the counter at 3.
- **ESP32-C3**, USB-Serial/JTAG console, the USB variant, captured in full:
  `boot=1 rom=21 wake=0 rtc_us=731421926`; `boot=2 rom=5 wake=4 rtc_us=739689942`;
  `boot=3 rom=5 wake=4 rtc_us=747954795`; `timer_wake: done`. Silicon also ran IDF's
  `rtc_deep_sleep_start` and its RTC FAST memory CRC on this path. Whether the ROM then ran the
  wake stub is not visible in the output, on silicon or in the emulator.

The RTC time between boots is longer on silicon: 2.29 s against 2.01 s on the S3, and for the USB
variants 8.27 s against 8.01 s on the C3 and 8.25 s against 8.02 s on the C6. On the S3 the extra
time is measured to be the boot itself; on the C3 and C6 the first boot's RTC time counts from the
board's power-on, so the boot time is not measured there, but the difference is of the same size. At power-on, silicon reaches `app_main` at 116 ms of RTC time and the
emulator at 1.5 ms; main boots this fast too, and this change does not affect it.

## CPU time

Main `f788546f` against this branch, both `cargo build --release --bins` with rustc 1.100.1, on an
Apple M2 Pro (macOS 27.0.1) that was in use at the same time: load average 2.1 to 3.7 during the
pocket-tank runs. Each run is 30 emulated seconds with `--no-dump`. The order alternates between
pairs (main first in odd pairs). Values are `user` seconds from `/usr/bin/time -p`. ROMs are from
`tools/fetch-rom-elfs.sh` (esp-rom-elfs `20260528`).

Hello demos (`web/wasm/fw/public`, as in CONTRIBUTING.md), on `c4beea3c`; instruction counts
identical in every run:

| Demo | main, pairs 1-5 | branch, pairs 1-5 | median main → branch |
| --- | --- | --- | --- |
| classic | 0.61 0.63 0.61 0.61 0.62 | 0.63 0.64 0.62 0.62 0.62 | 0.61 → 0.62 |
| S3 | 0.37 0.38 0.38 0.37 0.37 | 0.36 0.38 0.37 0.37 0.36 | 0.37 → 0.37 |
| C3 | 4.33 4.29 4.29 4.42 4.30 | 4.35 4.42 4.30 4.29 4.45 | 4.30 → 4.35 |
| C6 | 2.67 2.65 2.65 2.76 2.78 | 2.62 2.56 2.60 2.62 2.59 | 2.67 → 2.60 |

pocket-tank: the committed bootloader, partition table and app, plus `model_q4.bin`
(`tools/fetch-pocket-tank.sh`) at 0x290000, in one 16 MB image:

```sh
esp32sim --flash-image pocket-tank-flash.bin --boot rom --rom esp32s3_rev0_rom.elf \
  --board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8 --max-seconds 30 --no-dump
```

Every run: 4,595,734,479 + 6,171,560,740 instructions, the same console (SHA-256 prefix
`dc0b80c430ac`) and 31 `tok/s` lines.

Two series of seven pairs on two builds of the same source (the second after review changes that
touch only the C3 and C6). Load average 2.1 to 3.7 during the first series, 4.9 falling to 3.2
during the second.

| | series 1, pairs 1-7 | series 2, pairs 1-7 | median of 14 |
| --- | --- | --- | --- |
| main | 56.63 56.65 57.98 57.21 57.16 56.52 56.82 | 58.98 59.77 57.12 56.94 58.24 56.87 57.41 | 57.14 |
| branch | 59.16 56.63 58.90 57.49 59.62 57.65 56.73 | 58.44 58.59 57.11 57.01 63.87 56.90 60.46 | 58.05 |

The medians differ by +1.6%. The median of the 14 paired differences is +0.18 s (+0.3%), and the
branch is slower in 9 of the 14 pairs; the largest differences are single slow branch runs
(63.87 s, 60.46 s). On this shared machine that is within the noise, but it does not show the
change to be neutral either.

What the change adds while the chip is awake: on all three chips a `deep_sleep` test in
`peripheral_event` (the trait's no-op until now), run at each interrupt refresh and at the end of
each round with ticks; on the S3 and C3 a `deep_sleep` test in `RtcCntl`'s slow-clock tick and a
guarded arm for STATE0 in `RtcCntl::write`; on the C6 the same test in `LpSys`'s tick; on the C3
and C6 a `deep_sleep` test in `irqs`; and one address compare per MMIO write on the C3
(SYSTEM_RTC_FASTMEM_CONFIG) and the C6 (PMU_SLP_WAKEUP_CNTL0). The S3's MMIO write path is
unchanged.

## Tests

`esp32s3/tests/deep_sleep.rs` (4 tests), `esp32c3/tests/deep_sleep.rs` (6) and
`esp32c6/tests/deep_sleep.rs` (5) need no ROM. All three check that the cores stay parked until the
alarm, the reset cause and the wake cause after the reboot, that RTC (LP) memory and the STORE
registers are kept, that a light sleep is not entered, that nothing wakes without the wake source
or the alarm enable, and that an alarm already past wakes at once. The C3 also checks the CRC, and
that RTC_CNTL survives a software reset with its watchdog disarmed and locked. The C6 also checks
that a light sleep with the top domain powered down is not entered.

20 mutations of the model were each caught by at least one of them: no parking of the cores, no
check of DG_WRAP_PD_EN, PD_TOP_PD_EN or the C6's STORE9 flag, no check of the wake enable or of
the alarm enable, no wake cause, no immediate wake for an alarm already past and, on the C3, no
RTC_CNTL kept across the reset, no watchdog lock after it and no CRC. Two mutations of an earlier
draft that reset the timer groups on entry were also caught. That reset was dropped: the
timer-group watchdogs are register RAM in this model and never reset the chip.

## Limits

- Only the cores are parked. The digital peripherals (systimer, timer groups, LEDC, UART, GDMA,
  the radio, GPIO outputs a board sees) keep running through the sleep; on silicon the digital
  domain is off and the pads return to their defaults unless held.
- Only the RTC timer (LP timer on the C6) wakes the chip. GPIO, EXT0/EXT1, touch, UART and ULP
  wakes are not modelled, and neither is light sleep: a sleep request without DG_WRAP_PD_EN still
  spins as before. On the C6 a light sleep may power the top domain down too (with peripheral
  retention), so a deep sleep there needs both PD_TOP_PD_EN and the deep-sleep flag that
  `pmu_sleep_start` leaves for the ROM in LP_AON_STORE9 bit 0 (IDF 5.1 onward: checked in v5.1,
  v5.1.5, v5.3.6 and v5.5.5; esp-hal 1.2.3 writes it the same way before SLEEP_REQ).
- On the C3, RTC_CNTL now survives every reset, as on the S3 and on silicon, not only the wake:
  after `esp_restart()` the STORE registers (boot time, clock calibration, the wake stub address),
  CLK_CONF and the RTC timer carry on, so the RTC time is continuous across it.
- RTC memories are always kept. Power-down of RTC FAST/SLOW memory (PWC) is not modelled.
- Entry is synchronous at SLEEP_EN / SLEEP_REQ, without the analog sequencing delays.
- The wake can land up to one tick-deferral window late: the RTC timer is compared when device
  ticks are flushed, and no deadline is added for it.
- The C3's RTC FAST memory CRC is CRC-32/ISO-HDLC, as on the classic chip; the hardware's
  parameters are undocumented.
- On the C6, the PMU is plain register RAM that a reset re-creates. Only the wake cause
  (PMU_SLP_WAKEUP_STATUS0) is carried across the wake.
