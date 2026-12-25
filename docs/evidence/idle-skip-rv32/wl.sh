#!/bin/bash
# wl.sh NAME: prints the CLI binary and arguments of workload NAME.
# ROM_DIR: mask ROM ELFs; FW_DIR: web/wasm/fw/public; IMAGES: <example>-<chip>/build of ESP-IDF v5.5.4 builds.
R=${ROM_DIR:?}; F=${FW_DIR:?}; I=${IMAGES:?}
chip=${1%%-*}; what=${1#*-}
case $chip in
  c3) bin="esp32sim-c3"; rom=esp32c3_rev3_rom.elf; t=esp32c3; hello=c3-;;
  c6) bin="esp32sim-c6"; rom=esp32c6_rev0_rom.elf; t=esp32c6; hello=c6-;;
  s3) bin="esp32sim";    rom=esp32s3_rev0_rom.elf; t=esp32s3; hello=;;
  *) echo "unknown chip in $1" >&2; exit 2;;
esac
base="$bin --boot rom --rom $R/$rom --flash-mb 4"
img() { local d=$I/$1-$t/build; echo "--bootloader $d/bootloader/bootloader.bin --ptable $d/partition_table/partition-table.bin --app $d/$2.bin"; }
fw() { echo "--bootloader $F/${hello}$1-bootloader.bin --ptable $F/${hello}$1-ptable.bin --app $F/${hello}$2.bin"; }
ap="ssid=esp32sim,psk=esp32sim-pass"; [ $chip = s3 ] && ap="ssid=demo,psk=demo-password"
case $what in
  hello)    echo "$base --bootloader $F/${hello}hello-bootloader.bin --ptable $F/${hello}hello-ptable.bin --app $F/${hello}hello_world.bin";;
  gatt)     echo "$base $(img gatt_server gatt_server_demos) --elf $I/gatt_server-$t/build/gatt_server_demos.elf --ble";;
  gattfull) echo "$base $(img gatt_server gatt_server_demos) --ble full";;
  http)     echo "$base $(img http_request http_request) --wifi $ap --net none";;
  coremark) echo "$base $(img coremark coremark_bench)";;
  wifi)     echo "$base --bootloader $F/${hello}wifi-bootloader.bin --ptable $F/${hello}wifi-ptable.bin --app $F/${hello}wifi_station.bin --wifi ssid=esp32sim,psk=esp32sim-pass --net none";;
  tank)     echo "$base --flash-mb 16 --psram-mb 8 --board waveshare-amoled18-v2 --bootloader $F/pocket-tank-bootloader.bin --ptable $F/pocket-tank-ptable.bin --app $F/pocket-tank.bin --flash-at 0x290000=$F/../local/model_q4.bin";;
  hostfwd)  echo "$base --bootloader $F/${hello}wifi-bootloader.bin --ptable $F/${hello}wifi-ptable.bin --app $F/${hello}wifi_station.bin --wifi ssid=esp32sim,psk=esp32sim-pass --net nat --hostfwd tcp:127.0.0.1:0-:80";;
  softap)   echo "$base $(fw softap wifi_softap)";;
  softapsta) echo "$base $(fw softap wifi_softap) --wifi-sta ssid=esp32sim-ap,psk=esp32sim-pass";;
  apsta)    echo "$base $(fw softap wifi_apsta) --wifi ssid=esp32sim,psk=esp32sim-pass --wifi-sta ssid=esp32sim-ap,psk=esp32sim-pass --net none";;
  tls)      echo "$base $(fw crypto-tls crypto-tls)";;
  adv)      echo "$base $(fw ble ble-advertiser) --ble full --ble-observe";;
  server)   echo "$base $(fw ble ble-server) --ble full --ble-observe --script $(dirname "$0")/ble-script.txt";;
  energy)   echo "$base $(fw energy energy_scan) --board waveshare-c6-lcd147";;
  contiki)  echo "$base $(fw contiki contiki)";;
  xiao)     echo "$base $(fw xiao xiao) --board xiao-esp32c6 --script $F/c6-xiao-script.txt";;
  *) echo "unknown workload $1" >&2; exit 2;;
esac
