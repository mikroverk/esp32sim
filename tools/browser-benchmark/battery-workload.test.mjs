// Offline control-flow test for fixed-duration workloads: mocked WASM exports, no emulator.
// Run: node --test tools/browser-benchmark/battery-workload.test.mjs
import test from 'node:test';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import assert from 'node:assert/strict';

const root = path.resolve(import.meta.dirname, '../..');
const harness = path.join(root, 'tools/browser-benchmark');
const workloads = JSON.parse(await fs.readFile(path.join(harness, 'workloads.json'), 'utf8'));
const workload = {name: 'pocket-tank', ...workloads['pocket-tank']};

async function importBattery() {
  const temp = await fs.mkdtemp(path.join(os.tmpdir(), 'esp32-battery-workload-'));
  let source = await fs.readFile(path.join(harness, 'battery.mjs'), 'utf8');
  source = source.replace("'./verdict.mjs'", JSON.stringify(pathToFileURL(path.join(harness, 'verdict.mjs')).href));
  source = source.replace("'/web/wasm/jit.mjs'", JSON.stringify(pathToFileURL(path.join(root, 'web/wasm/jit.mjs')).href));
  source = source.replace("'/web/wasm/experiments.mjs'", JSON.stringify(pathToFileURL(path.join(root, 'web/wasm/experiments.mjs')).href));
  await fs.writeFile(path.join(temp, 'battery.mjs'), source);
  const module = await import(pathToFileURL(path.join(temp, 'battery.mjs')).href);
  return {module, temp};
}

// A stand-in that prints `lines` on UART0 once per run slice and advances a guest second per slice.
function mockExports(lines, calls) {
  const memory = {buffer: new ArrayBuffer(131072)};
  const msg = new TextEncoder().encode(JSON.stringify({t: 'serial', src: 'uart0', data: lines}));
  new Uint8Array(memory.buffer).set(msg, 32768);
  let cycles = 0;
  return {
    memory,
    esp32sim_alloc: () => 128, esp32sim_free: () => {},
    esp32sim_new: () => 1, esp32sim_boot: () => 0, esp32sim_set_jit: () => {},
    esp32sim_load: (_emu, kind) => { calls.push(['load', kind]); return 0; },
    esp32sim_load_at: (_emu, offset) => { calls.push(['load_at', offset]); return 0; },
    esp32sim_cpu_hz: () => 240_000_000, esp32sim_cycles: () => cycles,
    esp32sim_run: () => { cycles += 240_000_000; return 0; },
    esp32sim_out_take: () => 1, esp32sim_out_kind: () => 1,
    esp32sim_out_ptr: () => 32768, esp32sim_out_len: () => msg.length,
    esp32sim_insns: () => cycles, esp32sim_block_jit_insns: () => 0,
    esp32sim_delete: () => {},
  };
}

async function run(lines, config = workload, extraExports = {}) {
  const {module, temp} = await importBattery();
  const realInstantiate = WebAssembly.instantiate;
  const calls = [];
  try {
    WebAssembly.instantiate = async () => ({instance: {exports: {...mockExports(lines, calls), ...extraExports, ...Object.fromEntries((config.exports ?? []).map(([name]) => [name, (_emu, ...args) => { calls.push([name, ...args]); return 0; }]))}}});
    const result = await module.runBattery(async () => new Uint8Array(), () => {}, true, false, config);
    return {result, calls};
  } finally {
    WebAssembly.instantiate = realInstantiate;
    await fs.rm(temp, {recursive: true, force: true});
  }
}

test('pocket-tank loads its model at the flash offset, runs its guest duration and passes its checks', async () => {
  const {result, calls} = await run('I (1) advisor: zone 2 -> explore [1800 ms, 24.3 tok/s]\nI (2) display: 62.5 fps | render 3.2 ms\n');
  assert.deepEqual(calls.filter(([kind]) => kind === 'load').map(([, k]) => k), [0, 1, 2, 3], 'rom, bootloader, ptable and app, no ELF');
  assert.deepEqual(calls.filter(([kind]) => kind === 'load_at'), [['load_at', 0x290000]]);
  assert.equal(result.workload, 'pocket-tank');
  assert.equal(result.status, 'completed');
  assert.equal(result.guestSeconds, 30);
  assert.equal(result.verdict, null);
  assert.equal(result.verdictValidation.schema, 'pocket-tank-v1');
  assert.ok(result.checks.every(check => check.count >= check.min));
  assert.equal(result.passed, true);
});

test('hardware receipts retain the requested key, alias and actually applied exports', async () => {
  const config = {name: 'pocket-tank', key: 'pocket-tank-hw', ...workloads['pocket-tank-hw']};
  // A bisected workload must record precisely the subset it used.
  config.exports = config.exports.filter((_, n) => n !== 8);
  const {result, calls} = await run('', config);
  assert.equal(result.workload, 'pocket-tank-hw');
  assert.equal(result.workloadAlias, 'pocket-tank');
  assert.deepEqual(result.appliedExports, config.exports);
  assert.deepEqual(calls.filter(([name]) => name.startsWith('esp32sim_')), config.exports);
});

test('pocket-tank fails when the model never decides', async () => {
  const {result} = await run('I (2) display: 62.5 fps | render 3.2 ms\n');
  assert.equal(result.status, 'completed');
  assert.equal(result.checks.find(check => check.name === 'model_decisions').count, 0);
  assert.equal(result.passed, false);
});

test('pocket-tank rejects a firmware panic even when the checks pass', async () => {
  const {result} = await run('I (1) advisor: x [1 ms, 24.3 tok/s]\nI (2) display: 62.5 fps\nGuru Meditation Error: simulated\n');
  assert.equal(result.status, 'firmware-failure');
  assert.equal(result.passed, false);
});

const ticks = (word, list) => `${word}: start\r\n` + list.map(([n, ms]) => `${word}: tick ${n} at ${ms} ms\n`).join('');
const nineteen = Array.from({length: 19}, (_, i) => [i + 1, 1003 + 1000 * i]);

test('realtime checks hold exact counts, consecutive tick numbers and millisecond steps', async () => {
  const {module, temp} = await importBattery();
  try {
    for (const key of ['busy-poll-esp32', 'delay-s3']) {
      const word = key.startsWith('busy') ? 'busy-poll' : 'delay';
      const evaluate = serial => workloads[key].checks.map(check => module.evaluateCheck(check, serial));
      assert.ok(evaluate(ticks(word, nineteen)).every(check => check.passed), key);
      const failures = {
        'a skipped tick': nineteen.filter(([n]) => n !== 7),
        'a restart': [...nineteen.slice(0, 9), ...nineteen.slice(0, 10)],
        'a late tick': nineteen.map(([n, ms]) => [n, n === 12 ? ms + 5 : ms]),
        'a frozen clock': nineteen.map(([n, ms]) => [n, n > 15 ? 15003 : ms]),
      };
      for (const [name, list] of Object.entries(failures)) {
        assert.ok(evaluate(ticks(word, list)).some(check => !check.passed), `${key}: ${name}`);
      }
      const twice = evaluate(ticks(word, nineteen) + `${word}: start\r\n`);
      assert.equal(twice.find(check => check.name === 'start').passed, false, `${key}: a second start line`);
    }
    const hello = serial => workloads['hello-s3'].checks.map(check => module.evaluateCheck(check, serial));
    const countdown = n => Array.from({length: n}, (_, i) => `Restarting in ${10 - i} seconds...\n`).join('');
    assert.ok(hello('Hello world!\n' + countdown(8)).every(check => check.passed));
    assert.equal(hello('Hello world!\n' + countdown(7)).every(check => check.passed), false, 'one line short');
    assert.equal(hello('Hello world!\n' + countdown(3) + 'Hello world!\n' + countdown(5)).every(check => check.passed), false, 'a reboot');
  } finally {
    await fs.rm(temp, {recursive: true, force: true});
  }
});

test('a failed sequence fails the run even when every pattern matched often enough', async () => {
  const config = {name: 'busy-poll-esp32', key: 'busy-poll-esp32', ...workloads['busy-poll-esp32'], guestSeconds: 1};
  const {result} = await run(ticks('busy-poll', nineteen.map(([n, ms]) => [n === 3 ? 4 : n, ms])), config);
  assert.equal(result.status, 'completed');
  assert.ok(result.checks.every(check => check.count >= check.min));
  assert.equal(result.passed, false);
  assert.match(result.checks.find(check => check.name === 'ticks').problems[0], /counts 4, expected 3/);
});

test('results keep the board, memory and clock the run used', async () => {
  const config = {name: 'hello-esp32', key: 'hello-esp32', ...workloads['hello-esp32'], guestSeconds: 1};
  const {result} = await run('', config);
  assert.deepEqual([result.board, result.flashMb, result.psramMb, result.cpuHz], ['esp32dev', 4, 0, 240_000_000]);
  const {result: amoled} = await run('');
  assert.deepEqual([amoled.board, amoled.flashMb, amoled.psramMb], ['waveshare-amoled18-v2', 16, 8]);
});

test('any diagnostic export marks the capture instrumented, the CPU census included', async () => {
  const {result: production} = await run('');
  assert.equal(production.instrumented, false);
  for (const name of ['esp32sim_kernel_census', 'esp32sim_profile_report', 'esp32sim_test_block_jit', 'esp32sim_test_classic_jit_insns']) {
    const {result} = await run('', workload, {[name]: () => 0});
    assert.equal(result.instrumented, true, name);
    assert.deepEqual(result.diagnosticExports, [name]);
  }
  const {module, temp} = await importBattery();
  const sections = await import(pathToFileURL(path.join(root, 'tools/check-wasm-sections.mjs')).href);
  assert.equal(module.DIAGNOSTIC_EXPORT.source, sections.DIAGNOSTIC_EXPORT.source, 'the battery and the static check agree');
  await fs.rm(temp, {recursive: true, force: true});
});
