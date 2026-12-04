// web/wasm/worker.js's virtual BLE messages (`ble-virtual`, `ble`, the `{ ble }` lines) against a fake
// module whose peer queues commands as esp-soc's does: one at a time, a `connect` only while the guest
// advertises and no link is up, and anything else only on a link, so a command at the front of the
// queue holds up what is behind it. node --test tools/webble-worker.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';
import { applyExperiments } from '../web/wasm/experiments.mjs';
import { createPacing } from '../web/wasm/pacing.mjs';

const source = (await readFile(new URL('../web/wasm/worker.js', import.meta.url), 'utf8')).replace(/^import .*;\n/gm, '');

function fakePeer() {
  const p = { connected: false, advertising: true, pending: null, queue: [], lines: [], received: [], endLink: false, at: 0 };
  const line = (text) => p.lines.push(`t=${(p.at += 0.01).toFixed(6)}s ${text}`);
  p.run = () => {
    while (!p.pending && p.queue.length) {
      const c = p.queue[0];
      if (c === 'connect') { if (!p.advertising || p.connected) break; p.queue.shift(); p.advertising = false; p.pending = 'connecting'; break; }
      if (!p.connected) break;
      p.queue.shift();
      if (c.startsWith('write-cmd ')) { line(`write command handle=0x${parseInt(c.split(' ')[1], 16).toString(16).padStart(4, '0')}`); continue; }
      p.pending = c;
    }
  };
  p.command = (text) => {
    p.received.push(text);
    if (text === 'disconnect') { if (!p.connected) return 1; p.endLink = true; p.pending = null; return 0; }
    if (!/^(connect|discover|read \S+|write \S+ \S+|write-cmd \S+ \S+|subscribe \S+)$/.test(text)) return 1;
    p.queue.push(text);
    p.run();
    return 0;
  };
  // one run slice of the guest
  p.slice = () => {
    if (p.endLink) { p.endLink = false; p.connected = false; p.pending = null; p.advertising = true; line('disconnected'); line('advertising service=ff02'); }
    else if (p.pending === 'connecting') { p.pending = null; p.connected = true; line('connected handle=0x0001 guest=peripheral'); }
    else if (p.pending?.startsWith('read ')) { const h = parseInt(p.pending.split(' ')[1], 16); p.pending = null; line(`read handle=0x${h.toString(16).padStart(4, '0')} value=2a text="*"`); }
    p.run();
  };
  return p;
}

function harness({ enable = 0 } = {}) {
  let wall = 0, cycles = 0, stopWith = 0;
  const timers = [], messages = [], calls = [];
  const peer = fakePeer();
  const memory = new WebAssembly.Memory({ initial: 1 });
  const bytes = () => new Uint8Array(memory.buffer);
  const wasm = {
    memory,
    esp32sim_alloc: () => 128, esp32sim_free() {}, esp32sim_new: () => 1,
    esp32sim_delete() {}, esp32sim_set_jit() {}, esp32sim_boot: () => 0,
    esp32sim_net_new: () => 2, esp32sim_net_delete() {}, esp32sim_net_add: () => 0,
    esp32sim_cpu_hz: () => 240e6, esp32sim_cycles: () => cycles, esp32sim_insns: () => cycles,
    esp32sim_run(_emu, amount) { cycles += amount; peer.slice(); const rc = stopWith; stopWith = 0; return rc; },
    esp32sim_out_take: () => 0,
    esp32sim_ble_virtual(emu) { calls.push(['enable', emu]); return enable; },
    esp32sim_ble_virtual_command(emu, p, n) { calls.push(['command', emu]); return peer.command(new TextDecoder().decode(bytes().subarray(p, p + n))); },
    esp32sim_ble_virtual_take(emu) {
      calls.push(['take', emu]);
      const l = peer.lines.shift(); if (l === undefined) return 0;
      const b = new TextEncoder().encode(l); bytes().set(b, 4096); return b.length;
    },
    esp32sim_ble_ptr: () => 4096,
  };
  const context = {
    applyExperiments, createPacing, createJitHost: () => ({ imports: {} }), TextEncoder, TextDecoder, MessageChannel: undefined,
    performance: { now: () => wall, timeOrigin: 0 }, Date, postMessage: (m) => messages.push(m),
    WebAssembly: { instantiate: async () => ({ instance: { exports: wasm } }) },
    setTimeout: (callback, delay) => timers.push({ callback, delay }),
  };
  runInNewContext(source, context);
  const send = (data) => context.onmessage({ data });
  let id = 0;
  return {
    peer, messages, calls, send,
    async boot() {
      await send({ op: 'init' }); await send({ op: 'create', board: 'none' });
      await send({ op: 'ble-virtual', elf: new ArrayBuffer(4) }); await send({ op: 'start' });
    },
    // one turn of the worker's loop: the slices due, then their lines
    turn(rc = 0) { stopWith = rc; wall += 5; const t = timers.splice(0); for (const { callback } of t) callback(); },
    async ble(command) {
      const n = ++id, from = messages.length;
      await send({ op: 'ble', id: n, command });
      const after = messages.slice(from);
      return { ok: after.find((m) => m.bleDone === n)?.ok, after };
    },
    lines: () => messages.filter((m) => m.ble !== undefined).map((m) => m.ble.replace(/^t=\S+\s+/, '')),
  };
}

test('a command needs a live, started emulator with the controller on, and never reaches a deleted one', async () => {
  const h = harness();
  await h.send({ op: 'init' });
  assert.equal((await h.ble('connect')).ok, false, 'no emulator yet');
  await h.send({ op: 'create', board: 'none' });
  assert.equal((await h.ble('connect')).ok, false, 'no virtual controller');
  await h.send({ op: 'ble-virtual', elf: new ArrayBuffer(4) });
  assert.equal((await h.ble('connect')).ok, false, 'not started');
  await h.send({ op: 'start' });
  assert.equal((await h.ble('connect')).ok, true);
  h.turn();
  assert.deepEqual(h.lines(), ['connected handle=0x0001 guest=peripheral']);
  // a network replaces the emulator: the controller flag goes with it
  await h.send({ op: 'net-create', nodes: [] });
  const after = h.calls.length;
  assert.equal((await h.ble('read 0x12')).ok, false);
  await h.send({ op: 'ble-virtual', elf: new ArrayBuffer(4) });
  assert.deepEqual(h.calls.slice(after), [], 'nothing called with emulator 0');
  assert(h.calls.every(([, emu]) => emu !== 0));
});

test('a stopped guest answers nothing: commands are refused after stop and after the run ends', async () => {
  const h = harness();
  await h.boot();
  await h.send({ op: 'stop' });
  const refused = await h.ble('connect');
  assert.equal(refused.ok, false);
  assert.match(refused.after.find((m) => m.log).log, /not running/);
  const g = harness();
  await g.boot();
  g.turn(1);
  assert(g.messages.some((m) => m.stopped === 1));
  assert.equal((await g.ble('connect')).ok, false);
  assert.deepEqual(g.peer.received, []);
});

test('what a command produces at once comes before its answer', async () => {
  const h = harness();
  await h.boot();
  await h.ble('connect'); h.turn();
  const w = await h.ble('write-cmd 0x12 01');
  assert.equal(w.ok, true);
  assert.deepEqual(w.after.map((m) => m.ble !== undefined ? 'line ' + m.ble.replace(/^t=\S+\s+/, '') : 'done'), ['line write command handle=0x0012', 'done']);
});

test('without a link only connect reaches the peer, so a command racing the link\'s end cannot hold up the next connect', async () => {
  const h = harness();
  await h.boot();
  await h.ble('connect'); h.turn();
  assert.equal((await h.ble('read 0x12')).ok, true);
  h.turn();
  assert(h.lines().includes('read handle=0x0012 value=2a text="*"'));
  // the guest ends the link (its own disconnect, a reboot, a controller reset: the same line); the
  // page sent a read before it saw the line
  h.peer.endLink = true;
  h.turn();
  assert(h.lines().includes('disconnected'));
  const late = await h.ble('read 0x12');
  assert.equal(late.ok, false);
  assert.match(late.after.find((m) => m.log).log, /no link/);
  for (const c of ['discover', 'write 0x12 01', 'write-cmd 0x12 01', 'subscribe 0x16']) assert.equal((await h.ble(c)).ok, false, c);
  assert.equal((await h.ble('disconnect')).ok, false, 'the peer refuses it: no link');
  assert.equal((await h.ble('connect')).ok, true);
  h.turn();
  assert.equal(h.lines().filter((l) => l.startsWith('connected ')).length, 2, 'the next connect is not stuck behind the read');
  assert.equal((await h.ble('read 0x12')).ok, true, 'the new link takes commands');
  assert.deepEqual(h.peer.queue, []);
});

test('the page\'s own disconnect ends the link; a connect right after it waits for the guest, then runs', async () => {
  const h = harness();
  await h.boot();
  await h.ble('connect'); h.turn();
  assert.equal((await h.ble('disconnect')).ok, true);
  assert.equal((await h.ble('connect')).ok, true, 'queued: the link has not ended yet');
  h.turn();
  assert(h.lines().includes('disconnected'));
  h.turn();
  assert.equal(h.lines().filter((l) => l.startsWith('connected ')).length, 2);
});

test('a new emulator starts without a link or controller', async () => {
  const h = harness();
  await h.boot();
  await h.ble('connect'); h.turn();
  await h.send({ op: 'create', board: 'none' });
  await h.send({ op: 'ble-virtual', elf: new ArrayBuffer(4) });
  await h.send({ op: 'start' });
  assert.equal((await h.ble('read 0x12')).ok, false, 'the old link is gone');
  const bad = harness({ enable: 1 });
  await bad.boot();
  assert.equal(bad.messages.find((m) => m.started !== undefined).started, false, 'a controller that would not enable fails the start');
  assert.equal((await bad.ble('connect')).ok, false);
});
