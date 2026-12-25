# GC9B72 over hardware SPI on a custom ESP32-S3 board

Build with `pio run -d examples/custom-gc9b72-spi` (Arduino_GC9B72 1.0.0, commit e8ad9e6, on GFX
Library for Arduino 1.5.5). `Arduino_ESP32SPI` drives SPI2 on SCK 12 and MOSI 11, with CS 10 and
D/C 9 as GPIOs. From the repository root, with the ROMs in `roms/`:

```sh
H=examples/custom-gc9b72-spi/.pio/build/esp32-s3-devkitc-1
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 12:11:10:9:gc9b72 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump \
  --tft-png gc9b72.png
```

Observed (on `main` the spec is refused as an unknown model):

```text
GC9B72:DRAWN
[emu] tft: 150 RAMWR, 152714 pixels, madctl=0x0
```

The PNG is the square 360×360 RAM; the round glass hides its corners. `Arduino_SWSPI` on the same
pins gives the same picture pixel for pixel.
