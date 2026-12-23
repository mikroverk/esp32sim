# ILI9225 over hardware SPI on a custom ESP32-S3 board

Build with `pio run -d examples/custom-ili9225-spi` (TFT_22_ILI9225 1.4.5). The hardware-SPI
constructor drives SPI2 on the S3's default pins (SCK 12, MOSI 11), with CS 10 and RS 9 as GPIOs.
From the repository root, with the ROMs in `roms/`:

```sh
H=examples/custom-ili9225-spi/.pio/build/esp32-s3-devkitc-1
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 12:11:10:9:ili9225 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump \
  --tft-png ili9225.png
```

Observed (on `main` the spec is refused as an unknown model):

```text
ILI9225:DRAWN
[emu] tft: 470 RAMWR, 44616 pixels, madctl=0x0
```

`RAMWR` counts R22h index writes: the library sends one per `drawPixel`. The software-SPI
constructor, `TFT_22_ILI9225 tft(8, 9, 10, 11, 12, -1)`, gives the same picture pixel for pixel.
