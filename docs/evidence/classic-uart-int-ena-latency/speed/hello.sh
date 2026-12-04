#!/bin/bash
# Alternate two builds on the S3, C3, C6 and classic hello demos; one line per run: demo build user-seconds insns.
# usage: hello.sh BIN_DIR ROM_DIR FW_DIR PAIRS
#   BIN_DIR holds main-esp32sim, main-esp32sim-c3, main-esp32sim-c6 and branch-* (from cargo build --release --bins)
#   ROM_DIR holds the mask ROM ELFs; FW_DIR is web/wasm/fw/public
P=$1; R=$2; F=$3
run() {
  case $1 in
    s3) cmd=($P/$2-esp32sim --chip s3 --boot rom --rom $R/esp32s3_rev0_rom.elf --flash-mb 8 --psram-mb 2 --bootloader $F/hello-bootloader.bin --ptable $F/hello-ptable.bin --app $F/hello_world.bin --max-seconds 30 --no-dump);;
    c3) cmd=($P/$2-esp32sim-c3 --boot rom --rom $R/esp32c3_rev3_rom.elf --flash-mb 4 --bootloader $F/c3-hello-bootloader.bin --ptable $F/c3-hello-ptable.bin --app $F/c3-hello_world.bin --max-seconds 30 --no-dump);;
    c6) cmd=($P/$2-esp32sim-c6 --boot rom --rom $R/esp32c6_rev0_rom.elf --flash-mb 4 --bootloader $F/c6-hello-bootloader.bin --ptable $F/c6-hello-ptable.bin --app $F/c6-hello_world.bin --max-seconds 30 --no-dump);;
    classic) cmd=($P/$2-esp32sim --chip esp32 --rom $R/esp32_rev300_rom.elf --board esp32dev --boot rom --no-dump --console uart0 --bootloader $F/classic-hello-bootloader.bin --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin --max-seconds 30);;
  esac
  /usr/bin/time -p "${cmd[@]}" 2>&1 >/dev/null | awk -v d=$1 -v v=$2 '/\[emu\] stop:/{s=$0} /^user/{u=$2} END{sub(/.*stop: [A-Za-z]+ — /,"",s); sub(/ insns.*/,"",s); gsub(/ /,"",s); print d, v, u, s}'
}
for i in $(seq 1 $4); do for d in s3 c3 c6 classic; do if [ $((i % 2)) = 1 ]; then run $d main; run $d branch; else run $d branch; run $d main; fi; done; done
