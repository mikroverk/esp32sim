#!/bin/bash
# pairs-linux.sh ROUNDS "TAG=BIN_DIR ..." WORKLOAD:SECONDS...: ../classic-fast-mem/pairs.sh for Linux (`perf stat`,
# user mode only). OUT and the variables of ../classic-fast-mem/wl.sh are the caller's. load=LOAD/FOREIGN: FOREIGN is
# the CPU other processes used during the run, in cores. A round of a workload starts when that is below QUIET (0.35) and is
# repeated, whatever its times, if it was not in one of its runs; the lines of a repeated round start with x. The pauses
# let /proc/stat settle: read at once around a 0.45 s run it showed 0.00 or about 1.2 foreign cores, half of the time each.
n=$1; read -r -a b <<<"$2"; shift 2; k=${#b[@]}; wl=$(dirname "$0")/../classic-fast-mem/wl.sh; [ -f "$wl" ] || wl=${WL:?}; q=${QUIET:-0.35}; mkdir -p "${OUT:?}"
busy() { awk '/^cpu /{print ($2+$3+$4+$7+$8)/100}' /proc/stat; }; now() { date +%s.%N; }
quiet() { while :; do local a t; a=$(busy); t=$(now); sleep 2; awk -v a="$a" -v b="$(busy)" -v t="$t" -v u="$(now)" -v q="$q" 'BEGIN{exit !((b-a)/(u-t) < q)}' && return; sleep 5; done; }
one() { # ROUND WORKLOAD SECONDS TAG DIR
  local o=$OUT/$2-$4 bin args a t v; read -r bin args <<<"$("$wl" "$2")"; sleep 1.2; a=$(busy); t=$(now)
  perf stat -x, -o "$o.stat" -e instructions:u,cycles:u,user_time,system_time "$5/$bin" $args --max-seconds "$3" --no-dump >"$o.out" 2>"$o.err"
  v() { awk -F, -v e="$1" '$3 ~ e {print $1}' "$o.stat"; }
  sleep 1.2; f=$(awk -v a="$a" -v b="$(busy)" -v t="$t" -v u="$(now)" -v x="$(v user_time)" -v y="$(v system_time)" 'BEGIN{f=(b-a-(x+y)/1e9)/(u-t); printf "%.2f", f<0?0:f}')
  echo "$1 load=$(cut -d' ' -f1 /proc/loadavg)/$f $2 $4 user=$(v user_time | awk '{printf "%.3f", $1/1e9}') hinsns=$(v instructions) hcycles=$(v cycles) | $(grep -ho 'stop: .*' "$o.err" | sed -E 's/ in [0-9.]+s wall = [0-9.]+ Minsn\/s//' | head -1) | console=$(sha256sum <"$o.out" | cut -c1-12) irq=$(sed -n '/^\[irq\]/,/^$/p' "$o.err" | sha256sum | cut -c1-12)"
}
for ((r = 0; r < n; r++)); do for w in "$@"; do while :; do
  quiet; lines=$(for ((j = 0; j < k; j++)); do x=${b[$(((j + r) % k))]}; one "$r" "${w%:*}" "${w#*:}" "${x%%=*}" "${x#*=}"; done)
  if awk -v q="$q" '{split($2, l, "/"); if (l[2] >= q) bad = 1} END {exit bad}' <<<"$lines"; then echo "$lines"; break; fi
  sed 's/^/x /' <<<"$lines"
done; done; done
