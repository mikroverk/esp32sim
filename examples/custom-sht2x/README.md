# SHT2x family on a custom ESP32-S3 board

Build from this directory with `pio run`. The `htu21d` environment uses Adafruit
HTU21DF 1.1.2 for both HTU21D and SHT21; `si7021` uses Adafruit Si7021 1.5.3.
From the repository root, with the ROMs installed in `roms/`:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x40:htu21d --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-sht2x/.pio/build/htu21d/bootloader.bin --ptable examples/custom-sht2x/.pio/build/htu21d/partitions.bin --app examples/custom-sht2x/.pio/build/htu21d/firmware.bin --max-seconds 4 --no-dump
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x40:sht21 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-sht2x/.pio/build/htu21d/bootloader.bin --ptable examples/custom-sht2x/.pio/build/htu21d/partitions.bin --app examples/custom-sht2x/.pio/build/htu21d/firmware.bin --max-seconds 4 --no-dump
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x40:si7021 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-sht2x/.pio/build/si7021/bootloader.bin --ptable examples/custom-sht2x/.pio/build/si7021/partitions.bin --app examples/custom-sht2x/.pio/build/si7021/firmware.bin --max-seconds 4 --no-dump
```

Observed guest output for HTU21D and SHT21 respectively:

```text
T:24.9974 RH:49.9998
T:24.9974 RH:49.9998
```

Observed guest output for Si7021:

```text
MODEL:3 REV:2
RH:50.0036 T:24.9974
```
