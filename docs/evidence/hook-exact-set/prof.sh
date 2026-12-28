#!/bin/bash
# prof.sh BIN_DIR WORKLOAD SECONDS OUT [EXTRA ARGS...]: samply profile (4 kHz, presymbolicated) of one run
set -u
here=$(cd "$(dirname "$0")" && pwd)
read -r bin args <<<"$("$here/wl.sh" "$2")"
samply record --save-only --unstable-presymbolicate -r 4000 -o "$4" -- "$1/$bin" $args "${@:5}" --max-seconds "$3" --no-dump >/dev/null 2>"$4.err"
