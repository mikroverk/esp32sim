#!/bin/sh
# ab.sh MAIN_BIN_DIR BRANCH_BIN_DIR ROM_DIR PAIRS [DEMOS]: alternate main/branch on the hello demos and pocket-tank
# (30 emulated s), printing user CPU seconds, instruction counts and a hash of the console without the wall-clock line.
# From the repository root; pocket-tank needs tools/fetch-pocket-tank.sh. Adapted from classic-rtcwdt-deep-sleep/ab.sh.
F=web/wasm/fw/public; R=$3
run() { # bin_dir demo label
  demo=$2; label=$3
  case $demo in
    classic) set -- "$1/esp32sim" --chip esp32 --boot rom --rom $R/esp32_rev300_rom.elf --bootloader $F/classic-hello-bootloader.bin --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin ;;
    s3) set -- "$1/esp32sim" --boot rom --rom $R/esp32s3_rev0_rom.elf --flash-mb 8 --psram-mb 2 --bootloader $F/hello-bootloader.bin --ptable $F/hello-ptable.bin --app $F/hello_world.bin ;;
    c3) set -- "$1/esp32sim-c3" --boot rom --rom $R/esp32c3_rev3_rom.elf --flash-mb 4 --bootloader $F/c3-hello-bootloader.bin --ptable $F/c3-hello-ptable.bin --app $F/c3-hello_world.bin ;;
    pocket) set -- "$1/esp32sim" --boot rom --rom $R/esp32s3_rev0_rom.elf --board waveshare-amoled18-v2 --flash-mb 16 --psram-mb 8 --bootloader $F/pocket-tank-bootloader.bin --ptable $F/pocket-tank-ptable.bin --app $F/pocket-tank.bin --flash-at 0x290000=web/wasm/fw/local/model_q4.bin ;;
    c6) set -- "$1/esp32sim-c6" --boot rom --rom $R/esp32c6_rev0_rom.elf --flash-mb 4 --bootloader $F/c6-hello-bootloader.bin --ptable $F/c6-hello-ptable.bin --app $F/c6-hello_world.bin ;;
  esac
  /usr/bin/time -p "$@" --max-seconds 30 --no-dump > /tmp/ab.out 2> /tmp/ab.err
  user=$(grep '^user' /tmp/ab.err | awk '{print $2}')
  insns=$(grep -h 'stop:' /tmp/ab.out /tmp/ab.err | sed -E 's/.*core0 ([0-9]+) \+ core1 ([0-9]+) insns.*/\1+\2/; s/.*— ([0-9]+) insns.*/\1/' | head -1)
  hash=$(cat /tmp/ab.out /tmp/ab.err | grep -v -e '^real' -e '^user' -e '^sys' -e 'wall' | shasum -a 256 | cut -c1-12)
  echo "$demo $label user=$user insns=$insns console=$hash"
}
for demo in ${5:-classic s3 c3 c6 pocket}; do
  i=0; while [ $i -lt $4 ]; do run "$1" $demo main; run "$2" $demo branch; i=$((i+1)); done
done
