#!/bin/sh
# build.sh OUT_DIR: build probe/ for the classic ESP32, the S3, the C3 and the C6 with the ESP-IDF in $IDF_PATH
# (v5.5.5 here), each in OUT_DIR/<target>. On macOS keep OUT_DIR off /tmp (IDF's response files break there).
set -e
OUT=$1; HERE=$(cd "$(dirname "$0")" && pwd)
. "$IDF_PATH/export.sh" >/dev/null
for t in esp32 esp32s3 esp32c3 esp32c6; do
  B=$OUT/$t; mkdir -p "$B"; echo "CONFIG_IDF_TARGET=\"$t\"" > "$B/defaults.extra"
  idf.py -C "$HERE/probe" -B "$B" -D SDKCONFIG="$B/sdkconfig" -D IDF_TARGET=$t \
    -D "SDKCONFIG_DEFAULTS=$HERE/probe/sdkconfig.defaults;$B/defaults.extra" build
done
