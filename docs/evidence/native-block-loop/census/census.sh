#!/bin/bash
# census.sh: main and the census build on every workload, three at a time (counts only)
export HERE=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "classic-crypto 3" "classic-gatt 20" "classic-http 20" "classic-busy 3" "classic-hello 10" "classic-lcd 3" "s3-crypto 3" "s3-gatt 20" |
  xargs -P 3 -L 1 bash -c 'for b in main census; do ESP32SIM_CENSUS_OUT=$HERE/../runs/census/$0.txt nice -n 5 $HERE/run.sh $HERE/../bin/$b $b $0 $1; done'
