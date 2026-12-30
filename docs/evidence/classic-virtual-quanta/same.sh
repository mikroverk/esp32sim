#!/bin/bash
# same.sh MAIN_DIR BRANCH_DIR WORKLOAD SECONDS [ARGS]: one run of each build with the same arguments; compares all of stdout and
# stderr (counters, [irq], the timestamps of [ble], [script] and Wi-Fi lines) after dropping the wall-clock figures and the size of the compiled code (KB code)
a=$1; b=$2; w=$3; s=$4; shift 4; k=$(echo "$w $*" | tr -c 'a-z0-9\n' _); run=$(dirname "$0")/../classic-fast-mem/run.sh; : "${OUT:?}"
"$run" "$a" "main$k" "$w" "$s" "$@" >/dev/null & "$run" "$b" "branch$k" "$w" "$s" "$@" >/dev/null & wait
n() { sed -E 's/ in [0-9.]+s wall = [0-9.]+ Minsn\/s//; s/[0-9.]+ ?(MIPS|x real time|s wall)//g; s/[0-9]+ KB code//' "$1"; }
m=$OUT/$w-main$k; o=$OUT/$w-branch$k
if cmp -s "$m.out" "$o.out" && diff <(n "$m.err") <(n "$o.err") >"$o.diff"; then echo "same: $w $s s $* ($(wc -l <"$m.err" | tr -d ' ') stderr lines)"; else echo "differs: $w $s s $*"; head -8 "$o.diff" | cut -c1-200; fi
