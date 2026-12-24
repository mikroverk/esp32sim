#!/bin/bash
# wl.sh NAME: prints the CLI binary and arguments of workload NAME. ROM_DIR: Espressif's esp-rom-elfs 20241011;
# FW_DIR: web/wasm/fw/public; ROM2_DIR: web/wasm/fw (the S31 ROM); REPO: this repository; WL_DIR: the images build.sh and
# build-arduino.sh make, and flood.txt; PT: a pocket-tank flash image (16 MB, merged).
R=${ROM_DIR:?}; F=${FW_DIR:?}; W=${WL_DIR:?}; G=$W
idf() { echo "--boot rom --flash-mb 4 --bootloader $1/build/bootloader/bootloader.bin --ptable $1/build/partition_table/partition-table.bin --app $1/build/$2.bin --elf $1/build/$2.elf"; }
ino() { echo "--boot rom --flash-mb 4 --console uart0 --bootloader $W/$1/busy_poll.ino.bootloader.bin --ptable $W/$1/busy_poll.ino.partitions.bin --app $W/$1/busy_poll.ino.bin"; }
C="esp32sim --chip esp32 --rom $R/esp32_rev300_rom.elf"; S="esp32sim --chip s3 --board none --psram-mb 0 --rom $R/esp32s3_rev0_rom.elf"
wifi="--wifi ssid=demo,chan=6,psk=demo-password --net none,epoch=1700000000"
case $1 in
  classic-crypto) echo "$C $(idf $W/crypto_loop-esp32 crypto_loop)";;
  s3-crypto)      echo "$S $(idf $W/crypto_loop-esp32s3 crypto_loop)";;
  classic-http)   echo "$C $(idf $W/http_request-esp32 http_request) $wifi";;
  s3-http)        echo "$S $(idf $W/http_request-esp32s3 http_request) $wifi";;
  classic-gatt)   echo "$C $(idf $G/gatt_server-esp32 gatt_server_demos) --ble --script $W/flood.txt";;
  s3-gatt)        echo "$S $(idf $G/gatt_server-esp32s3 gatt_server_demos) --ble --script $W/flood.txt";;
  classic-busy)   echo "$C $(ino busy_poll-esp32)";;
  s3-busy)        echo "$S $(ino busy_poll-esp32s3)";;
  classic-hello)  echo "$C --boot rom --flash-mb 4 --bootloader $F/classic-hello-bootloader.bin --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin";;
  s3-hello)       echo "esp32sim --boot rom --rom $R/esp32s3_rev0_rom.elf --flash-mb 4 --bootloader $F/hello-bootloader.bin --ptable $F/hello-ptable.bin --app $F/hello_world.bin";;
  classic-lcd)    echo "$C --boot rom --board ttgo-tdisplay --flash-mb 4 --bootloader $F/schematik-tdisplay-bootloader.bin --ptable $F/schematik-tdisplay-ptable.bin --app $F/schematik-tdisplay-app.bin";;
  c3-hello)       echo "esp32sim-c3 --boot rom --rom $R/esp32c3_rev3_rom.elf --flash-mb 4 --bootloader $F/c3-hello-bootloader.bin --ptable $F/c3-hello-ptable.bin --app $F/c3-hello_world.bin";;
  c6-hello)       echo "esp32sim-c6 --boot rom --rom $R/esp32c6_rev0_rom.elf --flash-mb 4 --bootloader $F/c6-hello-bootloader.bin --ptable $F/c6-hello-ptable.bin --app $F/c6-hello_world.bin";;
  p4-hello)       echo "esp32sim --chip p4 --boot rom --rom $R/esp32p4_rev0_rom.elf --flash-mb 2 --bootloader $F/p4-hello-bootloader.bin --ptable $F/p4-hello-ptable.bin --app $F/p4-hello_world.bin";;
  s31-hello)      echo "esp32sim --chip s31 --boot rom --rom ${ROM2_DIR:?}/esp32s31_rev0_rom.elf --flash-mb 16 --bootloader ${REPO:?}/esp32s31/firmware/s31-hello-bootloader.bin --ptable $REPO/esp32s31/firmware/s31-hello-ptable.bin --app $REPO/esp32s31/firmware/s31-hello_world.bin";;
  pocket-tank)    echo "esp32sim --flash-image ${PT:?} --boot rom --rom $R/esp32s3_rev0_rom.elf --board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8";;
  *) echo "unknown workload $1" >&2; exit 2;;
esac
