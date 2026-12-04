#!/bin/bash
# usage: insns.sh BIN_DIR ROM_DIR FW_DIR ROUNDS BUILDS...  — host instructions retired (time -l), one line per run
P=$1; R=$2/esp32_rev300_rom.elf; F=$3; N=$4; shift 4
for i in $(seq 1 $N); do for v in "$@"; do
  for d in hello softap; do
    if [ $d = hello ]; then a=(--bootloader $F/classic-hello-bootloader.bin --ptable $F/classic-hello-ptable.bin --app $F/classic-hello_world.bin --max-seconds 30)
    else a=(--bootloader $F/classic-softap-bootloader.bin --ptable $F/classic-softap-ptable.bin --app $F/classic-wifi_softap.bin --wifi-sta ssid=esp32sim-ap,psk=esp32sim-pass --max-seconds 6); fi
    /usr/bin/time -l $P/$v-esp32sim --chip esp32 --rom $R --board esp32dev --boot rom --no-dump --console uart0 "${a[@]}" 2>&1 >/dev/null \
      | awk -v d=$d -v v=$v '/instructions retired/{n=$1} /\[emu\] stop:/{match($0,/core0 [0-9]+ \+ core1 [0-9]+/); s=substr($0,RSTART,RLENGTH)} END{gsub(/ /,"",s); print d, v, n, s}'
  done; done; done
