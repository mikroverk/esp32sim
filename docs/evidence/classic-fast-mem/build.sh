#!/bin/bash
# build.sh: the ESP-IDF v5.5.4 images, for the classic ESP32 and the S3, into $WL_DIR. Run in a shell with IDF_PATH's
# environment exported; keep WL_DIR out of a symlinked /tmp.
set -e
here=$(cd "$(dirname "$0")" && pwd); W=${WL_DIR:?}; x=${IDF_PATH:?}/examples
for t in esp32 esp32s3; do
  for n in crypto_loop http_request gatt_server; do
    case $n in crypto_loop) src=$here/crypto_loop;; http_request) src=$x/protocols/http_request;; gatt_server) src=$x/bluetooth/bluedroid/ble/gatt_server;; esac
    d=$W/$n-$t; mkdir "$d"; cp -R "$src/." "$d"; cd "$d"
    [ $n = http_request ] && printf 'CONFIG_EXAMPLE_WIFI_SSID="demo"\nCONFIG_EXAMPLE_WIFI_PASSWORD="demo-password"\n' >>sdkconfig.defaults
    idf.py set-target $t; idf.py build
  done
done
python3 "$here/flood.py" 60 2 >"$W/flood.txt"
