# BMP388 / BMP390 on a custom ESP32-S3 board

Build with `cd examples/custom-bmp3 && pio run`. Uses Adafruit BMP3XX 2.1.6 over I2C bus 0 on GPIO 4/5, address 0x77.

From the repository root, run either command:

```sh
ESP32SIM_ROM_DIR=$PWD/roms target/release/esp32sim --chip esp32s3 --board custom --device 0:0x77:bmp388 --flash-mb 8 --boot rom --bootloader examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/bootloader.bin --ptable examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/partitions.bin --app examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/firmware.bin --max-seconds 5 --no-dump
ESP32SIM_ROM_DIR=$PWD/roms target/release/esp32sim --chip esp32s3 --board custom --device 0:0x77:bmp390 --flash-mb 8 --boot rom --bootloader examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/bootloader.bin --ptable examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/partitions.bin --app examples/custom-bmp3/.pio/build/esp32-s3-devkitc-1/firmware.bin --max-seconds 5 --no-dump
```

Observed guest output:

```text
BMP:CHIP:50
BMP:READ:25.000:101324.99
```

The `bmp390` run printed `BMP:CHIP:60` and the same reading.
