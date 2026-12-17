# RDA5807M on a custom ESP32-S3 board

Build with `pio run` in this directory (PU2CLR RDA5807 1.1.9). From the repository root, with the ROM installed:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x10:rda5807m --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-rda5807m/.pio/build/esp32-s3-devkitc-1/bootloader.bin --ptable examples/custom-rda5807m/.pio/build/esp32-s3-devkitc-1/partitions.bin --app examples/custom-rda5807m/.pio/build/esp32-s3-devkitc-1/firmware.bin --max-seconds 4 --no-dump
```

Observed serial output: `Frequency=9470 RSSI=60`.
