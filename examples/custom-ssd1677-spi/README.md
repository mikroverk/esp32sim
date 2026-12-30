# SSD1677 800x480 e-paper on a custom ESP32-S3 board

Build with `pio run -d examples/custom-ssd1677-spi` (GxEPD2 1.6.9). The sketch drives a 4.26"
GDEQ0426T82 panel over SPI2 on the S3's default FSPI pins, SCK 12 and MOSI 11, with CS 10, D/C 9,
RST 8 and BUSY 7. From the repository root, with the ROMs in `roms/`:

```sh
H=examples/custom-ssd1677-spi/.pio/build/esp32s3
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 12:11:10:9:8:7:ssd1677 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 10 --no-dump \
  --tft-png ssd1677.png
```

Observed (GxEPD2 prints how long BUSY stayed high, in microseconds):

```text
_Update_Full : 1567000
_Update_Full : 1567000
SSD1677:FULL
_Update_Part : 499000
_PowerOff : 138000
SSD1677:DRAWN
[emu] ssd1677: 3 refreshes, 291600 RAM bytes, deep sleep
```

The PNG shows a frame, a box, a disc and two lines of text. The second line, "partial refresh", is
drawn by the partial refresh. The first full refresh is GxEPD2 clearing the panel.
