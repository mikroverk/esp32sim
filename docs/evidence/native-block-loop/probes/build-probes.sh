#!/bin/bash
# build-probes.sh TREE TARGET_DIR NAME=VAR[,VAR]...: builds each probe variant into bin/NAME
cd "$1"; t=$2; shift 2
for v in "$@"; do n=${v%%=*}; e=$(tr ',' ' ' <<<"${v#*=}")
  env $(for x in $e; do echo "$x=1"; done) CARGO_TARGET_DIR=$t nice -n 10 cargo build --release -j 2 -p esp32sim --bin esp32sim 2>&1 | grep -E '^error|Finished' -A8
  mkdir -p ${BIN:?}/p-$n; cp $t/release/esp32sim ${BIN:?}/p-$n/; done
