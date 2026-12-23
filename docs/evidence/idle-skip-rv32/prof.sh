#!/bin/bash
# prof.sh BIN_DIR OUT_DIR SECONDS WORKLOAD: self time by function (macOS sample, 1 ms), skipping the first second
b=$1; o=$2; s=$3; w=$4; mkdir -p $o
set -- $("$(dirname "$0")"/wl.sh $w); x=$1; shift
$b/$x "$@" --max-seconds $s --no-dump >/dev/null 2>&1 & p=$!
sleep 1; sample $p 4 1 -mayDie -file $o/$w.sample >/dev/null 2>&1; wait $p
echo "== $w"; sed -n '/Sort by top of stack/,/^Binary Images/p' $o/$w.sample | sed 1d | head -9
