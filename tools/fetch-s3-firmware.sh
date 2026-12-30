#!/bin/sh
# The ESP32-S3 images of the page's demos that are not committed, from mikroverk/esp32sim-firmware,
# pinned by commit and SHA-256: ORRERY for the Cardputer ADV (GPL-3.0, joakimeriksson/esp32) and its
# licence notice, which the page serves beside it.
#   tools/fetch-s3-firmware.sh [DIR]      default web/wasm/fw/public
# A file already in DIR with the right hash is kept; any other is fetched and must match its hash, or
# the script fails. S3_FIRMWARE_BASE_URL overrides the base.
set -e
cd "$(dirname "$0")/.."
DIR=${1:-web/wasm/fw/public}
BASE=${S3_FIRMWARE_BASE_URL:-https://raw.githubusercontent.com/mikroverk/esp32sim-firmware/4857f045838fe61dd9b8350faa036e4481c7e26a/s3}
# file, SHA-256
IMAGES="orrery-bootloader.bin 5d63b6ecd6c31794afeebfe07446595c5d712b44d75b94f020e9a6316ab5f5fe
orrery-ptable.bin 73c0b5c3e5fcba3a151cc70c453c93dd5f4798899e7f2f8cca76da1f32ffc501
orrery.bin f927177b2934a3f755f9eb37797351c35f84833469e285f532ccb4b9b4f29da4
orrery-NOTICE.txt 510295a89f2d0bc98099ce2b98239dc498f4be9615ddb7b4cc7c862095a277e4"

sha256_ok() {  # FILE HASH; -c without GNU-only --status, so macOS shasum and sha256sum both work
  if command -v shasum >/dev/null 2>&1; then echo "$2  $1" | shasum -a 256 -c >/dev/null 2>&1
  else echo "$2  $1" | sha256sum -c >/dev/null 2>&1; fi
}

mkdir -p "$DIR"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "$IMAGES" | while read -r name hash; do
  if [ -f "$DIR/$name" ] && sha256_ok "$DIR/$name" "$hash"; then continue; fi
  curl -fsSL --retry 5 --retry-all-errors --retry-delay 5 "$BASE/$name" -o "$tmp/$name"
  sha256_ok "$tmp/$name" "$hash" || { echo "$BASE/$name: SHA-256 mismatch" >&2; exit 1; }
  mv "$tmp/$name" "$DIR/$name"
  echo "fetched $name"
done
echo "ESP32-S3 demo images in $DIR: $(echo "$IMAGES" | wc -l | tr -d ' ') pinned files present"
