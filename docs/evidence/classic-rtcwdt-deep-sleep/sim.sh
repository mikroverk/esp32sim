#!/bin/sh
# sim.sh ESP32SIM BUILD_DIR SECONDS: boot one probe build from the classic rev 3.0 ROM through all its boots.
B=$2; APP=$(ls "$B"/*.bin | grep -v -e bootloader -e partition | head -1)
"$1" --chip esp32 --boot rom --rom "${ROM:-$HOME/.espressif/tools/esp-rom-elfs/20241011/esp32_rev300_rom.elf}" \
  --bootloader "$B/bootloader/bootloader.bin" --ptable "$B/partition_table/partition-table.bin" --app "$APP" \
  --max-seconds "$3" --no-dump
