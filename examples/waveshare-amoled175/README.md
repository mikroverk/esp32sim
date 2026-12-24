# Waveshare ESP32-S3-Touch-AMOLED-1.75

Runs five of Waveshare's Arduino sketches, unmodified, on `--board waveshare-amoled175`
([boards.md](../../docs/boards.md#waveshare-amoled175--waveshare-esp32-s3-touch-amoled-175)):
`01_HelloWorld` (Arduino_GFX on the CO5300), `10_Touch_CST9217` (SensorLib on the CST9217,
interrupt driven), `07_LVGL_SD_Test` (`SD_MMC` on the microSD socket),
`03_LVGL_PCF85063_simpleTime` (SensorLib on the PCF85063A) and `05_LVGL_AXP2101_ADC_Data`
(XPowersLib on the AXP2101). Nothing of theirs is in this repository.

Sources: [waveshareteam/ESP32-S3-Touch-AMOLED-1.75](https://github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75)
(Apache-2.0) at `54816190c194c3a9cf612f85063899c89b18a776`, with the libraries that commit bundles
(GFX Library for Arduino 1.6.4, SensorLib 0.3.1, LVGL 8.4.0, XPowersLib 0.2.6) and Arduino-ESP32 3.3.10 (ESP-IDF 5.5), as its
`10_Touch_CST9217/README.md` says. Checked with arduino-cli 1.6.0.

## Build

```sh
git clone https://github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75 ws175
git -C ws175 checkout 54816190c194c3a9cf612f85063899c89b18a776
arduino-cli core install esp32:esp32@3.3.10 \
  --additional-urls https://espressif.github.io/arduino-esp32/package_esp32_index.json
for s in 01_HelloWorld 10_Touch_CST9217 07_LVGL_SD_Test 03_LVGL_PCF85063_simpleTime 05_LVGL_AXP2101_ADC_Data; do
  arduino-cli compile --fqbn "esp32:esp32:esp32s3:FlashSize=16M,PartitionScheme=app3M_fat9M_16MB" \
    --libraries ws175/examples/arduino/libraries --output-dir build/$s ws175/examples/arduino/$s
done
```

## Display

```sh
B=build/01_HelloWorld/01_HelloWorld.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --max-seconds 3 --no-dump --tft-png hello.png --gram-png hello-gram.png
```

The console prints `Arduino_GFX Hello World example` and no `gfx->begin() failed!`. The report
is three lines:

```
[amoled175] size=466x466 frames=135 pixels=217289 touch_contact_reports=0
[amoled175] display_on=true sleeping=false brightness=128
[amoled175] power_off_requested=false
```

The second is the panel's display state: Arduino_GFX wakes the CO5300 and turns it on, and the
sketch calls `gfx->setBrightness(128)`. `hello.png` is not dimmed by it; the page is. The third is
the power chip's: no sketch here asks the AXP2101 to switch off ([Power](#power)). At 3 s the
sketch has drawn a red `Hello World!` at (10, 10) on black, and has not yet started the random
text of its loop (5 s). `hello.png` is 466×466 and `hello-gram.png` 932×932 (the same memory at 2×):

```
3daac601ab97d4e013b611684d36663c03a113be2bc1aec00c76057065fc69da  hello.png
c29b5cc17c2e907b3fb46bb369e8791819a68b2c495ac32364df5bc2a7994378  hello-gram.png
```

These are the emulator's pixels on two runs of one build, not a photograph of a board.

## Touch

```sh
B=build/10_Touch_CST9217/10_Touch_CST9217.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --script examples/waveshare-amoled175/touch.txt --max-seconds 4 --no-dump
```

`touch.txt` taps the panel at (120, 340) and at (400, 60). The sensor is half a turn from the
panel, so the raw coordinates are (465 − x, 465 − y): (345, 125) and (65, 405). The sketch reads
the controller only after a falling edge on GPIO 11, and prints:

```
Touch controller: CST9217
Supported touch points: 2
Reporting raw controller coordinates.
Touch points: 1
  Point 1: raw_x=345 raw_y=125
Touch points: 1
  Point 1: raw_x=65 raw_y=405
```

The report's first line ends `touch_contact_reports=2`. Add `--vcd touch.vcd` to see `gpio11` fall at 2 s
and 3 s. At each lift, at 2.3 s and 3.3 s, it rises, falls again a cycle later for the release
report and rises 1 ms after that. The sketch reads that report and prints nothing for it. With `--web 8766` in place of `--max-seconds`, click the panel
at `http://127.0.0.1:8766/run.html`.

## Two contacts

```sh
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --script examples/waveshare-amoled175/pinch.txt --max-seconds 4 --no-dump --vcd pinch.vcd
```

`pinch.txt` is two gestures; the fourth field of `touch` is the contact. In the first, contacts 0
and 1 land 100 apart at panel (183, 233) and (283, 233), move out to (133, 233) and (333, 233), and
contact 1 lifts first. In the second they land at (100, 100) and (300, 300) and contact 0 lifts
first. With raw = (465 − x, 465 − y) the same sketch prints eight reports:

```
Touch points: 1
  Point 1: raw_x=282 raw_y=232
Touch points: 2
  Point 1: raw_x=282 raw_y=232
  Point 2: raw_x=182 raw_y=232
Touch points: 2
  Point 1: raw_x=332 raw_y=232
  Point 2: raw_x=182 raw_y=232
Touch points: 2
  Point 1: raw_x=332 raw_y=232
  Point 2: raw_x=132 raw_y=232
Touch points: 1
  Point 1: raw_x=332 raw_y=232
Touch points: 1
  Point 1: raw_x=365 raw_y=365
Touch points: 2
  Point 1: raw_x=365 raw_y=365
  Point 2: raw_x=165 raw_y=165
Touch points: 1
  Point 1: raw_x=165 raw_y=165
```

The report's first line ends `touch_contact_reports=8`. In `pinch.vcd`, `gpio11` goes low ten times: for
the eight reports (2.0, 2.1, 2.2, 2.3, 2.4, 3.0, 3.1 and 3.2 s) and for the two release reports,
when the last contact lifts (2.6 and 3.4 s). The first is the trace's first transition of that
signal, from `x` to low; the other nine are from high to low, and all but the one at 3.0 s come
one CPU cycle after a rise. A release report holds it low for 1 ms: it is high from 2.601 s and
from 3.401 s. The sketch prints neither a contact's number nor a report with no contact:
`cargo test -p esp32s3 --test waveshare_amoled175` reads those from the controller. On
the page, touch with two fingers, or hold Alt while pressing the mouse for a contact opposite the
pointer.

## microSD

```sh
mkdir -p card/data && printf 'hello from the card\n' > card/hello.txt
tools/make-sd-image.py card.img card
B=build/07_LVGL_SD_Test/07_LVGL_SD_Test.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --sd card.img --max-seconds 8 --no-dump --tft-png sd.png
```

`card.img` must hold a FAT32 volume. `tools/make-sd-image.py` makes one, 64 MiB unless `--size-mib`
says otherwise, with what the folder `card` holds: here an empty directory `data` and a 20-byte
`hello.txt`. It needs Python 3 and nothing else, and does not overwrite an image. The sketch puts the
SDMMC host on CLK 2, CMD 1 and D0 3, mounts the card with one data line, and prints its type, its
size and its root directory, on the console and on the panel:

```
SD_MMC Card Type: SDHC
SD_MMC Card Size: 64MB
Listing directory: /
  DIR : data
  FILE: hello.txt  SIZE: 20
```

The run ends with `[sdmmc] 35 commands (2 unanswered), 2256 bytes read, 0 written`. An empty card
(`tools/make-sd-image.py empty.img`) gives the first three lines. Without `--sd` the sketch prints
`Card Mount Failed` and `No SD_MMC card attached`.

## Clock

```sh
B=build/03_LVGL_PCF85063_simpleTime/03_LVGL_PCF85063_simpleTime.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --max-seconds 21 --no-dump --tft-png clock.png
```

The sketch finds the PCF85063A with SensorLib's `SensorPCF85063` (no `Failed to find PCF8563`),
sets it to 2024-09-24 11:09:41, and reads it once a second, on the console and on the panel. The
chip counts emulated seconds, so the 20 lines of this run start at `Sec :42`, pass `Sec :59` and
carry into the minute:

```
 Year :2024 Month:9 Day :24 Hour:11 Minute:9 Sec :42
 Year :2024 Month:9 Day :24 Hour:11 Minute:9 Sec :43
 ...
 Year :2024 Month:9 Day :24 Hour:11 Minute:9 Sec :59
 Year :2024 Month:9 Day :24 Hour:11 Minute:10 Sec :0
 Year :2024 Month:9 Day :24 Hour:11 Minute:10 Sec :1
```

The report is `[amoled175] size=466x466 frames=53 pixels=882196 touch_contact_reports=0`,
`[amoled175] display_on=true sleeping=false brightness=255` and
`[amoled175] power_off_requested=false`, and `clock.png` shows `11:10:01` over `24-09-2024`:

```
b454376129cf047b9548f492cb4760b3d3d2fcc6e64ddbc18616fac8c8899c8f  clock.png
```

The time is the board's, never the host's: two runs print the same lines and write the same file. A firmware
that keeps the time the board already has, rather than setting it, starts from 2000-01-01 with the
oscillator-stop flag set, as a board without a battery does; `--rtc-epoch S` starts the clock set to S
(Unix seconds, UTC) instead. This sketch sets its own time, so it prints the same lines with or
without it.

## Power

```sh
B=build/05_LVGL_AXP2101_ADC_Data/05_LVGL_AXP2101_ADC_Data.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --wifi ssid=luckfox,psk=12345678 --max-seconds 12 --no-dump --tft-png power.png
```

The sketch waits in `setup()` until it has joined a Wi-Fi network named `luckfox`; `--wifi` is that
network. It then starts an access point of its own, finds the AXP2101 with XPowersLib, prints
`Setup done`, and from then on writes what it reads from the chip on the panel, not on the
console. `power.png` reads:

```
power Temperature: 25.00*C
isCharging: NO
isDischarge: YES
isStandby: NO
isVbusIn: NO
isVbusGood: NO
Charger Status: not charging
Battery Voltage: 3900mV
Vbus Voltage: 0mV
System Voltage: 3900mV
Battery Percent: 60%
```

That is the battery the board starts with and the model's die temperature
([boards.md](../../docs/boards.md#power-on-the-amoled-175)); none of it is a measurement. With
`--script examples/waveshare-amoled175/power.txt`, which plugs USB power in and sets the battery
to 4100 mV at 87 % before the sketch reads the chip, `power-usb.png` reads `isCharging: YES`,
`isDischarge: NO`, `isVbusIn: YES`, `isVbusGood: YES`, `Charger Status: constant charge`,
`Battery Voltage: 4100mV`, `Vbus Voltage: 5000mV`, `System Voltage: 5000mV` and
`Battery Percent: 87%`.

`--script examples/waveshare-amoled175/power-key.txt` presses the PWR key. The sketch reads the
interrupt status once, on its first pass through `loop()`: it sets `pmu_flag` in `setup()` and
nothing sets it again. So a press counts only between its `enableIRQ` and that pass, and the
script waits for the console's `I am LVGL_Arduino` to put a 1 ms press there. The console then
prints `Disable ADC`: the sketch has switched off the four ADC channels and battery detection.
`power-key.png` reads `power Temperature: 385.70*C` (XPowersLib's conversion of a reading of 0),
0 mV three times and still `Battery Percent: 60%`: with detection off the chip takes the battery
to be present, and the percentage is the host's.

```
8bfd7332ab533d06854525ef417e54dd755b1f7e440c1482db03c8145e515dfd  power.png
1a1481f438aa00e9e869d8959961301f51b3b64bcd75f36f64f8d02d4dc9242a  power-usb.png
ef9da03bb01ccf7aa0e22ef5d7687b144a373baed08196ca691927e1a10dc505  power-key.png
```

As above, these are the emulator's pixels on two runs of one build, not a photograph of a board.
With `--web 8766` in place of `--max-seconds`, the USB power box and the battery fields under the
panel at `http://127.0.0.1:8766/run.html` change the readings as the script does.
