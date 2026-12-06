import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { checkProductionSections, checkTimingArtifact } from './check-wasm-sections.mjs';

function policy(overrides = {}) {
  const env = { ...process.env };
  for (const key of ['RUSTFLAGS', 'CARGO_PROFILE_RELEASE_DEBUG', 'CARGO_PROFILE_RELEASE_STRIP']) delete env[key];
  Object.assign(env, overrides);
  return execFileSync('sh', ['-c', '. ./tools/wasm-rustflags.sh; printf "%s\\n%s\\n%s" "$CARGO_PROFILE_RELEASE_DEBUG" "$CARGO_PROFILE_RELEASE_STRIP" "$RUSTFLAGS"'], { env, encoding: 'utf8' }).split('\n');
}
test('unset and empty Cargo debug/strip use production defaults', () => {
  for (const overrides of [{}, { CARGO_PROFILE_RELEASE_DEBUG: '', CARGO_PROFILE_RELEASE_STRIP: '' }]) {
    assert.deepEqual(policy(overrides).slice(0, 2), ['0', 'debuginfo']);
  }
});
test('debug 1/2 and strip overrides remain explicit choices', () => {
  for (const debug of ['1', '2']) {
    assert.deepEqual(policy({ CARGO_PROFILE_RELEASE_DEBUG: debug }).slice(0, 2), [debug, 'none']);
  }
  assert.equal(policy({ CARGO_PROFILE_RELEASE_STRIP: 'none' })[1], 'none');
  assert.equal(policy({ RUSTFLAGS: '' })[2], '');
});
const header = [0, 97, 115, 109, 1, 0, 0, 0];
function moduleWith(...names) {
  return Uint8Array.from([...header, ...names.flatMap(name => [0, name.length + 1, name.length, ...Buffer.from(name)])]);
}
test('production guard accepts name but rejects DWARF, stripped names and malformed WASM', () => {
  assert.equal(checkProductionSections(moduleWith('name')).dwarfAbsent, true);
  for (const debug of ['.debug_info', '.debug_line', '.zdebug_info']) {
    assert.throws(() => checkProductionSections(moduleWith('name', debug)), /DWARF/);
  }
  assert.throws(() => checkProductionSections(moduleWith()), /name section/);
  assert.throws(() => checkProductionSections(Uint8Array.of(0)), WebAssembly.CompileError);
});
// One empty function exported under each name, then a name section.
function exporting(...names) {
  const bytes = names.flatMap((name, i) => [...Buffer.from([name.length]), ...Buffer.from(name), 0, i]);
  const section = (id, content) => [id, content.length, ...content];
  return Uint8Array.from([...header, ...section(1, [1, 0x60, 0, 0]), ...section(3, [names.length, ...names.map(() => 0)]),
    ...section(7, [names.length, ...bytes]), ...section(10, [names.length, ...names.flatMap(() => [2, 0, 0x0b])]),
    0, 5, 4, ...Buffer.from('name')]);
}
test('timing guard rejects the census, profile and qualification exports of diagnostic builds', () => {
  assert.deepEqual(checkTimingArtifact(exporting('esp32sim_run', 'esp32sim_insns')).diagnosticExports, []);
  for (const name of ['esp32sim_kernel_census', 'esp32sim_profile_report', 'esp32sim_test_block_jit', 'esp32sim_test_classic_jit_insns']) {
    assert.throws(() => checkTimingArtifact(exporting('esp32sim_run', name)), new RegExp(`diagnostic exports: ${name}`));
  }
  assert.throws(() => checkTimingArtifact(moduleWith('name', '.debug_info')), /DWARF/);
});
