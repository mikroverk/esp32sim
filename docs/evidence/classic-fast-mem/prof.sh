#!/bin/bash
# prof.sh BIN_DIR TAG WORKLOAD SECONDS: samply profile (2 kHz) of one run, into $OUT
read -r bin args <<<"$("$(dirname "$0")/wl.sh" "$3")"
samply record --save-only --unstable-presymbolicate -r 2000 -o "${OUT:?}/$3-$2.json.gz" -- "$1/$bin" $args --max-seconds "$4" --no-dump >/dev/null 2>"${OUT:?}/$3-$2.err"
