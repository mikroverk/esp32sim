#!/bin/bash
# pairs.sh ROUNDS "BIN ..." WORKLOAD:SECONDS...: alternating runs, one at a time, the order rotated each round
n=$1; read -r -a b <<<"$2"; shift 2; k=${#b[@]}; here=$(cd "$(dirname "$0")" && pwd)
for ((r = 0; r < n; r++)); do for w in "$@"; do for ((j = 0; j < k; j++)); do x=${b[$(((j + r) % k))]}
  echo "$r load=$(sysctl -n vm.loadavg | awk '{print $2}') $("$here/run.sh" "$here/../bin/$x" "$x" "${w%:*}" "${w#*:}")"
done; done; done
