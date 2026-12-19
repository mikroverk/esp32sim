#!/bin/sh
# build-reftick.sh OUT_DIR: build probe/ for the classic ESP32 with its REF_TICK case set (PROBE_REFTICK) into
# OUT_DIR/esp32-reftick, with the ESP-IDF in $IDF_PATH (v5.5.5 here).
set -e
OUT=$1; HERE=$(cd "$(dirname "$0")" && pwd)
. "$IDF_PATH/export.sh" >/dev/null
B=$OUT/esp32-reftick; mkdir -p "$B"; echo 'CONFIG_IDF_TARGET="esp32"' > "$B/defaults.extra"
idf.py -C "$HERE/probe" -B "$B" -D SDKCONFIG="$B/sdkconfig" -D IDF_TARGET=esp32 -D PROBE_REFTICK=1 \
  -D "SDKCONFIG_DEFAULTS=$HERE/probe/sdkconfig.defaults;$B/defaults.extra" build
