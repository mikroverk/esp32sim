# GPIO expanders on a custom ESP32-S3 board

Build with `pio run` in this directory. The sketch uses an MCP23017 at 0x20
and a PCF8574A at 0x38, on SDA 4 and SCL 5. From the repository root:

```sh
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x20:mcp23017 --device 0:0x38:pcf8574a --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-gpio-expanders/.pio/build/esp32s3/bootloader.bin --ptable examples/custom-gpio-expanders/.pio/build/esp32s3/partitions.bin --app examples/custom-gpio-expanders/.pio/build/esp32s3/firmware.bin --max-seconds 4 --no-dump
```

Observed serial output: `MCP:1 PCF:1` (repeats once per second).

Inputs default high. Custom-board control of individual expander pins and the
interrupt outputs are not yet exposed by the CLI.
