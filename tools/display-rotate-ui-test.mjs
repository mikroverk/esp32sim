// Where the page's panel rotation starts (web/run.html): ?rotate=, else the run's --display-rotate
// (`display_rotate` in the `board` message), else the demo manifest's display_rotate, else the
// board's usual one. Frames and touches on the socket stay the panel's: the page turns both.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
const touchInput = readFileSync(new URL('../web/touch-input.js', import.meta.url), 'utf8');

function page({ search = '', manifest } = {}) {
  const elements = new Map();
  const element = id => {
    if (!elements.has(id)) {
      const drawing = { drawImage() {}, save() {}, restore() {}, translate() {}, rotate() {}, putImageData() {}, createImageData: (w, h) => ({ data: new Uint8ClampedArray(w * h * 4) }) };
      elements.set(id, Object.assign(new EventTarget(), {
        style: {}, textContent: '', width: 0, height: 0, classList: { toggle() {} }, getContext: () => drawing, setPointerCapture() {}, click() {},
        getBoundingClientRect() { return { left: 0, top: 0, width: this.width, height: this.height }; },
      }));
    }
    return elements.get(id);
  };
  const messages = [];
  const context = vm.createContext({
    $: element, window: { dispatchEvent() {}, EmuLink: manifest && { displayRotate: manifest.display_rotate } }, CustomEvent: class {},
    document: { body: element('body'), querySelector: element, createElement: () => element('raw') },
    URLSearchParams, location: { search }, ArrayBuffer, performance: { timeOrigin: 0, now: () => 0 }, setTimeout, clearTimeout,
    boardName: null, lineHint() { return ''; }, send: data => messages.push(JSON.parse(data)),
  });
  vm.runInContext(touchInput, context);
  vm.runInContext(html.slice(html.indexOf("const lcdRaw = document.createElement('canvas')"), html.indexOf('// The ring arrives in physical order')), context);
  vm.runInContext(html.slice(html.indexOf('function syncTitle()'), html.indexOf('function setEmulatorStatus')), context);
  vm.runInContext("window.installTouchInput($('#lcd'), send, { rotation: () => lcdRotation })", context);
  return {
    messages, canvas: element('#lcd'),
    receive(data) { context.data = data; vm.runInContext('handleMessage(data)', context); },
    board(name, fields = {}) { this.receive(JSON.stringify({ t: 'board', name, chip: 'esp32', ...fields })); },
    // Made in the page's realm, as the handler tells a frame from text by its class.
    frame(width, height) {
      context.size = [width, height];
      vm.runInContext('{ const [w, h] = size, v = new DataView(new ArrayBuffer(5 + w * h * 2)); v.setUint8(0, 1); v.setUint16(1, w, true); v.setUint16(3, h, true); handleMessage(v.buffer); }', context);
    },
    press(clientX, clientY) { for (const type of ['pointerdown', 'pointerup']) element('#lcd').dispatchEvent(Object.assign(new Event(type), { clientX, clientY, pointerId: 1 })); },
    rotation: () => vm.runInContext('lcdRotation', context),
    selector: () => element('#lcdrot').value,
  };
}

test('--display-rotate is where the page starts, 0 included', () => {
  for (const degrees of [0, 90, 180, 270]) {
    const p = page();
    p.board('ttgo-tdisplay', { display_rotate: degrees });
    assert.equal(p.rotation(), degrees, 'over the 270 this board usually starts with');
    assert.equal(p.selector(), String(degrees), 'the selector in the header shows it');
  }
});

test('?rotate= wins over --display-rotate, and --display-rotate over a manifest', () => {
  const asked = page({ search: '?rotate=180' });
  asked.board('cyd', { display_rotate: 90 });
  assert.equal(asked.rotation(), 180);
  const unturned = page({ search: '?rotate=0' });
  unturned.board('cyd', { display_rotate: 90 });
  assert.equal(unturned.rotation(), 0);
  const demo = page({ manifest: { display_rotate: 270 } });
  demo.board('cyd', { display_rotate: 90 });
  assert.equal(demo.rotation(), 90);
});

test('a board message without the field starts as before', () => {
  const rotation = (name, options) => { const p = page(options); p.board(name); return p.rotation(); };
  assert.equal(rotation('cyd'), 0);
  assert.equal(rotation('ttgo-tdisplay'), 270);
  assert.equal(rotation('cyd', { manifest: { display_rotate: 90 } }), 90);
  assert.equal(rotation('cyd', { manifest: {} }), 0);
  assert.equal(rotation('ttgo-tdisplay', { search: '?rotate=90' }), 90);
});

test('the page turns the panel\'s frame once and sends its touches in panel coordinates', () => {
  // The top left of the view of a 320x480 panel, and the panel's point under it.
  for (const [degrees, size, x, y] of [[0, [320, 480], 0, 0], [90, [480, 320], 0, 479], [180, [320, 480], 319, 479], [270, [480, 320], 319, 0]]) {
    const p = page();
    p.board('cyd', { display_rotate: degrees });
    p.frame(320, 480);
    assert.deepEqual([p.canvas.width, p.canvas.height], size, `${degrees}`);
    p.press(0, 0);
    assert.deepEqual(p.messages, [{ t: 'touch', x, y, down: 1 }, { t: 'touch', x, y, down: 0 }], `${degrees}`);
  }
});
