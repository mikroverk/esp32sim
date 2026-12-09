# CardKB2 on a custom ESP32-S3 board

Build with `pio run`. With ROMs installed, run from the repository root:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x5f:cardkb2 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-cardkb2/.pio/build/esp32s3/bootloader.bin --ptable examples/custom-cardkb2/.pio/build/esp32s3/partitions.bin --app examples/custom-cardkb2/.pio/build/esp32s3/firmware.bin --max-seconds 4 --no-dump
```

The keyboard starts empty. The library model exposes `CardKb2::press` for
translated key codes; CLI host input is not wired yet.
