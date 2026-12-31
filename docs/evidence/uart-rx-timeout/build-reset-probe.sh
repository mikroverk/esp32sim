#!/bin/sh
# build-reset-probe.sh OUT_DIR [TARGET...]: build reset-probe/ for each TARGET (default: esp32 esp32s3 esp32c3 esp32c6)
# with the ESP-IDF in $IDF_PATH (v5.5.5 here), each in OUT_DIR/reset-<target>. Uses idf.py from PATH, or sources
# export.sh; JOBS limits ninja. The C3 and C6 have their console on USB-Serial/JTAG. On macOS keep OUT_DIR off /tmp.
set -e
OUT=$1; shift; HERE=$(cd "$(dirname "$0")" && pwd)
command -v idf.py >/dev/null || . "$IDF_PATH/export.sh" >/dev/null
for t in ${*:-esp32 esp32s3 esp32c3 esp32c6}; do
  B=$OUT/reset-$t; mkdir -p "$B"; echo "CONFIG_IDF_TARGET=\"$t\"" > "$B/defaults.extra"
  case $t in esp32c*) echo CONFIG_ESP_CONSOLE_USB_SERIAL_JTAG=y >> "$B/defaults.extra";; esac
  idf.py -C "$HERE/reset-probe" -B "$B" -D SDKCONFIG="$B/sdkconfig" -D IDF_TARGET=$t \
    -D "SDKCONFIG_DEFAULTS=$HERE/reset-probe/sdkconfig.defaults;$B/defaults.extra" reconfigure
  ninja -C "$B" ${JOBS:+-j "$JOBS"}
done
