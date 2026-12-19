#!/bin/sh
# board.sh BUILD_DIR OUT_DIR [NAME [rxcount]]: run under `by exec` (BY_PORT, BY_BOARD set). Saves the flash region the probe
# overwrites (0x0-0x40000), flashes the probe, captures its console, writes the saved region back and verifies it.
set -e
B=$1; O=$2; N=${3:-$BY_BOARD}; PY=${PY:-python}; E="$PY -m esptool --port $BY_PORT"
mkdir -p "$O"
$E -b 460800 read_flash 0 0x40000 "$O/$BY_BOARD-saved.bin"
(cd "$B" && $E -b 460800 --after no_reset write_flash @flash_args)
$PY "$(dirname "$0")/capture.py" "$BY_PORT" "$O/$N.log" 120 $4
$E -b 460800 --after no_reset write_flash 0 "$O/$BY_BOARD-saved.bin"
$E -b 460800 verify_flash 0 "$O/$BY_BOARD-saved.bin"
shasum -a 256 "$O/$BY_BOARD-saved.bin"
