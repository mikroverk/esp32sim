#!/bin/bash
# ab.sh MAIN_BIN BRANCH_BIN NAME SECONDS ARGS... : run the classic chip on both builds (ORDER sets
# the order, default "main branch"), print user CPU seconds, per-core instruction counts and the
# SHA-256 (first 12 hex digits) of the console. Outputs go to ./out/.
set -u
main=$1; branch=$2; name=$3; secs=$4; shift 4
mkdir -p out
TIMEFORMAT=%U
for t in ${ORDER:-main branch}; do
  bin=$main; [ "$t" = branch ] && bin=$branch
  u=$( { time "$bin" --chip esp32 "$@" --max-seconds "$secs" --no-dump >"out/$name-$t.out" 2>"out/$name-$t.err"; } 2>&1 )
  echo "$name $t user=$u $(grep -ho 'core0 [0-9]* + core1 [0-9]* insns' "out/$name-$t.err" "out/$name-$t.out" | head -1) sha=$(shasum -a 256 < "out/$name-$t.out" | cut -c1-12)"
done
