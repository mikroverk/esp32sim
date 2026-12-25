#!/bin/bash
# rounds.sh ROUNDS WORKLOAD SECONDS "TAG=BIN_DIR ..." [EXTRA ARGS...]: ROUNDS rounds of run.sh, one run
# per build per round, the order rotated each round; prints run.sh's lines with the round number and
# the 1-minute load average before each run.
set -u
n=$1; wl=$2; secs=$3; read -r -a builds <<<"$4"; shift 4
here=$(cd "$(dirname "$0")" && pwd)
k=${#builds[@]}
for ((r = 1; r <= n; r++)); do
  for ((j = 0; j < k; j++)); do
    b=${builds[$(((j + r - 1) % k))]}
    load=$(sysctl -n vm.loadavg | awk '{print $2}')
    echo "$r load=$load $("$here/run.sh" "${b#*=}" "${b%%=*}" "$wl" "$secs" "$@")"
  done
done
