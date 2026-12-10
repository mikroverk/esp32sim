#!/bin/sh
# build.sh OUT_DIR: build probe-3boot/ (both actions) and probe/ (six scenarios) with the ESP-IDF in
# $IDF_PATH (v5.5.5 here), each in its own build directory.
set -e
OUT=$1; HERE=$(cd "$(dirname "$0")" && pwd)
. "$IDF_PATH/export.sh" >/dev/null
P=$HERE/probe-3boot
idf.py -C "$P" -B "$OUT/3boot-sys" -D SDKCONFIG="$OUT/3boot-sys/sdkconfig" build
mkdir -p "$OUT/3boot-rtc"; echo CONFIG_PROBE_RESET_RTC=y > "$OUT/3boot-rtc/defaults.extra"
idf.py -C "$P" -B "$OUT/3boot-rtc" -D SDKCONFIG="$OUT/3boot-rtc/sdkconfig" \
  -D "SDKCONFIG_DEFAULTS=$P/sdkconfig.defaults;$OUT/3boot-rtc/defaults.extra" build
for s in SYS RTC CPU SYS_RTC INT_RTC RTC_PAUSED; do
  B=$OUT/$s; mkdir -p "$B"; echo "CONFIG_PROBE_$s=y" > "$B/defaults.extra"
  idf.py -C "$HERE/probe" -B "$B" -D SDKCONFIG="$B/sdkconfig" \
    -D "SDKCONFIG_DEFAULTS=$HERE/probe/sdkconfig.defaults;$B/defaults.extra" build
done
