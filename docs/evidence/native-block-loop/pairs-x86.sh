#!/bin/bash
# pairs-x86.sh ROUNDS "BIN ..." WORKLOAD:SECONDS...: alternating runs, one at a time, order rotated; user s, user-mode host instructions and cycles from perf stat
# Linux, `perf_event_paranoid` 1 or lower. Needs the variables of wl.sh; binaries in bin/NAME/, output in runs/.
n=$1; read -r -a b <<<"$2"; shift 2; k=${#b[@]}
for ((r = 0; r < n; r++)); do for w in "$@"; do for ((j = 0; j < k; j++)); do x=${b[$(((j + r) % k))]}; wl=${w%:*}
  read -r bin args <<<"$(bash wl.sh $wl)"; o=runs/$wl-$x
  perf stat -x, -e instructions:u,cycles:u,user_time -o $o.stat -- bin/$x/$bin $args --max-seconds ${w#*:} --no-dump >$o.out 2>$o.err
  g() { awk -F, -v e="$1" '$3 ~ e {print $1}' $o.stat; }
  echo "$r load=$(cut -d' ' -f1 /proc/loadavg) $wl $x user=$(g user_time | awk '{print $1/1e9}') hinsns=$(g instructions) hcycles=$(g cycles) | $(grep -aho 'stop: .*' $o.err | sed -E 's/ in [0-9.]+s wall = [0-9.]+ Minsn\/s//' | head -1) | console=$(sha256sum <$o.out | cut -c1-12) irq=$(sed -n '/^\[irq\]/,/^$/p' $o.err | sha256sum | cut -c1-12)"
done; done; done
