#!/bin/bash
# census.sh BIN_DIR OUT_DIR SECONDS WORKLOAD...: a census run each, three at a time
b=$1; o=$2; s=$3; shift 3; mkdir -p $o
printf '%s\n' "$@" | xargs -P 3 -n 1 "$(dirname "$0")"/one.sh $b $o $s | sort
