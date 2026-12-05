#!/bin/bash
# Alternate two classic builds on the uart_stress app (stress-firmware/); one line per run: build user-seconds insns.
# usage: stress.sh BIN_DIR ROM_DIR STRESS_BUILD_DIR PAIRS   (BIN_DIR holds main-esp32sim and branch-esp32sim)
P=$1; R=$2/esp32_rev300_rom.elf; B=$3
for i in $(seq 1 $4); do if [ $((i % 2)) = 1 ]; then o="main branch"; else o="branch main"; fi
  for v in $o; do /usr/bin/time -p $P/$v-esp32sim --chip esp32 --rom $R --board esp32dev --boot rom --no-dump --console uart0 --flash-mb 4 \
      --bootloader $B/bootloader/bootloader.bin --ptable $B/partition_table/partition-table.bin --app $B/uart_stress.bin \
      --exit-on UART_STRESS_DONE --max-seconds 60 2>&1 >/dev/null \
    | awk -v v=$v '/stop:/{match($0,/core0 [0-9]+/); s=substr($0,RSTART,RLENGTH)} /^user/{u=$2} END{print v, u, s}'; done; done
