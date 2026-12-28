#!/bin/bash
# run.sh BIN_DIR TAG WORKLOAD SECONDS [EXTRA ARGS...]: one run; prints TAG, workload, user CPU s,
# the stop line's instruction/exception/interrupt counts, SHA-256 (12 hex) of the console (stdout),
# of the [irq] table and of the [ble] lines. Outputs go to ./out/.
set -u
dir=$1; tag=$2; wl=$3; secs=$4; shift 4
here=$(cd "$(dirname "$0")" && pwd)
read -r bin args <<<"$("$here/wl.sh" "$wl")"
mkdir -p out
TIMEFORMAT=%U
o=out/$wl-$tag; 
u=$( { time "$dir/$bin" $args "$@" --max-seconds "$secs" --no-dump >"$o.out" 2>"$o.err"; } 2>&1 )
stop=$(grep -ho 'stop: .*' "$o.err" | sed -E 's/ in [0-9.]+s wall = [0-9.]+ Minsn\/s//' | head -1)
irq=$(sed -n '/^\[irq\]/,/^$/p' "$o.err" | shasum -a 256 | cut -c1-12)
ble=$(grep '^\[ble\]' "$o.err" | shasum -a 256 | cut -c1-12)
echo "$wl $tag user=$u | $stop | console=$(shasum -a 256 <"$o.out" | cut -c1-12) irq=$irq ble=$ble"
