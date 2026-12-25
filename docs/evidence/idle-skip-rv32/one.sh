#!/bin/bash
# one.sh BIN_DIR OUT_DIR SECONDS WORKLOAD: one run of a census build; prints its census line, traps and console hash
b=$1; o=$2; s=$3; w=$4
set -- $("$(dirname "$0")"/wl.sh $w); x=$1; shift
nice $b/$x "$@" --max-seconds $s --no-dump >$o/$w.out 2>$o/$w.err
echo "$w $(grep -a '^\[census\]' $o/$w.err) $(grep -ao '[0-9]* exceptions, [0-9]* interrupts' $o/$w.err) console $(shasum -a 256 < $o/$w.out | cut -c1-12)"
