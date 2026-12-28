#!/bin/bash
# build.sh OUT_DIR: ESP-IDF v5.5.4's examples/bluetooth/bluedroid/ble/gatt_server, unchanged, for
# esp32, esp32s3 and esp32c6 (OUT_DIR/gatt_server-<target>/build). Needs IDF_PATH (v5.5.4,
# 735507283d5b2f9fb363a1901172dbd9e847945d) and its python env, toolchains (esp-14.2.0_20260121),
# cmake and ninja on PATH, as `export.sh` sets up.
set -e
: "${IDF_PATH:?set IDF_PATH to ESP-IDF v5.5.4}"
out=$1
for t in esp32 esp32s3 esp32c6; do
  n=$out/gatt_server-$t
  rm -rf "$n"; cp -R "$IDF_PATH/examples/bluetooth/bluedroid/ble/gatt_server" "$n"
  (cd "$n" && python "$IDF_PATH/tools/idf.py" set-target $t >/dev/null && ninja -C build -j 2 >/dev/null)
done
