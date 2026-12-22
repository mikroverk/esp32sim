#!/bin/sh
# emu-nmea.sh ESP32SIM_BIN_DIR BUILD_ROOT ROM_DIR: run the nmea image of each chip with nmea.script (UART1 at 9600)
# and print its counts and the instruction counts.
BIN=$1; B=$2; ROM=$3; HERE=$(cd "$(dirname "$0")" && pwd)
run() {   # chip-binary chip-args rom target
  D=$B/nmea-$4
  "$BIN/$1" $2 --boot rom --rom "$ROM/$3" --bootloader "$D/bootloader/bootloader.bin" \
    --ptable "$D/partition_table/partition-table.bin" --app "$D/uart_nmea.bin" --max-seconds 13 --no-dump --console uart0 \
    --script "$HERE/nmea.script" --script-uart-crlf 2>&1 | grep -a -E "^NMEA b|insns" | sed "s/^/$4 /"
}
run esp32sim "--chip esp32" esp32_rev300_rom.elf esp32
run esp32sim "" esp32s3_rev0_rom.elf esp32s3
run esp32sim-c3 "" esp32c3_rev3_rom.elf esp32c3
run esp32sim-c6 "" esp32c6_rev0_rom.elf esp32c6
