#!/bin/bash
# base.sh BIN_DIR ROUNDS S1 S2 WORKLOAD...: user CPU seconds of each workload at two emulated lengths, one process at a time
set -e
b=$1; n=$2; s1=$3; s2=$4; shift 4; list=("$@"); d=$(dirname "$0"); TIMEFORMAT=%U
for r in $(seq $n); do for w in "${list[@]}"; do line=$("$d/wl.sh" "$w"); read -ra cmd <<<"$line"; for s in $s1 $s2; do
  u=$( { time "$b/${cmd[0]}" "${cmd[@]:1}" --max-seconds $s --no-dump >/dev/null 2>&1; } 2>&1 )
  echo "$r $w seconds=$s user=$u load=$(sysctl -n vm.loadavg | cut -d' ' -f2)"
done; done; done
