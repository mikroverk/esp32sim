#!/bin/sh
# EX277: CPU time of main, this branch with --no-jit and this branch with the JIT, alternating, on
# four classic ESP32 / S3 workloads. Prints one line per run (workload, round, arm, user seconds,
# exit status, instruction counts, SHA-256 prefix of the console, JIT block and code counts).
#   docs/evidence/x86-64-jit/bench.sh MAIN_BIN BRANCH_BIN [ROUNDS]
# Run from the repository root after tools/fetch-demo-assets.sh --no-linux; needs GNU time.
set -e
main=$1; branch=$2; rounds=${3:-5}
FW=$PWD/web/wasm/fw
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
# T-Display: stock MicroPython at 0x1000 and the demo's filesystem at 0x200000 in one 4 MB image
python3 -c "
img = bytearray(b'\xff' * (4 << 20))
a = open('$FW/ESP32_GENERIC-20260824-v1.29.0.bin', 'rb').read(); img[0x1000:0x1000 + len(a)] = a
b = open('$FW/public/tdisplay-vfs.bin', 'rb').read(); img[0x200000:0x200000 + len(b)] = b
open('$tmp/tdisplay.bin', 'wb').write(img)"
hello="--chip esp32 --rom $FW/esp32_rev300_rom.elf --board esp32dev --boot rom --no-dump --console uart0 --bootloader $FW/public/classic-hello-bootloader.bin --ptable $FW/public/classic-hello-ptable.bin --app $FW/public/classic-hello_world.bin --max-seconds 30"
tdisp="--chip esp32 --rom $FW/esp32_rev300_rom.elf --board ttgo-tdisplay --boot rom --flash-image $tmp/tdisplay.bin --max-seconds 8 --no-dump"
softap="--chip esp32 --rom $FW/esp32_rev300_rom.elf --board esp32dev --boot rom --no-dump --console uart0 --bootloader $FW/public/classic-softap-bootloader.bin --ptable $FW/public/classic-softap-ptable.bin --app $FW/public/classic-wifi_softap.bin --wifi-sta ssid=esp32sim-ap,psk=esp32sim-pass --max-seconds 6"
s3hello="--rom $FW/esp32s3_rev0_rom.elf --board none --boot rom --no-dump --console uart0 --bootloader $FW/public/hello-bootloader.bin --ptable $FW/public/hello-ptable.bin --app $FW/public/hello_world.bin --max-seconds 30"
for w in hello tdisp softap s3hello; do
  eval "args=\$$w"
  for round in $(seq "$rounds"); do
    for arm in main nojit jit; do
      case $arm in main) bin=$main; extra="";; nojit) bin=$branch; extra="--no-jit";; jit) bin=$branch; extra="";; esac
      # shellcheck disable=SC2086
      rc=0; /usr/bin/time -f %U -o "$tmp/t" "$bin" $args $extra > "$tmp/out" 2> "$tmp/err" || rc=$?
      echo "$w $round $arm user=$(tail -1 "$tmp/t") rc=$rc $(grep -o 'core0 [0-9]* + core1 [0-9]*' "$tmp/err") out=$(sha256sum "$tmp/out" | cut -c1-12) $(grep -o 'jit: [0-9]* compiled, [0-9]* KB code' "$tmp/err")"
    done
  done
done
