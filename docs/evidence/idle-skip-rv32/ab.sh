#!/bin/bash
# ab.sh MAIN_DIR BRANCH_DIR PAIRS SECONDS WORKLOAD...: user CPU seconds of each build, one process at a time, the
# order turned round every pair; the interrupt count and the console hash of each run beside them
set -e
a=$1; b=$2; n=$3; s=$4; shift 4; list=("$@"); d=$(dirname "$0"); TIMEFORMAT=%U; t=$(mktemp -d); trap 'rm -r "$t"' EXIT
for i in $(seq $n); do for w in "${list[@]}"; do
  o="main branch"; [ $((i % 2)) = 0 ] && o="branch main"
  line=$("$d/wl.sh" "$w"); read -ra cmd <<<"$line"
  for v in $o; do
    dir=$a; [ $v = branch ] && dir=$b
    u=$( { time "$dir/${cmd[0]}" "${cmd[@]:1}" --max-seconds $s --no-dump >"$t/out" 2>"$t/err"; } 2>&1 )
    echo "$i $w ${s}s $v user=$u console=$(shasum -a 256 <"$t/out" | cut -c1-12) $(grep -aoE '[0-9]+ interrupts' "$t/err" | sed -E 's,(.*) (.*),\2=\1,')"
  done
done; done
