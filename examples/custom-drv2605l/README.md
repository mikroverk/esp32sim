# DRV2605L on a custom ESP32-S3 board

Build with `pio run` in this directory (Adafruit DRV2605 Library 1.2.4). From the repository root, with the ROM installed:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x5a:drv2605l --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-drv2605l/.pio/build/esp32-s3-devkitc-1/bootloader.bin --ptable examples/custom-drv2605l/.pio/build/esp32-s3-devkitc-1/partitions.bin --app examples/custom-drv2605l/.pio/build/esp32-s3-devkitc-1/firmware.bin --max-seconds 4 --no-dump
```
