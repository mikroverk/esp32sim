# PN532 on a custom ESP32-S3 board

Build with `pio run` in this directory. The sketch uses Adafruit PN532 1.3.4 over I2C (SDA 4, SCL 5).
From the repository root, with the S3 ROM installed:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x24:pn532 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-pn532/.pio/build/esp32s3/bootloader.bin --ptable examples/custom-pn532/.pio/build/esp32s3/partitions.bin --app examples/custom-pn532/.pio/build/esp32s3/firmware.bin --max-seconds 4 --no-dump
```

The default tag has UID `DE AD BE EF`. Programmatic users may use `Pn532::set_tag` to replace or remove it; the CLI does not yet expose card changes.

Observed guest output:

```text
FW:32010607
UID:DEADBEEF
```

The library also attempts to configure its unused IRQ and reset pins and the ESP32 Arduino core reports invalid pin warnings.
