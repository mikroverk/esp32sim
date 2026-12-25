#!/bin/bash
# bench.sh BASE_DIR NEW_DIR FW_DIR OUT TOUCH_SCRIPT   (release directories; FW_DIR is web/wasm/fw; macOS: time -l)
B=$1 N=$2 F=$3 O=$4; P=$F/public; : > $O
one() { # label exe args
  l=$1 x=$2; shift 2
  /usr/bin/time -l "$x" "$@" --no-dump > $O.run 2>&1
  u=$(awk '/ real .* user/{print $3}' $O.run); i=$(awk '/instructions retired/{print $1}' $O.run); g=$(grep -aoE 'emu\] stop[^\n]*' $O.run | head -1 | cut -c1-140)
  echo "$l user=$u host=$i | $g" >> $O; }
for r in 1 2 3 4 5; do for w in base new; do [ $w = base ] && D=$B || D=$N
 one "hello $w" $D/esp32sim --board none --boot rom --rom $F/esp32s3_rev0_rom.elf --flash-mb 8 --bootloader $P/hello-bootloader.bin --ptable $P/hello-ptable.bin --app $P/hello_world.bin --max-seconds 30
 one "c3-hello $w" $D/esp32sim-c3 --boot rom --rom $F/esp32c3_rev3_rom.elf --flash-mb 4 --bootloader $P/c3-hello-bootloader.bin --ptable $P/c3-hello-ptable.bin --app $P/c3-hello_world.bin --max-seconds 10
 one "c6-hello $w" $D/esp32sim-c6 --boot rom --rom $F/esp32c6_rev0_rom.elf --flash-mb 4 --bootloader $P/c6-hello-bootloader.bin --ptable $P/c6-hello-ptable.bin --app $P/c6-hello_world.bin --max-seconds 10
 one "pocket-tank $w" $D/esp32sim --board waveshare-amoled18-v2 --boot rom --rom $F/esp32s3_rev0_rom.elf --flash-mb 16 --psram-mb 8 --bootloader $P/pocket-tank-bootloader.bin --ptable $P/pocket-tank-ptable.bin --app $P/pocket-tank.bin --flash-at 0x290000=$F/local/model_q4.bin --max-seconds 2
 [ $r -le 3 ] && one "orrery $w" $D/esp32sim --board cardputer-adv --boot rom --rom $F/esp32s3_rev0_rom.elf --flash-mb 8 --bootloader $P/orrery-bootloader.bin --ptable $P/orrery-ptable.bin --app $P/orrery.bin --script $5 --max-seconds 4
done; done
