// web/webble/bluetooth.mjs against a scripted virtual peer: the edges the demo in
// tools/webble-browser-test.mjs does not reach. The last tests are of web/webble/demo.mjs, the demo the
// launcher frames. node --test tools/webble-adapter.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { createBluetooth, BluetoothUUID } from '../web/webble/bluetooth.mjs';
import { DEMOS, demoPage, fetchDemo, framed, contain, POLICY } from '../web/webble/demo.mjs';

// The peer's lines for a guest with one service (0x180f; 0x2a19 read, write, notify; its CCCD 4),
// advertising flags, the service and manufacturer 0x0102's data aa bb.
const ADV = 'advertising service=180f name="esp32sim" data=02010603030f1805ff0201aabb';
function peer({ answers = true } = {}) {
  const listeners = [], closeListeners = [], sent = [];
  let connected = false;
  const emit = (l) => {
    // the link as the peer's lines tell it, so a test can end it with a line as the guest does
    if (l.startsWith('connected ')) connected = true; else if (l === 'disconnected') connected = false;
    queueMicrotask(() => { for (const f of listeners) f('t=1.000000s ' + l); });
  };
  const transport = {
    sent,
    emit,
    onLine: (f) => listeners.push(f),
    onClose: (f) => closeListeners.push(f),
    close: (reason) => { for (const f of closeListeners) f(reason); },
    command(text) {
      sent.push(text);
      const [op, h] = text.split(' ');
      if (op === 'disconnect') { if (!connected) return Promise.reject(new Error('disconnect requires a connection')); emit('disconnected'); return Promise.resolve(); }
      if (!answers) return Promise.resolve();
      // as the peer: a connect while a link is up waits for that link to end, so it answers nothing here
      if (op === 'connect' && connected) return Promise.resolve();
      if (op === 'connect') emit('connected handle=0x0001 guest=peripheral');
      if (op === 'discover') for (const l of ['service start=0x0001 end=0xffff uuid=180f', 'characteristic declaration=0x0002 handle=0x0003 properties=0x1a uuid=2a19',
        'attribute handle=0x0001 uuid=2800', 'attribute handle=0x0002 uuid=2803', 'attribute handle=0x0003 uuid=2a19', 'attribute handle=0x0004 uuid=2902', 'discovery complete']) emit(l);
      if (op === 'read') emit(h === '0x3' ? 'read handle=0x0003 value=57 text="W"' : `ATT error request=0x0a handle=${h} error=0x02`);
      if (op === 'write') emit(`write complete handle=0x${parseInt(h, 16).toString(16).padStart(4, '0')}`);
      return Promise.resolve();
    },
  };
  return transport;
}
// Fails instead of hanging when a promise is never settled (the bug a pending connect() was).
const within = (p, ms = 1000) => Promise.race([p, new Promise((_, rej) => setTimeout(() => rej(new Error(`not settled within ${ms} ms`)), ms))]);
const tick = () => new Promise((r) => setTimeout(r, 0));
const ready = async (t, opts) => { const bt = createBluetooth(t, { chooserTimeoutMs: 200, ...opts }); t.emit(ADV); await new Promise((r) => setTimeout(r, 0)); return bt; };

test('BluetoothUUID resolves names, aliases and UUIDs, and refuses the rest', () => {
  assert.equal(BluetoothUUID.getService('battery_service'), '0000180f-0000-1000-8000-00805f9b34fb');
  assert.equal(BluetoothUUID.getCharacteristic(0x2a19), '00002a19-0000-1000-8000-00805f9b34fb');
  assert.equal(BluetoothUUID.getDescriptor('gatt.client_characteristic_configuration'), '00002902-0000-1000-8000-00805f9b34fb');
  assert.throws(() => BluetoothUUID.getService('no_such_service'), TypeError);
  assert.throws(() => BluetoothUUID.getService('0000180F-0000-1000-8000-00805F9B34FB'), TypeError, 'upper case is not a UUID here');
});

test('requestDevice checks its options and matches the advertisement', async () => {
  const bt = await ready(peer());
  await assert.rejects(bt.requestDevice(), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{}] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{ namePrefix: '' }] }), TypeError);
  // canonicalizing a filter and its data filters (Web Bluetooth, "canonicalizing an LE scan filter")
  await assert.rejects(bt.requestDevice({ filters: [{ namePrefix: 'é'.repeat(125) }] }), TypeError, 'a name prefix of 250 UTF-8 bytes');
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [] }] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{ serviceData: [] }] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, dataPrefix: new Uint8Array(0) }] }] }), TypeError, 'an empty dataPrefix');
  await assert.rejects(bt.requestDevice({ filters: [{ serviceData: [{ service: 0x180f, dataPrefix: new ArrayBuffer(0) }] }] }), TypeError, 'an empty dataPrefix');
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102 }, { companyIdentifier: 0x0102, dataPrefix: new Uint8Array([0xaa]) }] }] }), TypeError, 'one company twice');
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ dataPrefix: new Uint8Array([0xaa]) }] }] }), TypeError, 'no companyIdentifier');
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, mask: new Uint8Array([0xff]) }] }] }), TypeError, 'a mask without a prefix');
  await assert.rejects(bt.requestDevice({ filters: [{ serviceData: [{ service: 'no_such_service' }] }] }), TypeError);
  await assert.rejects(bt.requestDevice({ acceptAllDevices: true, filters: [{ name: 'x' }] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{ name: 'other' }] }), { name: 'NotFoundError' });
  await assert.rejects(bt.requestDevice({ filters: [{ services: ['battery_service'] }], exclusionFilters: [{ namePrefix: 'esp' }] }), { name: 'NotFoundError' });
  // manufacturer data 0x0102 = aa bb, from the advertising data
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, dataPrefix: new Uint8Array([0xaa, 0xbc]) }] }] }), { name: 'NotFoundError' });
  const d = await bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, dataPrefix: new Uint8Array([0xaa, 0xbc]), mask: new Uint8Array([0xff, 0xf0]) }] }], optionalServices: [0x180f] });
  assert.equal(d.name, 'esp32sim');
  assert.equal(await bt.requestDevice({ filters: [{ namePrefix: 'esp', services: [0x180f] }] }), d, 'the same device again');
  assert.equal(await bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102 }] }] }), d, 'a company without a prefix matches its data');
  await assert.rejects(bt.requestDevice({ filters: [{ namePrefix: 'e'.repeat(248) }] }), { name: 'NotFoundError' }, '248 bytes is a valid prefix, of another name');
  assert.deepEqual(await bt.getDevices(), [d]);
});

test('requestDevice waits for a guest that has not advertised yet', async () => {
  const t = peer();
  const bt = createBluetooth(t, { chooserTimeoutMs: 1000 });
  const pending = bt.requestDevice({ filters: [{ services: ['battery_service'] }] });
  setTimeout(() => t.emit(ADV), 50);
  assert.equal((await pending).name, 'esp32sim');
});

test('GATT errors, refusals and the services filters allow', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ filters: [{ name: 'esp32sim' }], optionalServices: ['battery_service'] });
  await assert.rejects(d.gatt.getPrimaryService('battery_service'), { name: 'NetworkError' }, 'not connected');
  await d.gatt.connect();
  await assert.rejects(d.gatt.getPrimaryService('heart_rate'), { name: 'SecurityError' });
  const s = await d.gatt.getPrimaryService('battery_service');
  assert.equal(await d.gatt.getPrimaryService(0x180f), s);
  const c = await s.getCharacteristic('battery_level');
  assert.equal(await s.getCharacteristic(0x2a19), c, 'the same object for the same characteristic');
  assert.equal((await c.readValue()).getUint8(0), 0x57);
  await assert.rejects(c.writeValueWithoutResponse(new Uint8Array([1])), { name: 'NotSupportedError' }, 'no write without response');
  await assert.rejects(c.writeValue('nope'), TypeError);
  await assert.rejects(s.getCharacteristic(0x2a00), { name: 'NotFoundError' });
  const [cccd] = await c.getDescriptors();
  assert.equal(cccd.uuid, BluetoothUUID.getDescriptor(0x2902));
  await assert.rejects(cccd.readValue(), { name: 'NotSupportedError' }, 'ATT error 0x02 Read Not Permitted');
  await assert.rejects(cccd.writeValue(new Uint8Array([1, 0])), { name: 'SecurityError' });
  await c.startNotifications();
  assert.equal(t.sent.at(-1), 'write 0x4 0100');
  let value;
  c.oncharacteristicvaluechanged = (e) => { value = e.target.value.getUint8(0); };
  t.emit('notification handle=0x0003 value=2a text="*"');
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(value, 42);
  await c.stopNotifications();
  assert.equal(t.sent.at(-1), 'write 0x4 0000');
});

// A guest reboot, controller deinit or HCI reset on a connected link gives the same line as the guest's
// own disconnect (#279), so this covers them too.
test('a link the guest ends fails what is in flight, fires gattserverdisconnected, and a reconnect starts clean', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: ['battery_service'] });
  await d.gatt.connect();
  const c = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  // the read goes out and is never answered: the link ends first
  t.command = ((orig) => (text) => text.startsWith('read') ? (t.sent.push(text), Promise.resolve()) : orig(text))(t.command);
  const read = c.readValue();
  let fired = 0;
  d.addEventListener('gattserverdisconnected', () => fired++);
  t.emit('disconnected');
  await assert.rejects(read, { name: 'NetworkError' });
  assert.equal(fired, 1);
  assert.equal(d.gatt.connected, false);
  await assert.rejects(c.readValue(), { name: 'NetworkError' });
  await d.gatt.connect();
  assert.equal(d.gatt.connected, true);
  await assert.rejects(c.readValue(), { name: 'InvalidStateError' }, 'an object of the ended link');
  const again = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  assert.notEqual(again, c);
  assert.equal(t.sent.filter((s) => s === 'connect').length, 2);
});

test('gatt.disconnect() while connecting aborts and ends the link once it comes up', async () => {
  const t = peer({ answers: false });
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true });
  const connecting = d.gatt.connect();
  await new Promise((r) => setTimeout(r, 0));
  let fired = 0;
  d.ongattserverdisconnected = () => fired++;
  d.gatt.disconnect();
  await assert.rejects(connecting, { name: 'AbortError' });
  assert.equal(t.sent.filter((c) => c === 'disconnect').length, 0, 'nothing to end yet');
  t.emit('connected handle=0x0001 guest=peripheral');
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(t.sent.at(-1), 'disconnect');
  assert.equal(fired, 0, 'it never connected');
});

test('writes take 1 to 20 bytes (ATT MTU 23), and objects of an earlier connection are stale', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  const [c] = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristics();
  await c.writeValue(new Uint8Array(20).fill(0xab));
  assert.equal(t.sent.at(-1), 'write 0x3 ' + 'ab'.repeat(20));
  await assert.rejects(c.writeValue(new Uint8Array(21)), { name: 'NotSupportedError' });
  await assert.rejects(c.writeValue(new Uint8Array(0)), { name: 'NotSupportedError' });
  d.gatt.disconnect();
  assert.equal(t.sent.at(-1), 'disconnect');
  await d.gatt.connect();
  await assert.rejects(c.readValue(), { name: 'InvalidStateError' });
  const again = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  assert.notEqual(again, c);
  assert.equal((await again.readValue()).getUint8(0), 0x57);
});

test('overlapping connect() calls share one connection; discovery, disconnect and reconnect follow', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  const servers = await within(Promise.all([d.gatt.connect(), d.gatt.connect(), d.gatt.connect()]));
  assert(servers.every((s) => s === d.gatt));
  assert.equal(t.sent.filter((c) => c === 'connect').length, 1, 'one connect for the peer');
  assert.equal(await within(d.gatt.connect()), d.gatt, 'connected: at once');
  const c = await within((await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19));
  assert.equal((await within(c.readValue())).getUint8(0), 0x57);
  let fired = 0;
  d.ongattserverdisconnected = () => fired++;
  d.gatt.disconnect();
  await tick();
  assert.equal(fired, 1);
  await within(Promise.all([d.gatt.connect(), d.gatt.connect()]));
  assert.equal(t.sent.filter((c) => c === 'connect').length, 2);
  const again = await within((await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19));
  assert.equal((await within(again.readValue())).getUint8(0), 0x57);
});

test('gatt.disconnect() aborts every overlapping connect(), and a refused connect fails them all', async () => {
  const t = peer({ answers: false });
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true });
  const both = [d.gatt.connect(), d.gatt.connect()];
  await tick();
  d.gatt.disconnect();
  for (const p of both) await assert.rejects(within(p), { name: 'AbortError' });
  // the guest connects the cancelled attempt later: the adapter ends that link
  t.emit('connected handle=0x0001 guest=peripheral');
  await tick();
  assert.equal(t.sent.at(-1), 'disconnect');
  const refusing = peer();
  refusing.command = (text) => { refusing.sent.push(text); return Promise.reject(new Error('refused')); };
  const bt2 = await ready(refusing);
  const d2 = await bt2.requestDevice({ acceptAllDevices: true });
  for (const p of [d2.gatt.connect(), d2.gatt.connect()]) await assert.rejects(within(p), { name: 'NetworkError' });
  assert.equal(refusing.sent.filter((c) => c === 'connect').length, 1);
  assert.equal(d2.gatt.connected, false);
});

test('a result that comes late does not settle a newer operation', async () => {
  // the first read's command is refused only after the link it went out on has ended
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  const c = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  const orig = t.command;
  let refuse;
  t.command = (text) => text.startsWith('read') && !refuse ? (t.sent.push(text), new Promise((_, rej) => { refuse = () => rej(new Error('no link')); })) : orig(text);
  const first = c.readValue();
  await tick();
  t.emit('disconnected');
  await assert.rejects(within(first), { name: 'NetworkError' });
  await d.gatt.connect();
  const again = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  t.command = (text) => text.startsWith('read') ? (t.sent.push(text), Promise.resolve()) : orig(text);
  const second = again.readValue();
  await tick();
  refuse();
  await tick();
  t.emit('read handle=0x0003 value=58 text="X"');
  assert.equal((await within(second)).getUint8(0), 0x58, 'the refusal of the first read is not the second one\'s');

  // gatt.disconnect() with a read in flight, then connect(): the read's late ATT error, and an
  // unsolicited response, come while the connect waits and answer nothing
  const u = peer();
  const bt2 = await ready(u);
  const d2 = await bt2.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d2.gatt.connect();
  const c2 = await (await d2.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  const uorig = u.command;
  u.command = (text) => text.startsWith('read') || text === 'connect' ? (u.sent.push(text), Promise.resolve()) : uorig(text);
  const read = c2.readValue();
  await tick();
  d2.gatt.disconnect();
  await assert.rejects(within(read), { name: 'NetworkError' });
  const connecting = d2.gatt.connect();
  await tick();
  u.emit('ATT error request=0x0a handle=0x0003 error=0x0e');
  u.emit('unsolicited ATT 0b57');
  await tick();
  u.emit('connected handle=0x0001 guest=peripheral');
  assert.equal(await within(connecting), d2.gatt);
  assert.equal(d2.gatt.connected, true);
});

test('a discovery the peer gives up on fails instead of waiting forever', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  const orig = t.command;
  t.command = (text) => text === 'discover' ? (t.sent.push(text), t.emit('invalid non-progressing ATT discovery handles'), Promise.resolve()) : orig(text);
  await assert.rejects(within(d.gatt.getPrimaryService(0x180f)), { name: 'NetworkError' });
  t.command = orig;
  assert.equal((await within(d.gatt.getPrimaryServices())).length, 1, 'a later discovery runs');
});

test('overlapping startNotifications and stopNotifications end as the last call asked', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  const c = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  let events = 0;
  c.oncharacteristicvaluechanged = () => events++;
  const cccd = () => t.sent.filter((s) => s.startsWith('write 0x4 '));
  await within(Promise.all([c.startNotifications(), c.stopNotifications()]));
  assert.deepEqual(cccd(), ['write 0x4 0100', 'write 0x4 0000'], 'the stop writes 0000 after the start');
  t.emit('notification handle=0x0003 value=2a text="*"');
  await tick();
  assert.equal(events, 0, 'off');
  await within(Promise.all([c.startNotifications(), c.startNotifications()]));
  assert.equal(cccd().length, 3, 'one CCCD write for two starts');
  await within(Promise.all([c.stopNotifications(), c.startNotifications()]));
  assert.deepEqual(cccd().slice(-2), ['write 0x4 0000', 'write 0x4 0100']);
  t.emit('notification handle=0x0003 value=2a text="*"');
  await tick();
  assert.equal(events, 1, 'on');
  // a start whose CCCD write fails leaves them off, and the next call still runs
  const orig = t.command;
  t.command = (text) => text.startsWith('write 0x4') ? (t.sent.push(text), t.emit('ATT error request=0x12 handle=0x0004 error=0x03'), Promise.resolve()) : orig(text);
  await within(c.stopNotifications()).catch(() => {});
  t.command = orig;
  await within(c.stopNotifications());
  t.emit('notification handle=0x0003 value=2a text="*"');
  await tick();
  assert.equal(events, 1, 'off after the failed write');
});

test('forget(): the link ends, getDevices() is empty, and the forgotten device cannot act on a new link', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  let fired = 0;
  d.ongattserverdisconnected = () => fired++;
  await d.forget();
  await tick();
  assert.equal(fired, 1);
  assert.equal(d.gatt.connected, false);
  assert.deepEqual(await bt.getDevices(), []);
  await assert.rejects(within(d.gatt.connect()), { name: 'NetworkError' });
  const d2 = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  assert.notEqual(d2, d, 'a new device object');
  await d2.gatt.connect();
  const sent = t.sent.length;
  d.gatt.disconnect();
  assert.equal(t.sent.length, sent, 'the forgotten device does not end the new link');
  assert.equal(d.gatt.connected, false);
  assert.equal(d2.gatt.connected, true);
  await assert.rejects(within(d.gatt.getPrimaryService(0x180f)), { name: 'NetworkError' });
  await d.forget();
  assert.equal(d2.gatt.connected, true, 'forgetting it again changes nothing');
  assert.equal((await within((await (await d2.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19)).readValue())).getUint8(0), 0x57);
});

test('a guest that stops (the transport closes) settles everything and refuses what follows', async () => {
  const t = peer();
  const bt = await ready(t);
  const d = await bt.requestDevice({ acceptAllDevices: true, optionalServices: [0x180f] });
  await d.gatt.connect();
  const c = await (await d.gatt.getPrimaryService(0x180f)).getCharacteristic(0x2a19);
  const orig = t.command;
  t.command = (text) => text.startsWith('read') ? (t.sent.push(text), Promise.resolve()) : orig(text);
  const read = c.readValue(), queued = c.readValue();
  const chooser = bt.requestDevice({ filters: [{ name: 'another' }] });
  let fired = 0;
  d.ongattserverdisconnected = () => fired++;
  await tick();
  t.close('the emulator stopped (code 1)');
  for (const p of [read, queued]) await assert.rejects(within(p), { name: 'NetworkError', message: /the emulator stopped/ });
  await assert.rejects(within(chooser), { name: 'NotFoundError' }, 'an open chooser closes at once');
  assert.equal(fired, 1);
  assert.equal(d.gatt.connected, false);
  assert.equal(await bt.getAvailability(), false);
  await assert.rejects(within(d.gatt.connect()), { name: 'NetworkError' });
  await assert.rejects(within(bt.requestDevice({ acceptAllDevices: true })), { name: 'NotFoundError' });
  // connecting when it stops
  const u = peer({ answers: false });
  const bt2 = await ready(u);
  const d2 = await bt2.requestDevice({ acceptAllDevices: true });
  const connecting = d2.gatt.connect();
  await tick();
  u.close('the emulator was stopped');
  await assert.rejects(within(connecting), { name: 'NetworkError' });
});

// ---- web/webble/demo.mjs
const LAUNCHER = 'https://mikroverk.github.io/esp32sim/webble/?fw=s3-ble-candle';
const CANDLE = 'https://mikroverk.github.io/esp32sim/webble/demos/playbulb-candle/index.html';

test('?demo= names a demo the site ships; any other value, a path or URL included, is refused', () => {
  assert.deepEqual(Object.keys(DEMOS), ['playbulb-candle']);
  assert.equal(demoPage(null, LAUNCHER).href, CANDLE, 'the default');
  assert.equal(demoPage('playbulb-candle', LAUNCHER).href, CANDLE);
  // each as the launcher reads it: URLSearchParams decodes the query once
  const queries = [
    'no-such-demo', 'PLAYBULB-CANDLE', 'playbulb-candle%20', 'playbulb-candle/', 'demos/playbulb-candle/',
    'demos/playbulb-candle/index.html', '/esp32sim/webble/demos/playbulb-candle/index.html',
    '..', '../webble/demos/playbulb-candle/', 'playbulb-candle/../../wasm/', '%2e%2e%2fwasm%2f',
    '..%2F..%2Fother-project%2F', '%252e%252e%252f', '.%2Fplaybulb-candle',
    'https://example.com/', 'https%3A%2F%2Fexample.com%2Fdemo.html', '//example.com/', '%2F%2Fexample.com%2F',
    'https://mikroverk.github.io/other-project/', 'javascript:alert(1)', 'data:text/html,<p>',
    '__proto__', 'constructor', 'toString', 'hasOwnProperty',
  ];
  for (const query of queries) {
    const name = new URLSearchParams('demo=' + query).get('demo');
    assert.throws(() => demoPage(name, LAUNCHER), /^Error: \?demo= names no demo of this site \(playbulb-candle\)/, query);
  }
});

test('the demo page is fetched without following a redirect, and must answer from its own URL', async () => {
  const page = demoPage(null, LAUNCHER);
  const calls = [];
  const answer = (r) => async (url, init) => { calls.push([url, init]); if (r instanceof Error) throw r; return { ok: true, status: 200, url: page.href, redirected: false, text: async () => '<html>', ...r }; };
  assert.equal(await fetchDemo(page, answer({})), '<html>');
  assert.deepEqual(calls[0], [CANDLE, { redirect: 'error' }]);
  // a redirect: fetch with redirect: 'error' fails with a TypeError
  await assert.rejects(fetchDemo(page, answer(new TypeError('Failed to fetch'))), /did not load \(it redirected, which is refused/);
  // a fetch that followed one anyway, or an answer from another URL
  await assert.rejects(fetchDemo(page, answer({ redirected: true, url: 'https://mikroverk.github.io/other-project/' })), /answered from another URL \(https:\/\/mikroverk\.github\.io\/other-project\/\)/);
  await assert.rejects(fetchDemo(page, answer({ url: 'https://example.com/index.html' })), /answered from another URL/);
  await assert.rejects(fetchDemo(page, answer({ ok: false, status: 404 })), /HTTP 404 — fetch it: tools\/fetch-webble-demo\.sh$/);
  await assert.rejects(fetchDemo(page, answer({ ok: false, status: 500 })), /HTTP 500$/);
});

test('the frame gets the policy, a <base> and the install line first in the demo\'s <head>', () => {
  const page = new URL(CANDLE);
  const tags = `<meta http-equiv="Content-Security-Policy" content="${POLICY}"><base href="${CANDLE}"><script>parent.esp32simWebBle.install(window)</script>`;
  assert.equal(framed('<!doctype html><html><head lang="en"><title>t</title></head></html>', page), `<!doctype html><html><head lang="en">${tags}<title>t</title></head></html>`);
  assert.equal(framed('<p>no head</p>', page), tags + '<p>no head</p>');
  assert.equal(POLICY, "default-src 'self' 'unsafe-inline'; img-src 'self' data:");
});

test('in the frame: no service worker is registered, and what the policy refuses is recorded', async () => {
  const listeners = {};
  const registered = [];
  const win = {
    document: { addEventListener: (type, f) => { listeners[type] = f; } },
    navigator: { serviceWorker: { register: (url) => { registered.push(url); return Promise.resolve({}); } } },
  };
  const record = { blocked: [], serviceWorker: [] };
  contain(win, record);
  let settled = false;
  win.navigator.serviceWorker.register('sw.js').then(() => { settled = true; }, () => { settled = true; });
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(settled, false, 'the registration never settles');
  assert.deepEqual(registered, [], 'the browser\'s register is never called');
  assert.deepEqual(record.serviceWorker, ['sw.js']);
  listeners.securitypolicyviolation({ blockedURI: 'https://fonts.googleapis.com/icon?family=Material+Icons' });
  assert.deepEqual(record.blocked, ['https://fonts.googleapis.com/icon?family=Material+Icons']);
  // a frame without service workers (not a secure context) is left as it is
  contain({ document: { addEventListener() {} }, navigator: {} }, record);
});
