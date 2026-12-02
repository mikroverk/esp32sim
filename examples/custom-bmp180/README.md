# BMP180 on a custom ESP32-S3 board

Build with `pio run -d examples/custom-bmp180`. The sketch uses Wire on GPIO 8/9 and the unmodified Adafruit BMP085 Library 1.2.4.

From the repository root, after fetching ROMs into `roms/` and building the release CLI:

```sh
ESP32SIM_ROM_DIR=$PWD/roms target/release/esp32sim --chip esp32s3 --board custom --device 0:0x77:bmp180 --boot rom --bootloader examples/custom-bmp180/.pio/build/esp32-s3-devkitc-1/bootloader.bin --ptable examples/custom-bmp180/.pio/build/esp32-s3-devkitc-1/partitions.bin --app examples/custom-bmp180/.pio/build/esp32-s3-devkitc-1/firmware.bin --max-seconds 5 --no-dump
```

Observed serial output:

```text
Temperature 15.0 C
Pressure 69964 Pa
```
