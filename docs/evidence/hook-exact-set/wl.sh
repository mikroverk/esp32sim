#!/bin/bash
# wl.sh NAME: the CLI binary and arguments of workload NAME on one line (binary first). ROM_DIR holds
# the mask ROM ELFs, FW_DIR the hello demos (web/wasm/fw/public), WL_DIR the gatt_server builds (build.sh)
# and pocket-tank-flash.bin (pocket-tank-image.py).
R=${ROM_DIR:?}; F=${FW_DIR:?}; W=${WL_DIR:?}
g() { local d=$W/$1/build; echo "--boot rom --flash-mb 4 --bootloader $d/bootloader/bootloader.bin --ptable $d/partition_table/partition-table.bin --app $d/$2.bin --elf $d/$2.elf --ble"; }
case $1 in
  classic-gatt)  echo "esp32sim --chip esp32 --rom $R/esp32_rev300_rom.elf $(g gatt_server-esp32 gatt_server_demos)";;
  s3-gatt)       echo "esp32sim --chip s3 --rom $R/esp32s3_rev0_rom.elf $(g gatt_server-esp32s3 gatt_server_demos)";;
  c6-gatt)       echo "esp32sim-c6 --rom $R/esp32c6_rev0_rom.elf $(g gatt_server-esp32c6 gatt_server_demos)";;
  classic-hello) echo "esp32sim --chip esp32 --boot rom --rom $R/esp32_rev300_rom.elf --flash-mb 4 --bootloader $F/classic-hello-bootloader.bin --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin";;
  s3-hello)      echo "esp32sim --boot rom --rom $R/esp32s3_rev0_rom.elf --flash-mb 4 --bootloader $F/hello-bootloader.bin --ptable $F/hello-ptable.bin --app $F/hello_world.bin";;
  c3-hello)      echo "esp32sim-c3 --boot rom --rom $R/esp32c3_rev3_rom.elf --flash-mb 4 --bootloader $F/c3-hello-bootloader.bin --ptable $F/c3-hello-ptable.bin --app $F/c3-hello_world.bin";;
  c6-hello)      echo "esp32sim-c6 --boot rom --rom $R/esp32c6_rev0_rom.elf --flash-mb 4 --bootloader $F/c6-hello-bootloader.bin --ptable $F/c6-hello-ptable.bin --app $F/c6-hello_world.bin";;
  pocket-tank)   echo "esp32sim --flash-image $W/pocket-tank-flash.bin --boot rom --rom $R/esp32s3_rev0_rom.elf --board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8";;
  *) echo "unknown workload $1" >&2; exit 2;;
esac
