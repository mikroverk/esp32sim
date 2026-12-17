# PCF8523 on a custom ESP32-S3 board

Build with `pio run` here. Run from the repository root with the S3 ROM installed:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x68:pcf8523 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-pcf8523/.pio/build/esp32s3/bootloader.bin --ptable examples/custom-pcf8523/.pio/build/esp32s3/partitions.bin --app examples/custom-pcf8523/.pio/build/esp32s3/firmware.bin --max-seconds 5 --no-dump
```

The device starts at 2000-01-01 with oscillator-stop set. The sketch sets it to
2026-12-05 when it sees that flag. It advances with guest time, not host wall time.
The Rust model also provides `set_epoch` for a host constructing the device; the
custom-board CLI does not currently expose that setter.
