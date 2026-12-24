#!/bin/bash
# mem-cost.sh MAIN_DIR BRANCH_DIR: seven alternating rounds of mem_cost.rs; host cycles and instructions (macOS `time -l`)
# per guest instruction. The run's set-up is about 2 % of the cycles at most (DRAM on the branch).
t=$(mktemp)
for r in 0 1 2 3 4 5 6; do for m in dram:100 psram:40 gpio:10 rtc-slow:100; do for j in 0 1; do
  if [ $(((r + j) % 2)) = 0 ]; then tag=main d=$1; else tag=branch d=$2; fi
  l=$(sysctl -n vm.loadavg | awk '{print $2}'); o=$(/usr/bin/time -l -o "$t" "$d/mem_cost" ${m%:*} ${m#*:})
  echo "$r load=$l $tag $o $(awk -v n=${m#*:} '/cycles elapsed/{c=$1} /instructions retired/{i=$1} END{printf "cycles %.2f insns %.2f", c/n/1e6, i/n/1e6}' "$t")"
done; done; done; rm "$t"
