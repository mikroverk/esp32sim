#!/bin/bash
# insns.sh SECONDS "EXTRA ARGS" "NAME=DIR ..." WORKLOAD...: host instructions retired per run (macOS /usr/bin/time -l), smallest of 3
set -e
s=$1; read -ra extra <<<"$2"; read -ra builds <<<"$3"; shift 3; d=$(dirname "$0"); t=$(mktemp -d); trap 'rm -r "$t"' EXIT
for w in "$@"; do line=$("$d/wl.sh" "$w"); read -ra cmd <<<"$line"; row="$w ${s}s ${extra[*]}"
  for v in "${builds[@]}"; do for k in 1 2 3; do
    /usr/bin/time -l "${v#*=}/${cmd[0]}" "${cmd[@]:1}" "${extra[@]}" --max-seconds $s --no-dump >/dev/null 2>"$t/err"; awk '/instructions retired/{print $1}' "$t/err"
  done | sort -n | head -1 > "$t/n"; row+=" ${v%%=*}=$(cat "$t/n")"; done; echo "$row"
done
