# ST7920 128x64 in serial mode on a custom ESP32-S3 board

Build with `pio run -d examples/custom-st7920-spi` (U8g2 2.36.18). Two environments draw the same
picture: `sw` with `U8G2_ST7920_128X64_F_SW_SPI` (the sketch toggles SCLK 12, SID 11 and CS 10) and
`hw` with `U8G2_ST7920_128X64_F_HW_SPI` (SPI2 on the S3's default FSPI pins SCK 12 and MOSI 11, CS 10
held high with a GPIO; the ST7920's CS is active high). From the repository root, with the ROMs in
`roms/`, for either environment:

```sh
H=examples/custom-st7920-spi/.pio/build/sw
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 12:11:10:st7920 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump \
  --tft-png st7920.png
```

Observed, `sw` and `hw` alike (on `main` the spec is refused: `unknown model "st7920"`):

```text
ST7920:DRAWN
[emu] st7920: 1024 GDRAM words, display on, graphics on
```

The two PNGs are identical: a frame, a box, a disc, a line along row 31 and two strings, one in each
half of the glass.
