#!/bin/sh
# Run Waveshare's 02_RGB example on the emulated Waveshare ESP32-C5-MINI-KIT.
#   C5_RGB_DIR=/path/to/02_RGB examples/waveshare-c5-mini/run.sh [--max-seconds 5]
# The firmware: github.com/waveshareteam/ESP32-C5-MINI-KIT, examples/ESP-IDF/02_RGB (commit 9eb18f42),
# built with ESP-IDF 5.5.4: `idf.py set-target esp32c5 build`. The C5 ECO2 mask ROM comes from
# tools/fetch-rom-elfs.sh (set ESP32SIM_ROM_DIR to that directory).
set -e
cd "$(dirname "$0")/../.."
B="${C5_RGB_DIR:?set C5_RGB_DIR to the built 02_RGB project}/build"
[ -f "$B/02_RGB.bin" ] || { echo "no $B/02_RGB.bin: build 02_RGB (idf.py set-target esp32c5 build)" >&2; exit 2; }
[ -x target/release/esp32sim-c5 ] || cargo build --release -p esp32sim
exec ./target/release/esp32sim-c5 --boot rom --flash-mb 4 --board waveshare-c5-mini \
    --bootloader "$B/bootloader/bootloader.bin" --ptable "$B/partition_table/partition-table.bin" \
    --app "$B/02_RGB.bin" --elf "$B/02_RGB.elf" "$@"
