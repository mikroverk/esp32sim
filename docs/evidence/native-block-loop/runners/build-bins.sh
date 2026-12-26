#!/bin/bash
# build-bins.sh OUT: the CLI of main, of the loop, and of both with PR 537 (9ba2e06e) merged; "null" is a copy of main
set -eo pipefail
out=$1; mkdir -p "$out"; base=60e94fc398c7435fa393fff00d0f5fc1f31202f5; loop=${LOOP:?}; pr=9ba2e06eb7b64cec2621eddc91e674d6284bff71
git config user.name bench; git config user.email bench@localhost
git fetch -q https://github.com/mikroverk/esp32sim main; git fetch -q https://github.com/mikroverk/esp32sim refs/pull/537/head
tree() { git worktree add -q --detach "../t-$1" "$2"; }
pr537() { ( cd "../t-$1"; git merge -q --no-commit --no-ff $pr >/dev/null 2>&1 || true
  [ "$(git diff --name-only --diff-filter=U)" = docs/experiments.md ]; git checkout -q --ours docs/experiments.md ); }
tree main $base; tree loop "$loop"; tree m537 $base; pr537 m537; tree m537loop "$loop"; pr537 m537loop
python3 - <<'P'
p = '../t-m537loop/xtensa-lx7/src/block.rs'; s = open(p).read(); a = 'cpu.boundary_bloom & pc_bit(cpu.pc) != 0 {'
assert s.count(a) == 1; open(p, 'w').write(s.replace(a, 'cuts_block(cpu, cpu.pc) {'))
P
for t in main loop m537 m537loop; do ( cd "../t-$t"; cargo build --release -p esp32sim --bin esp32sim ); mkdir -p "$out/$t"; cp "../t-$t/target/release/esp32sim" "$out/$t/"; done
mkdir "$out/null"; cp "$out/main/esp32sim" "$out/null/"; sha256sum "$out"/*/esp32sim
