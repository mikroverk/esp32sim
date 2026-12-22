#!/bin/sh
# emu-rxcount.sh ESP32SIM_BIN_DIR BUILD_ROOT ROM_DIR: run the rxcount image of each chip in the emulator, answering
# READY4-6 with the bursts the image expects (1000 bytes, 1000 bytes, "?\n"), and print its RXSTAT lines and the
# instruction counts.
BIN=$1; B=$2; ROM=$3
BURST=$(python3 -c "print(''.join('0123456789abcdefghijklmnopqrstuvwxyz'[i % 36] for i in range(1000)), end='')")
run() {   # chip-binary chip-args rom build
  D=$B/rxcount-$4
  "$BIN/$1" $2 --boot rom --rom "$ROM/$3" --bootloader "$D/bootloader/bootloader.bin" \
    --ptable "$D/partition_table/partition-table.bin" --app "$D/uart_rxcount.bin" --max-seconds 20 --no-dump --console uart0 \
    --inject-on READY4 --inject "$BURST" --inject-on READY5 --inject "$BURST" --inject-on READY6 --inject '?\n' 2>&1 |
    grep -a -E "RXSTAT|DONE|instructions|insns" | sed "s/^/$4 /"
}
run esp32sim "--chip esp32" esp32_rev300_rom.elf esp32
run esp32sim "" esp32s3_rev0_rom.elf esp32s3
run esp32sim-c3 "" esp32c3_rev3_rom.elf esp32c3
run esp32sim-c6 "" esp32c6_rev0_rom.elf esp32c6
