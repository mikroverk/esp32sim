// web/webble/bluetooth.mjs against a scripted virtual peer: the edges the demo in
// tools/webble-browser-test.mjs does not reach. node --test tools/webble-adapter.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import { createBluetooth, BluetoothUUID } from '../web/webble/bluetooth.mjs';

// The peer's lines for a guest with one service (0x180f; 0x2a19 read, write, notify; its CCCD 4),
// advertising flags, the service and manufacturer 0x0102's data aa bb.
const ADV = 'advertising service=180f name="esp32sim" data=02010603030f1805ff0201aabb';
function peer({ answers = true } = {}) {
  const listeners = [], sent = [];
  const emit = (l) => queueMicrotask(() => { for (const f of listeners) f('t=1.000000s ' + l); });
  let connected = false;
  const transport = {
    sent,
    emit,
    onLine: (f) => listeners.push(f),
    command(text) {
      sent.push(text);
      const [op, h] = text.split(' ');
      if (op === 'disconnect') { if (!connected) return Promise.reject(new Error('disconnect requires a connection')); connected = false; emit('disconnected'); return Promise.resolve(); }
      if (!answers) return Promise.resolve();
      if (op === 'connect') { connected = true; emit('connected handle=0x0001 guest=peripheral'); }
      if (op === 'discover') for (const l of ['service start=0x0001 end=0xffff uuid=180f', 'characteristic declaration=0x0002 handle=0x0003 properties=0x1a uuid=2a19',
        'attribute handle=0x0001 uuid=2800', 'attribute handle=0x0002 uuid=2803', 'attribute handle=0x0003 uuid=2a19', 'attribute handle=0x0004 uuid=2902', 'discovery complete']) emit(l);
      if (op === 'read') emit(h === '0x3' ? 'read handle=0x0003 value=57 text="W"' : `ATT error request=0x0a handle=${h} error=0x02`);
      if (op === 'write') emit(`write complete handle=0x${parseInt(h, 16).toString(16).padStart(4, '0')}`);
      return Promise.resolve();
    },
  };
  return transport;
}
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
  await assert.rejects(bt.requestDevice({ acceptAllDevices: true, filters: [{ name: 'x' }] }), TypeError);
  await assert.rejects(bt.requestDevice({ filters: [{ name: 'other' }] }), { name: 'NotFoundError' });
  await assert.rejects(bt.requestDevice({ filters: [{ services: ['battery_service'] }], exclusionFilters: [{ namePrefix: 'esp' }] }), { name: 'NotFoundError' });
  // manufacturer data 0x0102 = aa bb, from the advertising data
  await assert.rejects(bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, dataPrefix: new Uint8Array([0xaa, 0xbc]) }] }] }), { name: 'NotFoundError' });
  const d = await bt.requestDevice({ filters: [{ manufacturerData: [{ companyIdentifier: 0x0102, dataPrefix: new Uint8Array([0xaa, 0xbc]), mask: new Uint8Array([0xff, 0xf0]) }] }], optionalServices: [0x180f] });
  assert.equal(d.name, 'esp32sim');
  assert.equal(await bt.requestDevice({ filters: [{ namePrefix: 'esp', services: [0x180f] }] }), d, 'the same device again');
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
