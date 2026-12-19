#!/bin/sh
# build-rxcount.sh OUT_DIR: build rxcount/ for the classic ESP32, the S3, the C3 and the C6 with the ESP-IDF in
# $IDF_PATH (v5.5.5 here), each in OUT_DIR/rxcount-<target>. On macOS keep OUT_DIR off /tmp.
set -e
OUT=$1; HERE=$(cd "$(dirname "$0")" && pwd)
. "$IDF_PATH/export.sh" >/dev/null
for t in esp32 esp32s3 esp32c3 esp32c6; do
  B=$OUT/rxcount-$t; mkdir -p "$B"; echo "CONFIG_IDF_TARGET=\"$t\"" > "$B/defaults.extra"
  idf.py -C "$HERE/rxcount" -B "$B" -D SDKCONFIG="$B/sdkconfig" -D IDF_TARGET=$t \
    -D "SDKCONFIG_DEFAULTS=$HERE/rxcount/sdkconfig.defaults;$B/defaults.extra" build
done
# the C3 and C6 farm boards have only their USB-Serial/JTAG port: console there, loopback rounds only
for t in esp32c3 esp32c6; do
  B=$OUT/rxcount-$t-usj; mkdir -p "$B"; printf 'CONFIG_IDF_TARGET="%s"\nCONFIG_ESP_CONSOLE_USB_SERIAL_JTAG=y\n' $t > "$B/defaults.extra"
  idf.py -C "$HERE/rxcount" -B "$B" -D SDKCONFIG="$B/sdkconfig" -D IDF_TARGET=$t \
    -D "SDKCONFIG_DEFAULTS=$HERE/rxcount/sdkconfig.defaults;$B/defaults.extra" build
done
