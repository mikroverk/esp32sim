# TCS34725 on a custom ESP32-S3 board

Build with `pio run -d examples/custom-tcs34725` (Adafruit TCS34725 1.4.4).
From the repository root, with the ROMs in `roms/`:

```sh
H=examples/custom-tcs34725/.pio/build/esp32-s3-devkitc-1
ESP32SIM_ROM_DIR="$PWD/roms" target/release/esp32sim --chip esp32s3 --board custom \
  --device 0:0x29:tcs34725 --boot rom --bootloader "$H/bootloader.bin" \
  --ptable "$H/partitions.bin" --app "$H/firmware.bin" --max-seconds 5 --no-dump
```

Observed:

```text
TCS:RAW:30:40:20:100
TCS:SCALED:1200:1600:800:4000
```
