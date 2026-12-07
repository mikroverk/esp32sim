# TMP102 and MAX30205 on a custom ESP32-S3

Two builds use the unmodified SparkFun TMP102 1.1.2 and ProtoCentral MAX30205 3.0.0 libraries, respectively. From the repository root, with PlatformIO and an S3 ROM ELF in `roms/`:

```sh
pio run -d examples/custom-tmp102 -e tmp102 -e max30205
cargo +1.99.0 build --release -p esp32sim --bin esp32sim
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x48:tmp102 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-tmp102/.pio/build/tmp102/bootloader.bin --ptable examples/custom-tmp102/.pio/build/tmp102/partitions.bin --app examples/custom-tmp102/.pio/build/tmp102/firmware.bin --max-seconds 5 --no-dump
target/release/esp32sim --chip esp32s3 --board custom --device 0:0x48:max30205 --boot rom --rom roms/esp32s3_rev0_rom.elf --bootloader examples/custom-tmp102/.pio/build/max30205/bootloader.bin --ptable examples/custom-tmp102/.pio/build/max30205/partitions.bin --app examples/custom-tmp102/.pio/build/max30205/firmware.bin --max-seconds 5 --no-dump
```

Observed application output:

```text
TMP:C:25.0000
TMP:EM:25.0000
TMP:LIMITS:20.0000:30.0000
```

```text
MAX:C:37.00000
MAX:F:98.6000
```
