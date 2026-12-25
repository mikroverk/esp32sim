#!/bin/bash
# campaign.sh MAIN_DIR BRANCH_DIR ROUNDS: every workload of EX280, ROUNDS alternating main/branch
# pairs each (the order flips every round); one line per run (rounds.sh format).
set -u
here=$(cd "$(dirname "$0")" && pwd)
main=$1; branch=$2; n=$3; flood=${FLOOD:?set FLOOD to the script flood.py writes: python3 -I flood.py 600 10}
for ((r = 1; r <= n; r++)); do
  for spec in "classic-gatt 300" "s3-gatt 300" "c6-gatt 60" "classic-gatt-flood 60" "s3-gatt-flood 60" "c6-gatt-flood 30" \
              "classic-hello 30" "s3-hello 30" "c3-hello 30" "c6-hello 30" "pocket-tank 30"; do
    set -- $spec; wl=$1; secs=$2; extra=()
    case $wl in *-flood) wl=${wl%-flood}; extra=(--script "$flood");; esac
    # round r of this workload: rotate the order by r
    "$here/rounds.sh" 1 "$wl" "$secs" "$( ((r % 2)) && echo "main=$main branch=$branch" || echo "branch=$branch main=$main")" ${extra[@]+"${extra[@]}"} | sed "s/^1 /$r ${spec// /:} /"
  done
done
