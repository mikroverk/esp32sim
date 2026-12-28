#!/bin/bash
# cycles.sh ROUNDS WORKLOAD SECONDS "TAG=BIN_DIR ..." [EXTRA...]: `/usr/bin/time -l` per run, order
# rotated each round; prints tag, user s, host instructions retired, host cycles elapsed.
set -u
n=$1; wl=$2; secs=$3; read -r -a builds <<<"$4"; shift 4
here=$(cd "$(dirname "$0")" && pwd)
read -r bin args <<<"$("$here/wl.sh" "$wl")"
k=${#builds[@]}
for ((r = 1; r <= n; r++)); do
  for ((j = 0; j < k; j++)); do
    b=${builds[$(((j + r - 1) % k))]}
    o=$(/usr/bin/time -l "${b#*=}/$bin" $args "$@" --max-seconds "$secs" --no-dump 2>&1 >/dev/null)
    echo "$r $wl ${b%%=*} user=$(echo "$o" | awk '/ user /{print $3}') insns=$(echo "$o" | awk '/instructions retired/{print $1}') cycles=$(echo "$o" | awk '/cycles elapsed/{print $1}')"
  done
done
