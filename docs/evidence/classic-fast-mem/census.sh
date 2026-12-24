#!/bin/bash
# census.sh BIN_DIR: the fallback census of every workload, three runs at a time (counts only, not timed)
export BIN=$1 HERE=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "classic-crypto 5" "s3-crypto 5" "classic-busy 3" "s3-busy 3" "classic-gatt 20" "s3-gatt 20" "classic-http 20" "s3-http 20" |
  xargs -P 3 -L 1 bash -c 'case $0 in s3-*) export ESP32SIM_CENSUS_S3=1;; esac; nice -n 5 "$HERE/run.sh" "$BIN" census "$0" "$1"'
