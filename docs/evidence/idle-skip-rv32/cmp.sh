#!/bin/bash
# cmp.sh MAIN_DIR BRANCH_DIR SECONDS WORKLOAD...: the same runs on two census builds; "same" when the
# instructions executed, idle and busy cycles, the hash of every trap's cycle, the counts, the console and the stderr reports agree
d=$(dirname "$0"); a=$1; b=$2; s=$3; shift 3
"$d"/census.sh $a runs/x-main $s "$@" > runs/x-main.txt; "$d"/census.sh $b runs/x-branch $s "$@" > runs/x-branch.txt
norm() { sed -E 's/idle_rounds [0-9]+ //; s/sizes.* ([0-9]+ exceptions)/\1/' $1; }
for w in "$@"; do
  m=$(norm runs/x-main.txt | grep "^$w "); n=$(norm runs/x-branch.txt | grep "^$w ")
  e=$(diff <(grep -av '^\[census\]\|insns/s\|MIPS\|wall\|\[emu\] stop' runs/x-main/$w.err) <(grep -av '^\[census\]\|insns/s\|MIPS\|wall\|\[emu\] stop' runs/x-branch/$w.err) | head -3)
  r() { grep "^$w " $1 | grep -o 'idle_rounds [0-9]*'; }
  [ "$m" = "$n" ] && [ -z "$e" ] && echo "same $n | $(r runs/x-main.txt) -> $(r runs/x-branch.txt)" || { echo "DIFF $w"; echo "  $m"; echo "  $n"; echo "$e"; }
done
