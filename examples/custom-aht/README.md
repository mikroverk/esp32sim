# AHT10 / AHT21 custom board

Build with `pio run -d examples/custom-aht`. The sketch uses Adafruit AHTX0 2.0.6
and Wire on GPIO 8 (SDA) and 9 (SCL). Run each model separately:

```sh
H=examples/custom-aht/.pio/build/s3
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x38:aht10 --boot rom --bootloader "$H/bootloader.bin" --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x38:aht21 --boot rom --bootloader "$H/bootloader.bin" --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump
```

Both runs printed `AHT temperature 25.00 C humidity 50.00 %`.
