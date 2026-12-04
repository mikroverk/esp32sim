# ILI9341 over hardware SPI on a custom ESP32-S3 board

Build with `pio run -d examples/custom-ili9341-spi` (Adafruit ILI9341 1.6.2). The two-pin
constructor drives SPI2 on the S3's default pins (SCK 12, MOSI 11), with CS 10 and D/C 9.
From the repository root, with the ROMs in `roms/`:

```sh
H=examples/custom-ili9341-spi/.pio/build/esp32-s3-devkitc-1
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 12:11:10:9:ili9341 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump \
  --tft-png ili9341.png
```

Observed (on `main` the same run reports `0 RAMWR, 0 pixels`: hardware SPI never reached the panel):

```text
ILI9341:DRAWN
[emu] tft: 186 RAMWR, 94961 pixels, madctl=0x48
```
