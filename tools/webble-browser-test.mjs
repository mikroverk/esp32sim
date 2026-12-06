// The unchanged PLAYBULB Candle demo (tools/fetch-webble-demo.sh) against the emulated ESP32-S3 candle
// (examples/s3-ble-candle) through web/webble's navigator.bluetooth, in headless Chrome over CDP:
// connect, read, write, notify, write without response, stop notifications, disconnect, reconnect
// (two overlapping connect() calls); ?demo= values that name no demo of the site, and a demo page
// that redirects or is missing.
//   tools/wasm-build.sh && tools/fetch-webble-demo.sh
//   ESP32SIM_ROM_DIR=roms node tools/webble-browser-test.mjs [OUTPUT_DIR]
// Chrome: $CHROME, else google-chrome / chromium on PATH, else Playwright's Chromium. The page is
// served from web/ on 127.0.0.1 (the mask ROM from $ESP32SIM_ROM_DIR when web/wasm/fw lacks it). The
// test fails if the page or the demo asks for anything from another host (each such request is
// refused, so nothing leaves the machine) or registers a service worker.
import { createServer } from 'node:http';
import { spawn, execFileSync } from 'node:child_process';
import { existsSync, readdirSync, mkdtempSync, rmSync, writeFileSync, mkdirSync, statSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { tmpdir, homedir } from 'node:os';
import { join, extname, resolve, sep } from 'node:path';
import assert from 'node:assert/strict';

const root = resolve(new URL('../web', import.meta.url).pathname);
const out = process.argv[2];
const romDir = process.env.ESP32SIM_ROM_DIR;
for (const need of ['wasm/esp32sim.wasm', 'webble/demos/playbulb-candle/index.html'])
  if (!existsSync(join(root, need))) throw new Error(`web/${need} is missing: run ${need.endsWith('.wasm') ? 'tools/wasm-build.sh' : 'tools/fetch-webble-demo.sh'}`);

// ---- a static server for web/
// The demo page's answer for one load: 'throws' (a negative control for the error check: one more
// inline script, which throws, parser-inserted as the demo's own are), 'redirect' (to a page of the
// site that is no demo) or 'missing' (HTTP 404); null, the page as it is.
const DEMO_PAGE = '/webble/demos/playbulb-candle/index.html';
const CONTROL = 'negative control: an inline script of the demo threw';
let demoAnswer = null;
// every path the server was asked for: a service worker's script is fetched by the browser, which the
// page's Fetch interception does not see
const served = [];
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.json': 'application/json', '.css': 'text/css', '.png': 'image/png', '.wasm': 'application/wasm' };
const server = createServer(async (req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  served.push(path);
  let file = resolve(join(root, path.endsWith('/') ? path + 'index.html' : path));
  if (!file.startsWith(root + sep)) { res.writeHead(403).end(); return; }
  if (path === DEMO_PAGE && demoAnswer === 'redirect') { res.writeHead(302, { location: '/index.html' }).end(); return; }
  if (path === DEMO_PAGE && demoAnswer === 'missing') { res.writeHead(404).end(); return; }
  // a directory without its slash moves, as on GitHub Pages
  if (!path.endsWith('/') && existsSync(file) && statSync(file).isDirectory()) { res.writeHead(301, { location: path + '/' }).end(); return; }
  if (!existsSync(file) && romDir && /^\/wasm\/fw\/[\w.]+_rom\.elf$/.test(path)) file = join(romDir, path.split('/').pop());
  try {
    let body = await readFile(file);
    if (demoAnswer === 'throws' && path === DEMO_PAGE) body = body.toString().replace('</body>', `<script>throw new Error('${CONTROL}')</script></body>`);
    res.writeHead(200, { 'content-type': TYPES[extname(file)] || 'application/octet-stream', 'cache-control': 'no-store' }).end(body); }
  catch { res.writeHead(404).end(); }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}`;

// ---- Chrome
function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  for (const name of ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser']) {
    try { return execFileSync('which', [name], { encoding: 'utf8' }).trim(); } catch { /* next */ }
  }
  const mac = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  if (existsSync(mac)) return mac;
  const pw = join(homedir(), process.platform === 'darwin' ? 'Library/Caches/ms-playwright' : '.cache/ms-playwright');
  for (const d of existsSync(pw) ? readdirSync(pw).filter((d) => /^chromium-\d+$/.test(d)).sort().reverse() : []) {
    for (const exe of ['chrome-linux/chrome', 'chrome-mac/Chromium.app/Contents/MacOS/Chromium', 'chrome-mac-arm64/Chromium.app/Contents/MacOS/Chromium']) if (existsSync(join(pw, d, exe))) return join(pw, d, exe);
  }
  throw new Error('no Chrome found: set CHROME');
}
const profile = mkdtempSync(join(tmpdir(), 'webble-chrome-'));
const chrome = spawn(findChrome(), ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check',
  '--disable-background-timer-throttling', '--disable-renderer-backgrounding', '--window-size=1280,900', ...(process.env.CI ? ['--no-sandbox'] : []), 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const wsUrl = await new Promise((res, rej) => {
  let err = '';
  const t = setTimeout(() => rej(new Error('Chrome did not start: ' + err)), 30000);
  chrome.stderr.on('data', (d) => { err += d; const m = /DevTools listening on (ws:\S+)/.exec(err); if (m) { clearTimeout(t); res(m[1]); } });
  chrome.on('exit', (c) => rej(new Error(`Chrome exited (${c}): ${err}`)));
});
const ws = new WebSocket(wsUrl);
await new Promise((r) => { ws.onopen = r; });
let id = 0;
const pending = new Map(), handlers = [];
ws.onmessage = ({ data }) => {
  const m = JSON.parse(data);
  if (m.id) { const p = pending.get(m.id); if (!p) return; pending.delete(m.id); m.error ? p.reject(Object.assign(new Error(JSON.stringify(m.error)), { cdp: m.error })) : p.resolve(m.result); }
  else for (const h of handlers) h(m);
};
const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => { pending.set(++id, { resolve, reject }); ws.send(JSON.stringify({ id, method, params, sessionId })); });

const started = Date.now();
const steps = [];
const step = (name, detail) => { steps.push({ ...detail, name, ms: Date.now() - started }); console.log(`ok - ${name}${detail ? ' ' + JSON.stringify(detail) : ''}`); };
let targetId;
try {
  ({ targetId } = await send('Target.createTarget', { url: 'about:blank' }));
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  const consoleLines = [];
  const requests = [];   // every URL the page, its frame and its worker asked for
  // A navigation cancels the requests the page before it still has paused, and Chrome then answers
  // the late continue or fail with -32602 "Invalid InterceptionId.". That answer alone is expected;
  // any other error is kept here and fails the test: at once for the calls that wait on Chrome
  // (a navigation never ends while its request stays paused), else at the next wait or at the end.
  const answerErrors = [];
  const answerFailed = () => { if (answerErrors.length) throw new Error(`answering a paused request failed: ${answerErrors[0].message}`); };
  const stale = (e) => e.cdp?.code === -32602 && e.cdp.message === 'Invalid InterceptionId.';
  handlers.push((m) => {
    if (m.sessionId !== sessionId) return;
    if (m.method === 'Fetch.requestPaused') requests.push(m.params.request.url);
    if (m.method === 'Fetch.requestPaused') send(m.params.request.url.startsWith(origin) ? 'Fetch.continueRequest' : 'Fetch.failRequest', m.params.request.url.startsWith(origin) ? { requestId: m.params.requestId } : { requestId: m.params.requestId, errorReason: 'BlockedByClient' }, sessionId)
      .catch((e) => { if (stale(e)) return; answerErrors.push(e); for (const [k, p] of pending) { pending.delete(k); p.reject(new Error(`answering a paused request failed: ${e.message}`)); } });
    if (m.method === 'Runtime.consoleAPICalled') consoleLines.push(m.params.args.map((a) => a.value ?? a.description).join(' '));
    if (m.method === 'Runtime.exceptionThrown') consoleLines.push('exception: ' + (m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text));
  });
  await send('Fetch.enable', { patterns: [{ urlPattern: '*' }] }, sessionId);
  await send('Runtime.enable', {}, sessionId);
  await send('Page.enable', {}, sessionId);
  const evaluate = async (expression) => {
    const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }, sessionId);
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  };
  const until = async (what, expression, ms = 60000) => {
    const t0 = Date.now();
    for (;;) {
      answerFailed();
      const v = await evaluate(expression).catch(() => undefined);
      if (v) return v;
      if (Date.now() - t0 > ms) throw new Error(`timed out waiting for ${what}; uart tail: ${JSON.stringify(await evaluate('window.esp32simWebBle?.record.uart.slice(-600)').catch(() => ''))}; ble tail: ${JSON.stringify(await evaluate('window.esp32simWebBle?.record.ble.slice(-8)').catch(() => ''))}; console: ${JSON.stringify(consoleLines.slice(-10))}`);
      await new Promise((r) => setTimeout(r, 100));
    }
  };
  const F = `document.getElementById('demo').contentWindow`;

  // ---- ?demo= takes the name of a demo the site ships; anything else, a path or URL included, is
  // refused before any request for it: an error in the frame, and no adapter in it
  const notLoaded = (what) => until(what, `window.esp32simWebBle?.record.demoError && ${F}.document.body?.textContent.includes('did not load')
    && { error: window.esp32simWebBle.record.demoError, adapter: Object.hasOwn(${F}.navigator, 'bluetooth') }`);
  const refused = [];
  for (const query of ['no-such-demo', 'demos/playbulb-candle/', '../webble/demos/playbulb-candle/', '%2e%2e%2fwasm%2fworker.js', '..%252Fwasm', 'https%3A%2F%2Fexample.com%2F', '%2F%2Fexample.com%2Fdemo%2F']) {
    const before = requests.length;
    await send('Page.navigate', { url: `${origin}/webble/?fw=s3-ble-candle&demo=${query}` }, sessionId);
    const r = await notLoaded(`?demo=${query} refused`);
    assert.match(r.error, /^\?demo= names no demo of this site \(playbulb-candle\)/, query);
    assert.equal(r.adapter, false, query);
    const asked = requests.slice(before).filter((u) => !u.startsWith(origin + '/') || u.startsWith(origin + '/webble/demos/'));
    assert.deepEqual(asked, [], `nothing fetched for ?demo=${query}`);
    refused.push(query);
  }
  step('?demo= that names no demo of the site (another name, a path, .., encoded .., another origin) is refused before any request for it', { refused });
  // a demo page that redirects (to a page of the site that is no demo) or is missing
  for (const [answer, error] of [['redirect', /^the demo \/webble\/demos\/playbulb-candle\/index\.html did not load \(it redirected, which is refused/], ['missing', /HTTP 404 — fetch it: tools\/fetch-webble-demo\.sh$/]]) {
    demoAnswer = answer;
    const before = requests.length;
    await send('Page.navigate', { url: `${origin}/webble/?fw=s3-ble-candle&demo=playbulb-candle` }, sessionId);
    const r = await notLoaded(`the ${answer} demo reported`);
    demoAnswer = null;
    assert.match(r.error, error);
    assert.equal(r.adapter, false);
    assert(requests.slice(before).includes(origin + DEMO_PAGE), 'the demo page was asked for');
    assert(!requests.slice(before).includes(`${origin}/index.html`), 'the redirect is not followed');
    step(`a demo page that ${answer === 'redirect' ? 'redirects is refused, the redirect not followed' : 'is missing: HTTP 404'}`, r);
  }

  // ---- the negative control: an exception from an inline script of the demo's page is an error
  // (the check at the end filters nothing out)
  const isError = (l) => /^exception|Argh/.test(l);
  demoAnswer = 'throws';
  await send('Page.navigate', { url: `${origin}/webble/?fw=s3-ble-candle&demo=playbulb-candle` }, sessionId);
  for (const t0 = Date.now(); !consoleLines.some((l) => l.includes(CONTROL)) && Date.now() - t0 < 30000;) await new Promise((r) => setTimeout(r, 50));
  demoAnswer = null;
  const control = consoleLines.filter(isError);
  assert.equal(control.length, 1, 'the negative control is reported, and nothing else');
  assert.match(control[0], new RegExp(`^exception: Error: ${CONTROL}\\n\\s+at about:srcdoc:\\d+:\\d+`));
  step('a negative control: an inline script of the demo\'s page that throws is reported as an error', { error: control[0].replace(/\n\s+/g, ' ') });

  // ---- the demo by its name (the rest of the run uses this page)
  const demoRun = requests.length, demoLines = consoleLines.length;
  await send('Page.navigate', { url: `${origin}/webble/?fw=s3-ble-candle&demo=playbulb-candle` }, sessionId);
  const uart = () => evaluate('window.esp32simWebBle.record.uart');
  const ble = () => evaluate('window.esp32simWebBle.record.ble');
  // A real mouse click at an element of the demo's frame (CSS pixels of the top page).
  const click = async (selector, dx, dy) => {
    const p = await evaluate(`(() => { const f = document.getElementById('demo').getBoundingClientRect(); const r = ${F}.document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
      return { x: f.left + r.left + ${dx ?? 'r.width / 2'}, y: f.top + r.top + ${dy ?? 'r.height / 2'} }; })()`);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x: p.x, y: p.y, button: 'left', clickCount: 1 }, sessionId);
  };

  await until('the demo frame with the adapter', `${F}?.navigator.bluetooth && ${F}.document.readyState === 'complete' && ${F}.getComputedStyle(${F}.document.querySelector('#connect')).display !== 'none'`);
  const base = await evaluate(`${F}.document.baseURI`);
  assert.equal(base, `${origin}${DEMO_PAGE}`, 'its files resolve against its page');
  step('the unchanged demo, by its name, sees navigator.bluetooth and shows CONNECT', { base: base.slice(origin.length) });
  await until('the guest advertising', `window.esp32simWebBle.record.ble.some((l) => / advertising service=ff02 name="esp32sim candle"/.test(l))`, 120000);
  step('the emulated S3 advertises the candle service');

  // ---- the demo's own flow: CONNECT -> requestDevice, gatt.connect, discovery, reads, startNotifications
  await click('#connect');
  await until('the demo connected', `${F}.document.body.classList.contains('connected') && ${F}.document.querySelector('#deviceName').value === 'esp32sim candle' && ${F}.document.querySelector('#batteryLevel').textContent === '87%'`);
  step('connect + read: the demo shows the device name and battery level it read');
  await until('the demo subscribed', `window.esp32simWebBle.record.uart.includes('candle: subscribe handle=0x0016 notify=1')`);
  step('startNotifications wrote the CCCD');

  // ---- write: a click on the demo's colour wheel writes FFFC; the guest drives its LED and notifies 0x2A37
  await click('canvas', 150, 75);
  await until('LED on', `/candle: color color=00[0-9a-f]{6} mode=ff led=on/.test(window.esp32simWebBle.record.uart) && ${F}.document.querySelector('#blow').textContent === 'Candle ON'`);
  const onLine = /candle: color color=(00[0-9a-f]{6}) mode=ff led=on/.exec(await uart())[1];
  assert.notEqual(onLine, '00000000');
  step('write + notify: the colour wheel turned the LED on and the demo shows the notification', { color: onLine });
  await evaluate(`new Promise((r) => setTimeout(r, 300))`);
  await click('canvas', 3, 3);   // outside the wheel: a transparent pixel, colour 0,0,0
  await until('LED off', `window.esp32simWebBle.record.uart.includes('candle: color color=00000000 mode=ff led=off') && ${F}.document.querySelector('#blow').textContent === 'Candle OFF'`);
  step('write + notify: black turned the LED off; the demo shows Candle OFF');

  // ---- write from the demo's name field
  await evaluate(`(() => { const e = ${F}.document.querySelector('#deviceName'); e.focus(); e.select(); })()`);
  await send('Input.insertText', { text: 'kitchen' }, sessionId);
  await until('the new name', `window.esp32simWebBle.record.uart.includes('candle: name="kitchen"')`);
  step('write: the demo\'s name field wrote 0xFFFF');

  // ---- the rest of the API on the objects the demo holds
  const api = await evaluate(`(async () => {
    const w = ${F}, candle = w.playbulbCandle, device = candle.device;
    const color = candle._characteristics.get(0xFFFC), state = candle._characteristics.get(0x2A37);
    const out = {};
    out.same = (await (await device.gatt.getPrimaryService(0xff02)).getCharacteristic('heart_rate_measurement')) === state;
    out.properties = Object.fromEntries(Object.entries(color.properties));
    await color.writeValueWithoutResponse(new Uint8Array([0, 0x12, 0x34, 0x56]));
    out.readBack = Array.from(new Uint8Array((await color.readValue()).buffer));
    let events = 0; const count = () => events++;
    state.addEventListener('characteristicvaluechanged', count);
    await color.writeValue(new Uint8Array([0, 1, 2, 3]));
    await new Promise((r) => setTimeout(r, 1500));
    out.eventsWhileOn = events;
    await state.stopNotifications();
    events = 0;
    await color.writeValueWithResponse(new Uint8Array([0, 4, 5, 6]));
    await new Promise((r) => setTimeout(r, 1500));
    out.eventsAfterStop = events;
    out.cccd = (await state.getDescriptors()).map((d) => d.uuid);
    out.cccdWrite = await (await state.getDescriptor(0x2902)).writeValue(new Uint8Array([1, 0])).then(() => 'allowed', (e) => e.name);
    out.notAllowed = await device.gatt.getPrimaryService('generic_access').then(() => 'allowed', (e) => e.name);
    out.tooLong = await color.writeValue(new Uint8Array(21)).then(() => 'written', (e) => e.name);
    out.battery = (await (await (await device.gatt.getPrimaryService('battery_service')).getCharacteristic('battery_level')).readValue()).getUint8(0);
    out.getDevices = (await w.navigator.bluetooth.getDevices()).length;
    return out;
  })()`);
  assert.equal(api.same, true);
  assert.deepEqual(api.properties, { broadcast: false, read: true, writeWithoutResponse: true, write: true, notify: false, indicate: false, authenticatedSignedWrites: false, reliableWrite: false, writableAuxiliaries: false });
  assert.deepEqual(api.readBack, [0, 0x12, 0x34, 0x56]);
  assert(api.eventsWhileOn >= 1, 'a notification while subscribed');
  assert.equal(api.eventsAfterStop, 0, 'no notification after stopNotifications');
  assert.deepEqual(api.cccd, ['00002902-0000-1000-8000-00805f9b34fb']);
  assert.equal(api.cccdWrite, 'SecurityError');
  assert.equal(api.notAllowed, 'SecurityError');
  assert.equal(api.tooLong, 'NotSupportedError');
  assert.equal(api.battery, 87);
  assert.equal(api.getDevices, 1);
  const lines = await ble();
  assert(lines.some((l) => / write command handle=0x0012$/.test(l)), 'writeValueWithoutResponse went out as an ATT Write Command');
  assert((await uart()).includes('candle: color color=00123456 mode=ff led=on'));
  assert((await uart()).includes('candle: subscribe handle=0x0016 notify=0'));
  step('writeValueWithoutResponse, readValue, stopNotifications, descriptors, the allowed services and the MTU bound', api);

  // ---- disconnect and reconnect
  const disc = await evaluate(`(async () => {
    const device = ${F}.playbulbCandle.device;
    const fired = new Promise((r) => device.addEventListener('gattserverdisconnected', () => r(true), { once: true }));
    device.gatt.disconnect();
    const out = { connectedAfter: device.gatt.connected, event: await fired };
    out.staleRead = await ${F}.playbulbCandle._characteristics.get(0xFFFF).readValue().then(() => 'read', (e) => e.name);
    return out;
  })()`);
  assert.deepEqual(disc, { connectedAfter: false, event: true, staleRead: 'NetworkError' });
  await until('the guest disconnected', `window.esp32simWebBle.record.uart.includes('candle: disconnected reason=0x213')`);
  await until('the guest advertising again', `window.esp32simWebBle.record.ble.filter((l) => / advertising service=ff02/.test(l)).length >= 2`);
  step('disconnect: gattserverdisconnected fired, the guest saw the link end and advertises again', disc);
  // two overlapping connect() calls share one connection; then discovery, a read, and a stop that
  // overlaps a start of notifications, which must leave them off
  const again = await evaluate(`(async () => {
    const device = ${F}.playbulbCandle.device;
    const [a, b] = await Promise.all([device.gatt.connect(), device.gatt.connect()]);
    const service = await device.gatt.getPrimaryService(0xff02);
    const c = await service.getCharacteristic(0xffff), state = await service.getCharacteristic(0x2a37);
    await Promise.all([state.startNotifications(), state.stopNotifications()]);
    return { connected: device.gatt.connected, shared: a === b && a === device.gatt, name: new TextDecoder().decode(await c.readValue()) };
  })()`);
  assert.deepEqual(again, { connected: true, shared: true, name: 'kitchen' });
  const guest = await uart();
  assert.equal(guest.match(/candle: connect status=0/g).length, 2, 'one guest connection per gatt.connect() attempt');
  assert.deepEqual(guest.match(/candle: subscribe handle=0x0016 notify=\d/g).slice(-2), ['candle: subscribe handle=0x0016 notify=1', 'candle: subscribe handle=0x0016 notify=0']);
  step('reconnect: two overlapping connect() calls share one connection, which reads the name written before; an overlapping start and stop of notifications ends with them off', again);

  // ---- what was loaded: nothing from another host, no service worker; the frame's policy refused
  // the demo's Google Fonts stylesheet, and the demo's registration of sw.js was declined
  const offSite = requests.filter((u) => !u.startsWith(origin + '/'));
  assert.deepEqual(offSite, [], 'no request leaves the local origin');
  assert(!served.some((p) => p.endsWith('/sw.js')), 'sw.js is never asked for');
  const contained = await evaluate(`(async () => ({ blocked: window.esp32simWebBle.record.blocked, asked: window.esp32simWebBle.record.serviceWorker,
    registrations: (await navigator.serviceWorker.getRegistrations()).length, frame: (await ${F}.navigator.serviceWorker.getRegistrations()).length }))()`);
  assert.deepEqual(contained, { blocked: ['https://fonts.googleapis.com/icon?family=Material+Icons'], asked: ['sw.js'], registrations: 0, frame: 0 });
  const loaded = [...new Set(requests.slice(demoRun).map((u) => new URL(u).pathname))];
  step('nothing from another host and no service worker: the policy refused the Google Fonts stylesheet, the demo\'s sw.js registration was declined', { ...contained, requests: requests.length });

  // ---- no errors from the demo run: no exception anywhere (one from the demo's inline scripts names
  // about:srcdoc) and none of the demo's own "Argh!" lines; nothing is filtered out
  assert.deepEqual(consoleLines.slice(demoLines).filter(isError), [], 'no errors from the demo');
  answerFailed();
  if (out) {
    mkdirSync(out, { recursive: true });
    const shot = await send('Page.captureScreenshot', { format: 'png' }, sessionId);
    writeFileSync(join(out, 'webble.png'), Buffer.from(shot.data, 'base64'));
    writeFileSync(join(out, 'webble-result.json'), JSON.stringify({ steps, browser: (await send('Browser.getVersion')).product, loaded, ble: await ble(),
      uart: (await uart()).split(/\r?\n/).filter((l) => l.startsWith('candle:')), console: consoleLines }, null, 2) + '\n');
  }
  console.log(`pass: ${steps.length} steps in ${((Date.now() - started) / 1000).toFixed(1)} s`);
} catch (e) {
  console.error('FAIL:', e.message);
  process.exitCode = 1;
} finally {
  if (targetId) await send('Target.closeTarget', { targetId }).catch(() => {});
  ws.close(); chrome.kill(); server.close();
  await new Promise((r) => setTimeout(r, 300));
  rmSync(profile, { recursive: true, force: true });
}
