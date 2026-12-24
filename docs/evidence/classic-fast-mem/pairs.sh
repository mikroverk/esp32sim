#!/bin/bash
# pairs.sh ROUNDS "TAG=BIN_DIR[,ENV=1] ..." WORKLOAD:SECONDS...: alternating runs, the order rotated each round
n=$1; read -r -a b <<<"$2"; shift 2; k=${#b[@]}; here=$(dirname "$0")
for ((r = 0; r < n; r++)); do for w in "$@"; do for ((j = 0; j < k; j++)); do
  x=${b[$(((j + r) % k))]}; tag=${x%%=*}; d=${x#*=}; e=; case $d in *,*) e=${d#*,}; d=${d%%,*};; esac
  echo "$r load=$(sysctl -n vm.loadavg | awk '{print $2}') $(env $e "$here/run.sh" "$d" "$tag" "${w%:*}" "${w#*:}")"
done; done; done
