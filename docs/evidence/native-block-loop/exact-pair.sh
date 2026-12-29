#!/bin/bash
# exact-pair.sh BASE:BIN...: guest results of BIN against BASE on twelve workloads, JIT and --no-jit, and the S3 with native virtual quanta; three at a time
here=$(cd "$(dirname "$0")" && pwd); export here
one() { p=$1 w=$2 s=$3 j=$4 vq=$5; [ "$vq" = - ] && unset ESP32SIM_VQ_NATIVE || export ESP32SIM_VQ_NATIVE=1; [ "$j" = - ] && j=
  for x in ${p%:*} ${p#*:}; do OUT=$here/../runs/exact-pair/$x$j$vq "$here/run.sh" "$here/../bin/$x" $x "$w" "$s" $j | sed 's/^[^|]*| //' >$here/../runs/exact-pair/$w-$x$j$vq.r; done
  a=$(cat $here/../runs/exact-pair/$w-${p%:*}$j$vq.r); b=$(cat $here/../runs/exact-pair/$w-${p#*:}$j$vq.r)
  [ -n "$a" ] && [ "$a" = "$b" ] && echo "same $p $w ${s}s ${j:-jit} vq_native=$vq | $a" || printf 'DIFF %s %s %s vq=%s\n  %s\n  %s\n' "$p" "$w" "${j:-jit}" "$vq" "$a" "$b"; }
export -f one; mkdir -p $here/../runs/exact-pair
W="classic-crypto:1 classic-gatt:8 classic-http:12 classic-busy:1 classic-hello:20 classic-lcd:1 s3-crypto:1 s3-gatt:8 s3-http:12 s3-busy:1 s3-hello:30 pocket-tank:1"
for p in "$@"; do for w in $W; do for j in - --no-jit; do echo $p ${w%:*} ${w#*:} $j -; case $w in s3-*|pocket*) echo $p ${w%:*} ${w#*:} $j 1;; esac; done; done; done | xargs -P 3 -L 1 bash -c 'one "$@"' _
