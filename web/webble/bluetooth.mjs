// A `navigator.bluetooth` for the page, over the emulator's virtual BLE peer (docs/wasm.md,
// "Virtual BLE controller and its peer"): the guest is the peripheral, the page the central.
// The transport gives the peer one command at a time and hands over its `[ble]` lines:
//   { command(text) -> Promise (rejects when the peer refuses), onLine(fn(line)), onClose?(fn(reason)) }
// `onClose` tells of a guest that stopped: the link is lost and nothing will answer again.
// Every GATT operation becomes one peer command (`connect`, `discover`, `read H`, `write H HEX`,
// `write-cmd H HEX`, `disconnect`) and resolves on the line that answers it. Commands go one at a
// time, so a line always answers the operation in flight. What the model leaves out (pairing, long
// reads and writes past ATT MTU 23, included services, advertisement watching) is refused or
// documented in docs/web-bluetooth.md.

// ---- UUIDs: BluetoothUUID with the GATT names Web Bluetooth's registry gives them
const SERVICES = {
  generic_access: 0x1800, generic_attribute: 0x1801, immediate_alert: 0x1802, link_loss: 0x1803, tx_power: 0x1804,
  current_time: 0x1805, reference_time_update: 0x1806, next_dst_change: 0x1807, glucose: 0x1808, health_thermometer: 0x1809,
  device_information: 0x180a, heart_rate: 0x180d, phone_alert_status: 0x180e, battery_service: 0x180f, blood_pressure: 0x1810,
  alert_notification: 0x1811, human_interface_device: 0x1812, scan_parameters: 0x1813, running_speed_and_cadence: 0x1814,
  automation_io: 0x1815, cycling_speed_and_cadence: 0x1816, cycling_power: 0x1818, location_and_navigation: 0x1819,
  environmental_sensing: 0x181a, body_composition: 0x181b, user_data: 0x181c, weight_scale: 0x181d, bond_management: 0x181e,
  continuous_glucose_monitoring: 0x181f, internet_protocol_support: 0x1820, indoor_positioning: 0x1821, pulse_oximeter: 0x1822,
  fitness_machine: 0x1826,
};
const CHARACTERISTICS = {
  'gap.device_name': 0x2a00, 'gap.appearance': 0x2a01, 'gap.peripheral_privacy_flag': 0x2a02, 'gap.reconnection_address': 0x2a03,
  'gap.peripheral_preferred_connection_parameters': 0x2a04, 'gatt.service_changed': 0x2a05, alert_level: 0x2a06, tx_power_level: 0x2a07,
  local_time_information: 0x2a0f, glucose_measurement: 0x2a18, battery_level: 0x2a19, temperature_measurement: 0x2a1c,
  temperature_type: 0x2a1d, intermediate_temperature: 0x2a1e, measurement_interval: 0x2a21, boot_keyboard_input_report: 0x2a22,
  system_id: 0x2a23, model_number_string: 0x2a24, serial_number_string: 0x2a25, firmware_revision_string: 0x2a26,
  hardware_revision_string: 0x2a27, software_revision_string: 0x2a28, manufacturer_name_string: 0x2a29, current_time: 0x2a2b,
  boot_keyboard_output_report: 0x2a32, boot_mouse_input_report: 0x2a33, blood_pressure_measurement: 0x2a35,
  heart_rate_measurement: 0x2a37, body_sensor_location: 0x2a38, heart_rate_control_point: 0x2a39, hid_information: 0x2a4a,
  report_map: 0x2a4b, hid_control_point: 0x2a4c, report: 0x2a4d, protocol_mode: 0x2a4e, blood_pressure_feature: 0x2a49,
  pnp_id: 0x2a50, rsc_measurement: 0x2a53, rsc_feature: 0x2a54, sc_control_point: 0x2a55, csc_measurement: 0x2a5b,
  csc_feature: 0x2a5c, sensor_location: 0x2a5d, cycling_power_measurement: 0x2a63, cycling_power_feature: 0x2a65,
  pressure: 0x2a6d, temperature: 0x2a6e, humidity: 0x2a6f, weight_measurement: 0x2a9d, weight_scale_feature: 0x2a9e,
  'gap.central_address_resolution_support': 0x2aa6,
};
const DESCRIPTORS = {
  'gatt.characteristic_extended_properties': 0x2900, 'gatt.characteristic_user_description': 0x2901,
  'gatt.client_characteristic_configuration': 0x2902, 'gatt.server_characteristic_configuration': 0x2903,
  'gatt.characteristic_presentation_format': 0x2904, 'gatt.characteristic_aggregate_format': 0x2905, valid_range: 0x2906,
  external_report_reference: 0x2907, report_reference: 0x2908, number_of_digitals: 0x2909, value_trigger_setting: 0x290a,
  es_configuration: 0x290b, es_measurement: 0x290c, es_trigger_setting: 0x290d, time_trigger_setting: 0x290e,
};
const CCCD = 0x2902;
const canonicalUUID = (alias) => (alias >>> 0).toString(16).padStart(8, '0') + '-0000-1000-8000-00805f9b34fb';
const resolver = (table, kind) => (name) => {
  if (typeof name === 'number') return canonicalUUID(name);
  if (typeof name === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(name)) return name;
  if (Object.hasOwn(table, name)) return canonicalUUID(table[name]);
  throw new TypeError(`Failed to execute 'get${kind}' on 'BluetoothUUID': Invalid ${kind} name: '${name}'. It must be a valid UUID alias (e.g. 0x1234), UUID (lowercase hex characters e.g. '00001234-0000-1000-8000-00805f9b34fb'), or recognized standard name.`);
};
export const BluetoothUUID = Object.freeze({
  getService: resolver(SERVICES, 'Service'), getCharacteristic: resolver(CHARACTERISTICS, 'Characteristic'),
  getDescriptor: resolver(DESCRIPTORS, 'Descriptor'), canonicalUUID,
});
// A UUID as the peer prints it: four hex digits for a 16-bit one, dashed for a 128-bit one.
const fromPeer = (text) => text.length === 4 ? canonicalUUID(parseInt(text, 16)) : text.toLowerCase();

// ---- the peer's lines
const hexBytes = (hex) => Uint8Array.from(hex.match(/../g) || [], (h) => parseInt(h, 16));
const toHex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
const field = (line, key) => { const m = new RegExp(`(?:^| )${key}=(\\S*)`).exec(line); return m ? m[1] : undefined; };
const handleOf = (line, key = 'handle') => parseInt(field(line, key), 16);
// AD structures (Bluetooth Core Supplement Part A): a manufacturer's and services' data for filters.
function advertisingData(bytes) {
  const out = { manufacturer: new Map(), serviceData: new Map(), services: [], name: undefined };
  for (let i = 0; i < bytes.length;) {
    const len = bytes[i]; if (!len || i + 1 + len > bytes.length) break;
    const type = bytes[i + 1], v = bytes.subarray(i + 2, i + 1 + len); i += 1 + len;
    const le = (b) => Array.from(b).reverse().map((x) => x.toString(16).padStart(2, '0')).join('');
    const uuid = (b) => b.length === 16 ? le(b).replace(/^(.{8})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4-') : canonicalUUID(parseInt(le(b), 16));
    if (type === 0x08 || type === 0x09) out.name = new TextDecoder().decode(v);
    else if (type >= 2 && type <= 7) { const n = type <= 3 ? 2 : type <= 5 ? 4 : 16; for (let j = 0; j + n <= v.length; j += n) out.services.push(uuid(v.subarray(j, j + n))); }
    else if (type === 0xff && v.length >= 2) out.manufacturer.set(v[0] | v[1] << 8, v.slice(2));
    else if ((type === 0x16 || type === 0x20 || type === 0x21) && v.length >= (type === 0x16 ? 2 : type === 0x20 ? 4 : 16)) {
      const n = type === 0x16 ? 2 : type === 0x20 ? 4 : 16; out.serviceData.set(uuid(v.subarray(0, n)), v.slice(n));
    }
  }
  return out;
}
// `advertising name="..." service=... data=HEX`: the guest's advertising data and scan response fields.
function parseAdvertising(line) {
  const data = advertisingData(hexBytes(field(line, 'data') || ''));
  const quoted = /(?:^| )name=("(?:[^"\\]|\\.)*")/.exec(line);
  let name = data.name;
  if (quoted) { try { name = JSON.parse(quoted[1].replace(/\\u\{([0-9a-f]+)\}/gi, (_, h) => String.fromCodePoint(parseInt(h, 16)))); } catch { /* keep the AD name */ } }
  const services = new Set([...data.services, ...[...line.matchAll(/(?:^| )service=(\S+)/g)].map((m) => fromPeer(m[1]))]);
  return { name, services, manufacturer: data.manufacturer, serviceData: data.serviceData };
}

// ---- options of requestDevice (Web Bluetooth, "requestDevice" and "BluetoothLEScanFilterInit")
const bytesOf = (source, what) => {
  if (ArrayBuffer.isView(source)) return new Uint8Array(source.buffer, source.byteOffset, source.byteLength).slice();
  if (Object.prototype.toString.call(source) === '[object ArrayBuffer]') return new Uint8Array(source).slice();
  throw new TypeError(`${what} is not a BufferSource`);
};
function canonicalFilter(f) {
  const out = {};
  if (f.services !== undefined) { if (!f.services.length) throw new TypeError("'services', if present, must contain at least one service."); out.services = f.services.map(BluetoothUUID.getService); }
  if (f.name !== undefined) { if (new TextEncoder().encode(f.name).length > 248) throw new TypeError('A device name can\'t be longer than 248 bytes.'); out.name = f.name; }
  if (f.namePrefix !== undefined) {
    if (!f.namePrefix.length) throw new TypeError("'namePrefix', if present, must be non-empty.");
    if (new TextEncoder().encode(f.namePrefix).length > 248) throw new TypeError('A device name can\'t be longer than 248 bytes.');
    out.namePrefix = f.namePrefix;
  }
  // "canonicalizing a data filter": a dataPrefix, if present, has bytes; a mask is as long as it
  const data = (list, member, key) => {
    if (!list.length) throw new TypeError(`'${member}', if present, must be non-empty to filter devices.`);
    return list.map((d) => {
      const k = key(d);
      const prefix = d.dataPrefix === undefined ? new Uint8Array() : bytesOf(d.dataPrefix, 'dataPrefix');
      if (d.dataPrefix !== undefined && !prefix.length) throw new TypeError("'dataPrefix', if present, must be non-empty.");
      const mask = d.mask === undefined ? new Uint8Array(prefix.length).fill(0xff) : bytesOf(d.mask, 'mask');
      if (mask.length !== prefix.length) throw new TypeError("'mask' size must be equal to 'dataPrefix' size.");
      return { key: k, prefix, mask };
    });
  };
  if (f.manufacturerData !== undefined) {
    out.manufacturerData = data(f.manufacturerData, 'manufacturerData', (d) => {
      const id = d.companyIdentifier;
      if (!Number.isInteger(id) || id < 0 || id > 0xffff) throw new TypeError("'companyIdentifier' must be an unsigned short.");
      return id;
    });
    if (new Set(out.manufacturerData.map((d) => d.key)).size !== out.manufacturerData.length) throw new TypeError("'companyIdentifier' must be unique in 'manufacturerData'.");
  }
  if (f.serviceData !== undefined) out.serviceData = data(f.serviceData, 'serviceData', (d) => BluetoothUUID.getService(d.service));
  if (!Object.keys(out).length) throw new TypeError('A filter must restrict the devices in some way.');
  return out;
}
const prefixMatches = (value, { prefix, mask }) => value !== undefined && value.length >= prefix.length && prefix.every((b, i) => (value[i] & mask[i]) === (b & mask[i]));
const matches = (f, adv) => (!f.services || f.services.every((s) => adv.services.has(s)))
  && (f.name === undefined || adv.name === f.name)
  && (f.namePrefix === undefined || (adv.name || '').startsWith(f.namePrefix))
  && (!f.manufacturerData || f.manufacturerData.every((d) => prefixMatches(adv.manufacturer.get(d.key), d)))
  && (!f.serviceData || f.serviceData.every((d) => prefixMatches(adv.serviceData.get(d.key), d)));

// Chrome's GATT blocklist entry that matters here: no page writes a client configuration descriptor
// itself; startNotifications and stopNotifications do.
const ERRORS = { 0x05: 'SecurityError', 0x08: 'SecurityError', 0x0c: 'SecurityError', 0x0f: 'SecurityError', 0x0d: 'InvalidModificationError', 0x02: 'NotSupportedError', 0x03: 'NotSupportedError', 0x06: 'NotSupportedError' };
const DISCONNECTED = 'GATT Server is disconnected. Cannot perform GATT operations. (Re)connect first with `device.gatt.connect`.';

/**
 * A Web Bluetooth `Bluetooth` object over the transport. `options.realm` (default globalThis) is the
 * window whose DataView and DOMException the values and errors are made in — the demo's frame, when
 * the adapter lives in its parent. `options.chooserTimeoutMs` (default 30000) is how long
 * requestDevice waits for a matching advertisement before rejecting as a dismissed chooser would.
 */
export function createBluetooth(transport, options = {}) {
  const realm = options.realm || globalThis;
  const chooserTimeoutMs = options.chooserTimeoutMs ?? 30000;
  const log = options.log || (() => {});
  const fail = (name, message) => new realm.DOMException(message, name);
  const view = (bytes) => new realm.DataView(realm.Uint8Array.from(bytes).buffer);

  let adv = null;                       // the guest's last advertisement
  const advWaiters = new Set();
  let link = 'disconnected';            // disconnected | connecting | connected
  let generation = 0;                   // one per connection: a GATT object from an earlier one is stale
  let db = null, dbPromise = null;      // the discovered attributes of this connection
  let connecting = null;                // the connect() every overlapping call shares
  let device = null;                    // the device requestDevice hands out; null once forgotten
  let closed = null;                    // why the transport closed (the guest stopped)
  const queue = [];                     // operations not yet sent
  let inflight = null;                  // { kind, handle, resolve, reject, cancelled }
  const aborted = () => fail('AbortError', 'Connection is aborted. Device disconnected before connection was established.');

  // ---- one command at a time
  function pump() {
    if (inflight || !queue.length) return;
    const op = inflight = queue.shift();
    transport.command(op.command).then(() => {
      // a write command is answered by its own log line, which may already be here
    }, (err) => {
      // a refusal answers this operation only: one a link end or gatt.disconnect() already settled
      // leaves the operation after it alone
      if (inflight !== op) return;
      inflight = null;
      if (!op.cancelled) op.reject(fail('NetworkError', `the emulator refused "${op.command}": ${err && err.message || err}`));
      pump();
    });
  }
  function run(kind, command, handle) {
    if (closed) return Promise.reject(fail('NetworkError', `${closed}: ${DISCONNECTED}`));
    return new Promise((resolve, reject) => { queue.push({ kind, command, handle, resolve, reject, discovery: kind === 'discover' ? { services: [], characteristics: [], attributes: [] } : null }); pump(); });
  }
  function settle(ok, value) {
    const op = inflight; inflight = null;
    if (!op.cancelled) (ok ? op.resolve : op.reject)(value);
    // gatt.disconnect() while connecting: the link the peer just made ends at once
    else if (op.kind === 'connect' && ok) transport.command('disconnect').catch(() => {});
    pump();
  }
  // The peer's `disconnect` ends the link at once and drops what it had queued or in flight for it.
  const hangUp = () => transport.command('disconnect').catch(() => { /* the link is already down */ });
  // The link is gone without gatt.disconnect(): the guest ended it, or the guest stopped.
  function linkLost(error) {
    const wasConnected = link === 'connected';
    link = 'disconnected'; generation++; objects.clear(); db = null; dbPromise = null; connecting = null;
    for (const queued of queue.splice(0)) queued.reject(error);
    const op = inflight;
    if (op) { inflight = null; if (!op.cancelled) op.reject(error); }
    if (wasConnected) device?._disconnected();
  }
  transport.onClose?.((reason) => {
    closed = String(reason || 'the emulator stopped');
    linkLost(fail('NetworkError', `${closed}: ${DISCONNECTED}`));
    for (const w of advWaiters) w();     // an open chooser has nothing left to wait for
  });
  // The ATT requests whose error answers an operation in flight (Core 5.4 Vol 3 Part F 3.4.1.1).
  const REQUESTS = { read: [0x0a], write: [0x12], discover: [0x10, 0x08, 0x04] };

  transport.onLine((raw) => {
    const line = raw.replace(/^t=\S+\s+/, '');
    log(line);
    const op = inflight;
    if (line.startsWith('advertising ')) { adv = parseAdvertising(line); for (const w of advWaiters) w(); return; }
    if (line.startsWith('connected ')) {
      if (op && op.kind === 'connect') settle(true);
      return;
    }
    if (line === 'disconnected') {
      // gatt.disconnect() has already done what follows; otherwise the guest ended the link (or reset)
      if (link !== 'connected') return;
      linkLost(fail('NetworkError', DISCONNECTED));
      return;
    }
    if (line.startsWith('notification ')) { device && device._notify(handleOf(line), hexBytes(field(line, 'value'))); return; }
    if (line.startsWith('dropped=')) { console.warn('[webble] the emulator dropped BLE lines:', line); return; }
    // Only a request's own answer settles it: a line left over from a link gatt.disconnect() ended
    // (it can come while the next connect() waits) answers nothing.
    if (!op || !REQUESTS[op.kind] && op.kind !== 'write-cmd') return;
    const d = op.discovery;
    if (d && line.startsWith('service ')) d.services.push({ start: handleOf(line, 'start'), end: handleOf(line, 'end'), uuid: fromPeer(field(line, 'uuid')) });
    else if (d && line.startsWith('characteristic ')) d.characteristics.push({ declaration: handleOf(line, 'declaration'), handle: handleOf(line), properties: parseInt(field(line, 'properties'), 16), uuid: fromPeer(field(line, 'uuid')) });
    else if (d && line.startsWith('attribute ')) d.attributes.push({ handle: handleOf(line), uuid: fromPeer(field(line, 'uuid')) });
    else if (d && line === 'discovery complete') settle(true, d);
    else if (op.kind === 'read' && line.startsWith('read ') && handleOf(line) === op.handle) settle(true, hexBytes(field(line, 'value')));
    else if (op.kind === 'write' && line.startsWith('write complete ') && handleOf(line) === op.handle) settle(true);
    else if (op.kind === 'write-cmd' && line.startsWith('write command ') && handleOf(line) === op.handle) settle(true);
    else if (line.startsWith('ATT error ')) {
      const request = parseInt(field(line, 'request'), 16), code = parseInt(field(line, 'error'), 16);
      if (!REQUESTS[op.kind]?.includes(request)) return;
      settle(false, fail(ERRORS[code] || 'NotSupportedError', `GATT Error: 0x${code.toString(16).padStart(2, '0')}.`));
    } else if (REQUESTS[op.kind] && /^(?:invalid|unexpected|empty)\b.*\bATT\b/.test(line)) settle(false, fail('NetworkError', `GATT operation failed: ${line}`));
  });

  // ---- the attribute database of one connection, from `discover`
  function database(d) {
    const services = d.services.map((s) => ({ ...s, characteristics: [] }));
    const declarations = d.attributes.filter((a) => a.uuid === canonicalUUID(0x2803)).map((a) => a.handle);
    for (const c of d.characteristics) {
      const s = services.find((x) => c.handle >= x.start && c.handle <= x.end); if (!s) continue;
      const next = Math.min(s.end, ...declarations.filter((h) => h > c.handle).map((h) => h - 1), ...services.filter((x) => x.start > c.handle).map((x) => x.start - 1));
      const descriptors = d.attributes.filter((a) => a.handle > c.handle && a.handle <= next && !/^0000280[0-3]-/.test(a.uuid));
      s.characteristics.push({ ...c, descriptors });
    }
    return services;
  }
  async function discovered() {
    if (link !== 'connected') throw fail('NetworkError', DISCONNECTED);
    if (db) return db;
    const gen = generation;
    dbPromise ||= run('discover', 'discover').then((d) => { const found = database(d); if (gen === generation) db = found; return found; });
    try { return await dbPromise; } catch (e) { dbPromise = null; throw e; }
  }

  // ---- GATT objects: one per attribute and connection, as Chrome hands out the same object again
  const objects = new Map();
  const cached = (key, make) => { if (!objects.has(key)) objects.set(key, make()); return objects.get(key); };
  const live = (gen) => { if (link !== 'connected') throw fail('NetworkError', DISCONNECTED); if (gen !== generation) throw fail('InvalidStateError', 'GATT Service no longer exists.'); };
  function handler(target, name) {
    let current = null;
    Object.defineProperty(target, 'on' + name, { get: () => current, set: (f) => {
      if (current) target.removeEventListener(name, current);
      current = typeof f === 'function' ? f : null;
      if (current) target.addEventListener(name, current);
    } });
  }
  const select = (list, uuid, kind, single) => {
    const found = uuid === undefined ? list : list.filter((x) => x.uuid === uuid);
    if (!found.length) throw fail('NotFoundError', `No ${kind} matching UUID ${uuid} found in ${kind === 'Characteristics' || kind === 'Descriptors' ? 'the parent' : 'Device'}.`);
    return single ? found[0] : found;
  };
  async function write(handle, bytes, withResponse) {
    if (bytes.length > 512) throw fail('InvalidModificationError', 'Value can\'t exceed 512 bytes.');
    if (bytes.length > 20) throw fail('NotSupportedError', 'The emulated link has ATT MTU 23: at most 20 bytes per write (no long writes).');
    if (!bytes.length) throw fail('NotSupportedError', 'The emulated central writes 1 to 20 bytes.');
    const kind = withResponse ? 'write' : 'write-cmd';
    await run(kind, `${kind} 0x${handle.toString(16)} ${toHex(bytes)}`, handle);
  }

  class BluetoothRemoteGATTDescriptor {
    constructor(characteristic, d) { this.characteristic = characteristic; this.uuid = d.uuid; this.value = null; this._handle = d.handle; this._gen = characteristic._gen; }
    async readValue() { live(this._gen); this.value = view(await run('read', `read 0x${this._handle.toString(16)}`, this._handle)); return this.value; }
    async writeValue(value) {
      const bytes = bytesOf(value, 'value');
      live(this._gen);
      if (this.uuid === canonicalUUID(CCCD)) throw fail('SecurityError', 'writeValue() called on blocklisted object marked exclude-writes. https://goo.gl/4NeimX');
      await write(this._handle, bytes, true);
      this.value = view(bytes);
    }
  }
  const PROPERTIES = ['broadcast', 'read', 'writeWithoutResponse', 'write', 'notify', 'indicate', 'authenticatedSignedWrites'];
  class BluetoothRemoteGATTCharacteristic extends EventTarget {
    constructor(service, c) {
      super(); handler(this, 'characteristicvaluechanged');
      this.service = service; this.uuid = c.uuid; this.value = null; this._c = c; this._gen = service._gen; this._notifying = false;
      this._notifyTurn = Promise.resolve();   // startNotifications and stopNotifications, one at a time
      this.properties = Object.freeze(Object.fromEntries([...PROPERTIES.map((p, i) => [p, !!(c.properties & (1 << i))]), ['reliableWrite', false], ['writableAuxiliaries', false]]));
    }
    _descriptor(d) { return cached('d' + d.handle, () => new BluetoothRemoteGATTDescriptor(this, d)); }
    async getDescriptor(uuid) { live(this._gen); return this._descriptor(select(this._c.descriptors, BluetoothUUID.getDescriptor(uuid), 'Descriptors', true)); }
    async getDescriptors(uuid) { live(this._gen); return select(this._c.descriptors, uuid === undefined ? undefined : BluetoothUUID.getDescriptor(uuid), 'Descriptors', false).map((d) => this._descriptor(d)); }
    async readValue() {
      live(this._gen);
      if (!this.properties.read) throw fail('NotSupportedError', 'GATT operation not permitted.');
      this.value = view(await run('read', `read 0x${this._c.handle.toString(16)}`, this._c.handle));
      this._changed();
      return this.value;
    }
    async _write(value, how) {
      const bytes = bytesOf(value, 'value');
      live(this._gen);
      const p = this.properties, withResponse = how === 'response' || (how === 'default' && p.write);
      if (withResponse ? !p.write : !p.writeWithoutResponse) throw fail('NotSupportedError', 'GATT operation not permitted.');
      await write(this._c.handle, bytes, withResponse);
      this.value = view(bytes);
    }
    writeValue(value) { return this._write(value, 'default'); }
    writeValueWithResponse(value) { return this._write(value, 'response'); }
    writeValueWithoutResponse(value) { return this._write(value, 'command'); }
    async _cccd(on) {
      live(this._gen);
      const p = this.properties;
      if (!p.notify && !p.indicate) throw fail('NotSupportedError', 'GATT operation not permitted.');
      const cccd = this._c.descriptors.find((d) => d.uuid === canonicalUUID(CCCD));
      if (!cccd) throw fail('NotSupportedError', 'GATT Error: Not supported.');
      await write(cccd.handle, on ? (p.notify ? [1, 0] : [2, 0]) : [0, 0], true);
    }
    // Each call waits for the one before it and then does what is left to do, so overlapping calls end
    // in the state the last one asked for: a stop during a start's CCCD write writes 0000 after it.
    startNotifications() { return this._notifications(true); }
    stopNotifications() { return this._notifications(false); }
    _notifications(on) {
      const turn = async () => {
        live(this._gen);
        if (this._notifying === on) return this;
        const notifying = this.service.device._notifying;
        if (on) {
          await this._cccd(true);
          live(this._gen);
          this._notifying = true; notifying.set(this._c.handle, this);
        } else {
          // no more events from now on, whether or not the CCCD write gets through
          this._notifying = false; notifying.delete(this._c.handle);
          await this._cccd(false);
        }
        return this;
      };
      const result = this._notifyTurn.then(turn);
      this._notifyTurn = result.catch(() => {});
      return result;
    }
    _changed() { this.dispatchEvent(new realm.Event('characteristicvaluechanged', { bubbles: true })); }
  }
  class BluetoothRemoteGATTService extends EventTarget {
    constructor(device_, s, gen) { super(); this.device = device_; this.uuid = s.uuid; this.isPrimary = true; this._s = s; this._gen = gen; }
    _characteristic(c) { return cached('c' + c.handle, () => new BluetoothRemoteGATTCharacteristic(this, c)); }
    async getCharacteristic(uuid) { live(this._gen); return this._characteristic(select(this._s.characteristics, BluetoothUUID.getCharacteristic(uuid), 'Characteristics', true)); }
    async getCharacteristics(uuid) { live(this._gen); return select(this._s.characteristics, uuid === undefined ? undefined : BluetoothUUID.getCharacteristic(uuid), 'Characteristics', false).map((c) => this._characteristic(c)); }
    async getIncludedService() { throw fail('NotFoundError', 'Included services are not discovered by the emulated central.'); }
    async getIncludedServices() { throw fail('NotFoundError', 'Included services are not discovered by the emulated central.'); }
  }
  // The one link belongs to the device requestDevice hands out; a forgotten one has none.
  class BluetoothRemoteGATTServer {
    constructor(device_) { this.device = device_; }
    get _current() { return device === this.device; }
    get connected() { return this._current && link === 'connected'; }
    async connect() {
      if (!this._current) throw fail('NetworkError', 'Bluetooth Device is no longer in range.');
      if (closed) throw fail('NetworkError', `${closed}: ${DISCONNECTED}`);
      if (link === 'connected') return this;
      // Overlapping calls share one connection attempt (the spec's activeAlgorithms): the peer gets
      // one `connect`, and every call resolves or rejects with it.
      if (!connecting) {
        link = 'connecting';
        const gen = generation;
        const attempt = run('connect', 'connect').then(() => {
          if (connecting === attempt) connecting = null;
          if (gen !== generation || link !== 'connecting') throw aborted();
          link = 'connected';
        }, (e) => {
          if (connecting === attempt) connecting = null;
          if (gen === generation && link === 'connecting') link = 'disconnected';
          throw e;
        });
        connecting = attempt;
      }
      await connecting;
      return this;
    }
    disconnect() {
      if (!this._current || link === 'disconnected') return;
      const wasConnected = link === 'connected';
      link = 'disconnected'; generation++; objects.clear(); db = null; dbPromise = null; connecting = null;
      // what is queued or in flight fails now; the peer drops its side of it with the link
      const error = fail('NetworkError', DISCONNECTED);
      for (const op of queue.splice(0)) op.reject(op.kind === 'connect' ? aborted() : error);
      this.device._notifying.clear();
      if (inflight && inflight.kind === 'connect') {
        // still waiting for the guest: the connection is refused here and ended when it comes
        inflight.reject(aborted());
        inflight.cancelled = true;
      } else {
        if (inflight) { const op = inflight; inflight = null; op.reject(error); }
        if (!closed) hangUp();
      }
      const d = this.device;
      if (wasConnected) queueMicrotask(() => d._disconnected(true));
    }
    async getPrimaryService(uuid) { const s = await this._services(uuid, true); return s; }
    async getPrimaryServices(uuid) { return this._services(uuid, false); }
    async _services(uuid, single) {
      const want = uuid === undefined ? undefined : BluetoothUUID.getService(uuid);
      if (!this.connected) throw fail('NetworkError', DISCONNECTED);
      const allowed = this.device._allowed;
      if (want !== undefined && !allowed.has(want)) throw fail('SecurityError', `Origin is not allowed to access the service. Tip: Add the service UUID to 'optionalServices' in requestDevice() options. https://goo.gl/HxfxSQ`);
      const gen = generation;
      const services = (await discovered()).filter((s) => allowed.has(s.uuid));
      live(gen);
      const make = (s) => cached('s' + s.start, () => new BluetoothRemoteGATTService(this.device, s, gen));
      const found = select(services, want, 'Services', single);
      return single ? make(found) : found.map(make);
    }
  }
  class BluetoothDevice extends EventTarget {
    constructor(name) {
      super(); handler(this, 'gattserverdisconnected'); handler(this, 'advertisementreceived');
      this.id = 'ZXNwMzJzaW0tcGVlcg=='; this.name = name; this.gatt = new BluetoothRemoteGATTServer(this);
      this.watchingAdvertisements = false; this._allowed = new Set(); this._notifying = new Map();
    }
    async watchAdvertisements() { throw fail('NotSupportedError', 'watchAdvertisements() is not supported by the emulated central.'); }
    // The spec's "forget": the link ends (gattserverdisconnected if it was up) and the object no longer
    // stands for the guest; a later requestDevice hands out a new one.
    async forget() {
      if (device === this) { this.gatt.disconnect(); device = null; }
      this._allowed.clear(); this._notifying.clear();
    }
    _disconnected(local) {
      if (!local) this._notifying.clear();
      this.dispatchEvent(new realm.Event('gattserverdisconnected', { bubbles: true }));
    }
    _notify(handle, bytes) {
      const c = this._notifying.get(handle); if (!c) return;
      c.value = view(bytes);
      c._changed();
    }
  }

  // ---- navigator.bluetooth
  class Bluetooth extends EventTarget {
    constructor() { super(); handler(this, 'availabilitychanged'); this.referringDevice = undefined; }
    async getAvailability() { return !closed; }
    async getDevices() { return device ? [device] : []; }
    async requestDevice(opts = {}) {
      const filters = opts.filters, all = opts.acceptAllDevices === true;
      if (all === (filters !== undefined)) throw new TypeError("Either 'filters' should be present or 'acceptAllDevices' should be true, but not both.");
      if (filters !== undefined && !filters.length) throw new TypeError("'filters' member must be non-empty to find any devices.");
      const canonical = (filters || []).map(canonicalFilter), exclusions = (opts.exclusionFilters || []).map(canonicalFilter);
      if (opts.exclusionFilters !== undefined && (all || !opts.exclusionFilters.length)) throw new TypeError("'exclusionFilters' must be non-empty and used with 'filters'.");
      const optional = (opts.optionalServices || []).map(BluetoothUUID.getService);
      const ok = () => adv && (all || canonical.some((f) => matches(f, adv))) && !exclusions.some((f) => matches(f, adv));
      // The chooser: the emulated peripheral is picked as soon as it advertises what the filters ask for.
      await new Promise((resolve, reject) => {
        const done = () => { advWaiters.delete(check); clearTimeout(timer); };
        const check = () => {
          if (closed) { done(); reject(fail('NotFoundError', 'Bluetooth adapter not available.')); }
          else if (ok()) { done(); resolve(); }
        };
        const timer = setTimeout(() => { advWaiters.delete(check); reject(fail('NotFoundError', 'User cancelled the requestDevice() chooser.')); }, chooserTimeoutMs);
        advWaiters.add(check);
        check();
      });
      if (!device) device = new BluetoothDevice(adv.name);
      else if (adv.name) device.name = adv.name;
      for (const f of canonical) for (const s of f.services || []) device._allowed.add(s);
      for (const s of optional) device._allowed.add(s);
      options.onChoose?.(device);
      return device;
    }
  }
  return new Bluetooth();
}

/**
 * Install the adapter as `win.navigator.bluetooth` (replacing Chrome's own, which cannot reach the
 * emulator) and `win.BluetoothUUID` where the browser has none.
 */
export function installBluetooth(win, transport, options = {}) {
  const bluetooth = createBluetooth(transport, { realm: win, ...options });
  Object.defineProperty(win.navigator, 'bluetooth', { value: bluetooth, configurable: true, enumerable: true });
  if (!win.BluetoothUUID) Object.defineProperty(win, 'BluetoothUUID', { value: BluetoothUUID, configurable: true, writable: true });
  return bluetooth;
}
