#!/bin/bash
# bench-pairs.sh BASE_DIR NEW_DIR FW_DIR OUT   S3 hello x10 and pocket-tank x5, the order swapped every round; macOS
F=$3; P=$F/public; O=$4; : > $O
one() { l=$1; x=$2; shift 2; /usr/bin/time -l "$x" "$@" --no-dump > $O.run 2>&1; u=$(awk '/ real .* user/{print $3}' $O.run); i=$(awk '/instructions retired/{print $1}' $O.run); c=$(awk '/cycles elapsed/{print $1}' $O.run); g=$(grep -aoE 'core0 .* insns' $O.run | head -1); echo "$l user=$u host=$i cycles=$c | $g" >> $O; }
for r in 1 2 3 4 5 6 7 8 9 10; do [ $((r%2)) = 1 ] && W="base new" || W="new base"; for w in $W; do [ $w = base ] && D=$1 || D=$2
one "hello $w" $D/esp32sim --board none --boot rom --rom $F/esp32s3_rev0_rom.elf --flash-mb 8 --bootloader $P/hello-bootloader.bin --ptable $P/hello-ptable.bin --app $P/hello_world.bin --max-seconds 30
[ $r -le 5 ] && one "pocket-tank $w" $D/esp32sim --board waveshare-amoled18-v2 --boot rom --rom $F/esp32s3_rev0_rom.elf --flash-mb 16 --psram-mb 8 --bootloader $P/pocket-tank-bootloader.bin --ptable $P/pocket-tank-ptable.bin --app $P/pocket-tank.bin --flash-at 0x290000=$F/local/model_q4.bin --max-seconds 2
done; done
