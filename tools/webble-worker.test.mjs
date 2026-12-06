// web/wasm/worker.js's virtual BLE messages (`ble-virtual`, `ble`, the `{ ble }` lines) against a fake
// module whose peer queues commands as esp-soc's does: one at a time, a `connect` only while the guest
// advertises and no link is up, and anything else only on a link, so a command at the front of the
// queue holds up what is behind it. The last tests run the page's whole stack (web/webble's adapter and
// transport) over it. node --test tools/webble-worker.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';
import { applyExperiments } from '../web/wasm/experiments.mjs';
import { createPacing } from '../web/wasm/pacing.mjs';
import { startEmulator } from '../web/webble/emulator.mjs';
import { createBluetooth } from '../web/webble/bluetooth.mjs';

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

function harness({ enable = 0, peer = fakePeer(), post } = {}) {
  let wall = 0, cycles = 0, stopWith = 0;
  const timers = [], messages = [], calls = [];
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
    performance: { now: () => wall, timeOrigin: 0 }, Date, postMessage: (m) => { messages.push(m); post?.(m); },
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

// ---- the page's whole stack: web/webble/bluetooth.mjs over web/webble/emulator.mjs's transport, over
// this worker, with messages crossing one at a time in order as a browser posts them.

// The guest of tools/webble-adapter.test.mjs (0x180f; 0x2a19 read, write, notify; its CCCD 4) behind
// the same queue as fakePeer, each answer a slice after its command. `reset()` reboots it: the link
// ends with it (#455's `disconnected`), its CCCD clears, and it advertises again a slice later.
const ADV = 'advertising service=180f name="esp32sim" data=02010603030f18';
function gattPeer() {
  const p = { connected: false, advertising: false, booting: true, resetting: false, endLink: false, subscribed: false, notify: null, pending: null, queue: [], lines: [], received: [], at: 0 };
  const line = (text) => p.lines.push(`t=${(p.at += 0.01).toFixed(6)}s ${text}`);
  const handle = (h) => `0x${parseInt(h, 16).toString(16).padStart(4, '0')}`;
  p.run = () => {
    while (!p.pending && p.queue.length) {
      const c = p.queue[0];
      if (c === 'connect' ? !p.advertising || p.connected : !p.connected) break;
      p.queue.shift(); p.pending = c;
      if (c === 'connect') p.advertising = false;
    }
  };
  p.command = (text) => {
    p.received.push(text);
    if (text === 'disconnect') { if (!p.connected) return 1; p.endLink = true; p.pending = null; return 0; }
    if (!/^(connect|discover|read \S+|write \S+ \S+)$/.test(text)) return 1;
    p.queue.push(text);
    p.run();
    return 0;
  };
  const answer = (c) => {
    const [op, h, v] = c.split(' ');
    if (op === 'discover') for (const l of ['service start=0x0001 end=0xffff uuid=180f', 'characteristic declaration=0x0002 handle=0x0003 properties=0x1a uuid=2a19',
      'attribute handle=0x0001 uuid=2800', 'attribute handle=0x0002 uuid=2803', 'attribute handle=0x0003 uuid=2a19', 'attribute handle=0x0004 uuid=2902', 'discovery complete']) line(l);
    else if (op === 'read') line(handle(h) === '0x0003' ? 'read handle=0x0003 value=57 text="W"' : `ATT error request=0x0a handle=${handle(h)} error=0x02`);
    else if (op === 'write') { if (handle(h) === '0x0004') p.subscribed = v === '0100'; line(`write complete handle=${handle(h)}`); }
  };
  p.slice = () => {
    if (p.resetting) {
      p.resetting = false;
      if (p.connected) line('disconnected');
      Object.assign(p, { connected: false, advertising: false, booting: true, pending: null, subscribed: false });
      return;
    }
    if (p.booting) { p.booting = false; p.advertising = true; line(ADV); }
    else if (p.endLink) { Object.assign(p, { endLink: false, connected: false, subscribed: false, advertising: true }); line('disconnected'); line(ADV); }
    else if (p.pending === 'connect') { p.pending = null; p.connected = true; line('connected handle=0x0001 guest=peripheral'); }
    else if (p.pending) { const c = p.pending; p.pending = null; answer(c); }
    // sent whether or not the CCCD is on: what the page does with it is the adapter's own state
    if (p.notify !== null && p.connected) line(`notification handle=0x0003 value=${p.notify}`);
    p.notify = null;
    p.run();
  };
  p.reset = () => { p.resetting = true; };
  return p;
}

const within = (p, ms = 1000) => Promise.race([p, new Promise((_, rej) => setTimeout(() => rej(new Error(`not settled within ${ms} ms`)), ms))]);
const settled = (p) => { const s = { done: false }; p.then(() => { s.done = true; }, () => { s.done = true; }); return s; };

async function stack() {
  const peer = gattPeer(), logs = [], queue = [];
  let h, page, terminated = false;
  // one message per task, in the order posted, with the microtasks of each run before the next
  const deliver = () => { const { to, data } = queue.shift(); if (!terminated) to(data); };
  const post = (to, data) => { queue.push({ to, data }); setImmediate(deliver); };
  class FakeWorker {
    constructor() { page = this; h = harness({ peer, post: (m) => post((d) => page.onmessage?.({ data: d }), m) }); }
    postMessage(data) { post((d) => h.send(d), data); }
    terminate() { terminated = true; }
  }
  const fetch = async (url) => String(url).endsWith('.json')
    ? { ok: true, status: 200, json: async () => ({ board: 'none', ble: 'guest.elf' }) }
    : { ok: true, status: 200, arrayBuffer: async () => new ArrayBuffer(8) };
  const saved = { Worker: globalThis.Worker, fetch: globalThis.fetch };
  Object.assign(globalThis, { Worker: FakeWorker, fetch });
  let emulator;
  try {
    emulator = startEmulator({ fw: 'guest', onLog: (l) => logs.push(l) });
    await within(emulator.started);
  } finally { Object.assign(globalThis, saved); }
  const s = {
    peer, logs, emulator, h,
    bt: createBluetooth(emulator.transport, { chooserTimeoutMs: 1000 }),
    // every message posted so far has crossed, and so has what it led to
    async idle() { for (let quiet = 0; quiet < 3;) { quiet = queue.length ? 0 : quiet + 1; await new Promise((r) => setImmediate(r)); } },
    // the guest runs a slice at a time until the page's promise settles
    async drive(p, slices = 6) {
      const state = settled(p);
      for (let i = 0; i < slices && !state.done; i++) { await s.idle(); if (!state.done) h.turn(); }
      await s.idle();
      return within(p);
    },
  };
  return s;
}

async function connected(s) {
  const d = await s.drive(s.bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] }));
  // two overlapping connect() calls: one `connect` for the peer, and both get the server
  const servers = await s.drive(Promise.all([d.gatt.connect(), d.gatt.connect()]));
  assert(servers.every((x) => x === d.gatt));
  assert.deepEqual(s.peer.received, ['connect']);
  const c = await s.drive(d.gatt.getPrimaryService(0x180f).then((service) => service.getCharacteristic(0x2a19)));
  let events = 0;
  c.oncharacteristicvaluechanged = () => events++;
  await s.drive(c.startNotifications());
  s.peer.notify = '2a'; s.h.turn(); await s.idle();
  assert.equal(events, 1, 'notifying');
  return { d, c, events: () => events };
}

test('the whole stack: a guest reset with notifications on and a read racing it, a late refusal, then a reconnect', async () => {
  const s = await stack();
  const { d, c, events } = await connected(s);
  let fired = 0, reconnect;
  // as a page would: reconnect as soon as the link is gone, twice over
  d.ongattserverdisconnected = () => { fired++; reconnect = Promise.all([d.gatt.connect(), d.gatt.connect()]); };
  // The guest reboots in this slice. Its `disconnected` is on its way to the page, which has not seen it
  // and sends a read: the worker, which has, refuses the read, and that refusal reaches the page only
  // after the page has failed the read and sent its reconnect.
  s.peer.reset();
  s.h.turn();
  const read = c.readValue();
  read.catch(() => {});   // checked below, once the messages have crossed
  await s.idle();
  await assert.rejects(within(read), { name: 'NetworkError' }, 'the pending read settles with the link');
  assert.equal(fired, 1);
  assert(reconnect, 'the reconnect went out before the refusal came back');
  const waiting = settled(reconnect);
  await s.idle();
  assert.equal(waiting.done, false, 'the late refusal of the read leaves the newer connect alone');
  assert.equal(d.gatt.connected, false);
  // the guest boots and advertises; the peer runs the connect it held
  const servers = await s.drive(reconnect);
  assert(servers.every((x) => x === d.gatt));
  assert.equal(d.gatt.connected, true);
  assert.deepEqual(s.peer.received, ['connect', 'discover', 'write 0x4 0100', 'connect'], 'one connect per link; the refused read never reached the peer');
  assert(s.logs.some((l) => /ble: "read 0x3" refused: no link/.test(l)), 'the late refusal was the worker\'s');

  // the subscription went with the link: no event for it, and the old object writes nothing on the new link
  s.peer.notify = '2b'; s.h.turn(); await s.idle();
  assert.equal(events(), 1, 'no event after the reset');
  await assert.rejects(within(c.stopNotifications()), { name: 'InvalidStateError' });
  await assert.rejects(within(c.readValue()), { name: 'InvalidStateError' });
  await s.idle();
  assert.equal(s.peer.received.length, 4, 'nothing from the old objects');
  const c2 = await s.drive(d.gatt.getPrimaryService(0x180f).then((service) => service.getCharacteristic(0x2a19)));
  assert.notEqual(c2, c);
  let events2 = 0;
  c2.oncharacteristicvaluechanged = () => events2++;
  await s.drive(c2.startNotifications());
  assert.deepEqual(s.peer.received.slice(-2), ['discover', 'write 0x4 0100'], 'a new subscription writes the CCCD again');
  s.peer.notify = '2c'; s.h.turn(); await s.idle();
  assert.deepEqual([events(), events2], [1, 1]);
  assert.equal((await s.drive(c2.readValue())).getUint8(0), 0x57, 'the new link takes reads');
});

test('the whole stack: a guest that stops with notifications on and a read racing it settles once and refuses what follows', async () => {
  const s = await stack();
  const { d, c, events } = await connected(s);
  let fired = 0;
  d.ongattserverdisconnected = () => fired++;
  // The run ends in this slice (the guest halted). The read the page sends before it hears of it is
  // failed by the transport's close; the worker's own refusal of it comes after and answers nothing.
  s.h.turn(1);
  const read = c.readValue();
  read.catch(() => {});   // checked below, once the messages have crossed
  await s.idle();
  await assert.rejects(within(read), { name: 'NetworkError', message: /the emulator stopped \(code 1\)/ });
  assert(s.logs.some((l) => /ble: "read 0x3" refused: the emulator is not running/.test(l)), 'the worker refused it too, later');
  assert.equal(fired, 1);
  assert.equal(d.gatt.connected, false);
  await assert.rejects(within(c.startNotifications()), { name: 'NetworkError' });
  assert.equal(events(), 1);
  // nothing will answer again: refused at once, not left pending
  await assert.rejects(within(d.gatt.connect()), { name: 'NetworkError' });
  await assert.rejects(within(s.bt.requestDevice({ acceptAllDevices: true })), { name: 'NotFoundError' });
  assert.equal(await s.bt.getAvailability(), false);
  await s.idle();
  assert.deepEqual(s.peer.received, ['connect', 'discover', 'write 0x4 0100']);
});
