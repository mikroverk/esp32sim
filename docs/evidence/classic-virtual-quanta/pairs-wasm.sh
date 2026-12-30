#!/bin/bash
# pairs-wasm.sh ROUNDS "TAG=MODULE ..." MANIFEST...: alternating runs of tools/wasm-test.mjs (macOS `time -l`: user CPU s, host
# instructions, cycles of the Node process). ESP32SIM_ROM_DIR is the caller's; run it from the repository root, without FW_DIR.
n=$1; read -r -a b <<<"$2"; shift 2; k=${#b[@]}; t=$(mktemp)
for ((r = 0; r < n; r++)); do for w in "$@"; do for ((j = 0; j < k; j++)); do
  x=${b[$(((j + r) % k))]}; o=$(ESP32SIM_WASM=${x#*=} /usr/bin/time -l -o "$t" node tools/wasm-test.mjs "$w" 2>&1 | grep "$w:")
  case $o in ok*) ;; *) echo "$w, ${x%%=*}: $o" >&2; exit 1;; esac
  echo "$r load=$(sysctl -n vm.loadavg | awk '{print $2}') $w ${x%%=*} user=$(awk '/ user /{print $3}' "$t") hinsns=$(awk '/instructions retired/{print $1}' "$t") hcycles=$(awk '/cycles elapsed/{print $1}' "$t") | $(sed -E 's/ in [0-9.]+ s wall \([^)]*\)//' <<<"$o")"
done; done; done
