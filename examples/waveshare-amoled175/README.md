# Waveshare ESP32-S3-Touch-AMOLED-1.75

Runs three of Waveshare's Arduino sketches, unmodified, on `--board waveshare-amoled175`
([boards.md](../../docs/boards.md#waveshare-amoled175--waveshare-esp32-s3-touch-amoled-175)):
`01_HelloWorld` (Arduino_GFX on the CO5300), `10_Touch_CST9217` (SensorLib on the CST9217,
interrupt driven) and `07_LVGL_SD_Test` (`SD_MMC` on the microSD socket). Nothing of theirs is
in this repository.

Sources: [waveshareteam/ESP32-S3-Touch-AMOLED-1.75](https://github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75)
(Apache-2.0) at `54816190c194c3a9cf612f85063899c89b18a776`, with the libraries that commit bundles
(GFX Library for Arduino 1.6.4, SensorLib 0.3.1, LVGL 8.4.0) and Arduino-ESP32 3.3.10 (ESP-IDF 5.5), as its
`10_Touch_CST9217/README.md` says. Checked with arduino-cli 1.6.0.

## Build

```sh
git clone https://github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75 ws175
git -C ws175 checkout 54816190c194c3a9cf612f85063899c89b18a776
arduino-cli core install esp32:esp32@3.3.10 \
  --additional-urls https://espressif.github.io/arduino-esp32/package_esp32_index.json
for s in 01_HelloWorld 10_Touch_CST9217 07_LVGL_SD_Test; do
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
line is `[amoled175] size=466x466 frames=135 pixels=217289 touch_contact_reports=0`. At 3 s the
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

`Supported touch points: 2` is SensorLib's constant for the chip; the model reports one contact.
The report line ends `touch_contact_reports=2`. Add `--vcd touch.vcd` to see `gpio11` fall at 2 s
and 3 s. At each lift, at 2.3 s and 3.3 s, it rises, falls again a cycle later for the release
report and rises 1 ms after that. The sketch reads that report and prints nothing for it. With `--web 8766` in place of `--max-seconds`, click the panel
at `http://127.0.0.1:8766/run.html`.

## microSD

```sh
B=build/07_LVGL_SD_Test/07_LVGL_SD_Test.ino
target/release/esp32sim --chip s3 --board waveshare-amoled175 --boot rom --flash-mb 16 --psram-mb 8 \
  --bootloader $B.bootloader.bin --ptable $B.partitions.bin --app $B.bin \
  --sd card.img --max-seconds 8 --no-dump --tft-png sd.png
```

`card.img` must hold a FAT32 volume (`tests/sd_image.rs` lays one out). The sketch puts the SDMMC
host on CLK 2, CMD 1 and D0 3, mounts the card with one data line, and prints its type, its size
and its root directory, on the console and on the panel. With a 64 MiB card that holds a directory
`data` and a 20-byte `hello.txt`:

```
SD_MMC Card Type: SDHC
SD_MMC Card Size: 64MB
Listing directory: /
  DIR : data
  FILE: hello.txt  SIZE: 20
```

The run ends with `[sdmmc] 35 commands (2 unanswered), 2256 bytes read, 0 written`. The empty
64 MiB card of `sd_image::fat32` gives the first three lines. Without `--sd` the sketch prints
`Card Mount Failed` and `No SD_MMC card attached`.
