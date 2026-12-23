#!/bin/bash
# same.sh DIR_A DIR_B SECONDS WORKLOAD: "same" when console, stderr reports, instructions, exceptions and interrupts agree
d=$(dirname "$0"); read -ra cmd <<<"$("$d/wl.sh" "$4")"; t=$(mktemp -d)
for v in 1 2; do nice "${!v}/${cmd[0]}" "${cmd[@]:1}" --max-seconds $3 --no-dump >$t/$v.out 2>$t/$v.err; sed -E 's/insns in .*insn\/s;/insns;/' $t/$v.err >$t/$v.e; done
cmp -s $t/1.out $t/2.out && cmp -s $t/1.e $t/2.e && echo "same $4 $(shasum -a 256 <$t/2.out | cut -c1-12) $(grep -aoE '[0-9]+ insns; .*' $t/2.e)" || { echo "DIFF $4"; diff $t/1.e $t/2.e | head -4; }
rm -r $t
