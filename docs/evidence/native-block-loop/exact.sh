#!/bin/bash
# exact.sh WL:SEC...: main, the branch and the branch with --no-jit: guest results side by side
here=$(cd "$(dirname "$0")" && pwd)
for w in "$@"; do for x in main loop; do for j in "" --no-jit; do "$here/run.sh" "$here/../bin/$x" "$x$j" "${w%:*}" "${w#*:}" $j; done; done; done
