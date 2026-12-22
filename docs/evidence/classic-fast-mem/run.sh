#!/bin/bash
# run.sh BIN_DIR TAG WORKLOAD SECONDS [ARGS...]: one run; prints workload, tag, user CPU s, host
# instructions and cycles (macOS `time -l`), the stop line's counts and the SHA-256 (12 hex) of the console
# and of the [irq] table. Outputs: $OUT.
dir=$1; tag=$2; wl=$3; secs=$4; shift 4
read -r bin args <<<"$("$(dirname "$0")/wl.sh" "$wl")"
o=${OUT:?}/$wl-$tag; mkdir -p "$OUT"
/usr/bin/time -l -o "$o.time" "$dir/$bin" $args "$@" --max-seconds "$secs" --no-dump >"$o.out" 2>"$o.err"
echo "$wl $tag user=$(awk '/ user /{print $3}' "$o.time") hinsns=$(awk '/instructions retired/{print $1}' "$o.time") hcycles=$(awk '/cycles elapsed/{print $1}' "$o.time") | $(grep -ho 'stop: .*' "$o.err" | sed -E 's/ in [0-9.]+s wall = [0-9.]+ Minsn\/s//' | head -1) | console=$(shasum -a 256 <"$o.out" | cut -c1-12) irq=$(sed -n '/^\[irq\]/,/^$/p' "$o.err" | shasum -a 256 | cut -c1-12)"
