import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../web/cardputer-input.js', import.meta.url), 'utf8');
const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
const emu = readFileSync(new URL('../web/emu.js', import.meta.url), 'utf8');
const workbench = readFileSync(new URL('../web/workbench.js', import.meta.url), 'utf8');

class Element extends EventTarget {
  children = [];
  style = {};
  append(child) { this.children.push(child); }
  setAttribute() {}
  setPointerCapture() {}
  focus() {}
  querySelector(selector) { return this.children.find(el => '.' + el.className === selector); }
}

function keyboard() {
  let clock = 0, nextTimer = 0;
  const timers = new Map(), messages = [], window = new EventTarget(), panel = new Element();
  const context = {
    window, document: {createElement: () => new Element()}, performance: {now: () => clock},
    setTimeout(callback, delay) {
      const id = ++nextTimer;
      timers.set(id, {callback, at: clock + delay});
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
  };
  vm.runInNewContext(source, context);
  const controls = context.installCardputerInput(panel, message => messages.push({...message}));
  const box = panel.children[0];
  const dispatch = (target, name, fields = {}) => target.dispatchEvent(
    Object.assign(new Event(name, {cancelable: true}), fields));
  return {
    messages, window, box, dispatch, controls,
    button(x, y) { return box.children[y + 1].children[x]; },
    g0: box.children.at(-1),
    keyDown(code, fields) { dispatch(box, 'keydown', {code, ...fields}); },
    keyUp(code) { dispatch(window, 'keyup', {code}); },
    advance(ms) {
      const end = clock + ms;
      while (true) {
        const next = [...timers].filter(([, timer]) => timer.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
        if (!next) break;
        const [id, timer] = next;
        clock = timer.at;
        timers.delete(id);
        timer.callback();
      }
      clock = end;
    },
  };
}

const keypad = (key, down) => ({t: 'keypad', key, down});
const g0 = v => ({t: 'btn', pin: 0, v});

test('modifier, repeat and overlapping pointer inputs keep physical key state', () => {
  const p = keyboard();
  p.keyDown('CapsLock');
  p.keyDown('KeyA');
  p.keyDown('KeyA', {repeat: true});
  p.dispatch(p.button(2, 2), 'pointerdown', {button: 0, pointerId: 1});
  p.keyUp('KeyA');
  assert.deepEqual(p.messages, [keypad('Fn', 1), keypad('A', 1)]);
  p.dispatch(p.button(2, 2), 'pointercancel', {pointerId: 1});
  p.dispatch(p.button(2, 2), 'lostpointercapture', {pointerId: 1});
  p.keyUp('CapsLock');
  assert.deepEqual(p.messages, [keypad('Fn', 1), keypad('A', 1), keypad('A', 0), keypad('Fn', 0)]);
});

test('a punctuation key sends its physical label on both edges', () => {
  const p = keyboard();
  p.keyDown('Backslash');
  p.keyUp('Backslash');
  assert.deepEqual(p.messages, [keypad('\\', 1), keypad('\\', 0)]);
});

test('window blur releases both keyboard and pointer input', () => {
  const p = keyboard();
  p.keyDown('ShiftRight');
  p.dispatch(p.button(2, 2), 'pointerdown', {button: 0, pointerId: 1});
  p.dispatch(p.window, 'blur');
  p.keyUp('ShiftRight');
  p.dispatch(p.button(2, 2), 'pointerup', {pointerId: 1});
  assert.deepEqual(p.messages, [keypad('Aa', 1), keypad('A', 1), keypad('Aa', 0), keypad('A', 0)]);
});

test('an accessible G0 click survives firmware debounce and a re-press extends the hold', () => {
  const p = keyboard();
  p.dispatch(p.g0, 'click', {detail: 0});
  p.advance(59);
  assert.deepEqual(p.messages, [g0(1)]);
  p.dispatch(p.g0, 'pointerdown', {button: 0, pointerId: 1});
  p.advance(20);
  assert.deepEqual(p.messages, [g0(1)]);
  p.dispatch(p.g0, 'pointerup', {pointerId: 1});
  assert.deepEqual(p.messages, [g0(1), g0(0)]);
  p.dispatch(p.g0, 'click', {detail: 0});
  p.advance(60);
  assert.deepEqual(p.messages, [g0(1), g0(0), g0(1), g0(0)]);
});


test('disabling the keyboard releases both held and debouncing inputs', () => {
  const p = keyboard();
  p.keyDown('KeyA');
  p.dispatch(p.g0, 'click', {detail: 0});
  p.controls.setActive(false, true);
  assert.equal(p.box.hidden, true);
  assert.deepEqual(p.messages, [keypad('A', 1), g0(1), keypad('A', 0), g0(0)]);

  p.advance(60);
  p.keyUp('KeyA');
  p.keyDown('KeyB');
  p.dispatch(p.g0, 'click', {detail: 0});
  assert.equal(p.messages.length, 4);
  p.controls.setActive(true);
  assert.equal(p.box.hidden, false);
  p.keyDown('KeyA');
  p.keyUp('KeyA');
  assert.deepEqual(p.messages.slice(-2), [keypad('A', 1), keypad('A', 0)]);
});

test('clearing input after board replacement does not send stale events', () => {
  const p = keyboard();
  p.keyDown('KeyA');
  p.dispatch(p.g0, 'click', {detail: 0});
  p.controls.setActive(false);
  p.advance(60);
  p.keyUp('KeyA');
  assert.deepEqual(p.messages, [keypad('A', 1), g0(1)]);
});

test('Cardputer ADV is selectable with its own memory and machine description', () => {
  assert.match(emu, /<option value="cardputer-adv">Cardputer ADV<\/option>/);
  const context = vm.createContext({});
  vm.runInContext(emu.slice(emu.indexOf('const MEMORY ='), emu.indexOf("$('fw_board').onchange"))
    + "\nglobalThis.memory = MEMORY['cardputer-adv'];", context);
  assert.deepEqual(Array.from(context.memory), [8, 0]);
  vm.runInContext(workbench.slice(workbench.indexOf('const BOARD ='), workbench.indexOf('const HINTS ='))
    + "\nglobalThis.spec = BOARD['cardputer-adv'];", context);
  assert.equal(context.spec.board, 'M5Stack Cardputer ADV');
  assert.match(context.spec.peripherals, /ST7789V2 240×135.*TCA8418.*ES8311.*BMI270/);
});

test('board replacement hides Cardputer controls and preserves the selected console', () => {
  const elements = new Map(), active = [], consoles = [], window = new EventTarget();
  window.EmuLink = { console: 'usb' };
  const element = id => {
    if (!elements.has(id)) {
      elements.set(id, {
        style: {}, textContent: '', classList: { toggle() {} },
        click() { consoles.push(id); },
      });
    }
    return elements.get(id);
  };
  const context = vm.createContext({
    $: element, window, Event, CustomEvent: class extends Event {},
    document: { body: element('body'), querySelector: element },
    URLSearchParams, location: { search: '' }, ArrayBuffer,
    boardName: null, lcdRotation: 0, lcdRaw: {width: 240}, PANEL_ROTATE: {},
    setLcdRotation() {}, lineHint() {}, send() {},
    installCardputerInput() {
      return { setActive(enabled, notify) { active.push([enabled, notify]); } };
    },
  });
  element('#lcdstat').textContent = 'default panel';
  const hooks = html.indexOf('let cardputerInput;');
  vm.runInContext(html.slice(hooks, html.indexOf('\n', html.indexOf('esp32sim-board-replacing', hooks))), context);
  vm.runInContext(emu.slice(emu.indexOf('  function replaceBoard('), emu.indexOf('  async function boot('))
    + '\nlet started = true;', context);
  vm.runInContext(html.slice(html.indexOf('function syncTitle()'), html.indexOf('function setEmulatorStatus')), context);
  const announce = name => {
    context.data = JSON.stringify({t: 'board', name});
    vm.runInContext('handleMessage(data)', context);
  };

  announce('cardputer-adv');
  assert.deepEqual(consoles, ['.tabs button[data-src="usb"]']);
  assert.deepEqual(active, [[true, undefined]]);
  vm.runInContext('replaceBoard({})', context);
  assert.deepEqual(active.at(-1), [false, true]);
  assert.equal(element('#lcdpanel').style.display, 'none');
  announce('esp32c3');
  assert.deepEqual(active.at(-1), [false, undefined]);
  assert.equal(element('#lcdpanel').style.display, 'none');
  assert.equal(element('#lcdstat').textContent, 'default panel');
  assert.equal(element('#lcd').width, 0);
  assert.equal(context.lcdRaw.width, 0);
  assert.equal(element('#lcd').style.width, '');
  announce('cardputer-adv');
  assert.deepEqual(active.at(-1), [true, undefined]);
  assert.equal(consoles.at(-1), '.tabs button[data-src="uart0"]');
  announce('waveshare-lcd4b');
  assert.equal(element('#lcdpanel').style.display, '');
  assert.equal(element('#lcdstat').textContent, 'default panel');
});

test("ORRERY's guide names every key of the keyboard, and its manifest loads it", () => {
  const guide = readFileSync(new URL('../web/guides/orrery.js', import.meta.url), 'utf8');
  const context = vm.createContext({});
  vm.runInContext(guide.slice(guide.indexOf('const KEYS ='), guide.indexOf('  // [name, keys that open it')) + '\nglobalThis.keys = Object.keys(KEYS);', context);
  const labels = keyboard().box.children.slice(1, 5).flatMap(row => row.children.map(key => key.textContent));
  assert.equal(labels.length, 56);
  assert.deepEqual([...context.keys].sort(), [...labels].sort());
  const manifest = JSON.parse(readFileSync(new URL('../web/wasm/fw/orrery.json', import.meta.url), 'utf8'));
  assert.equal(manifest.guide, 'guides/orrery.js');
  assert.match(emu, /man\.guide/);
});

test("ORRERY's guide plays the Cardputer's keys from the bare page and leaves the browser its own", () => {
  const listeners = {}, body = {}, sent = [];
  const keys = { focus() {}, dispatchEvent(e) { sent.push(e.code); return !['KeyZ', 'Digit1'].includes(e.code); } };   // false: the keyboard took it
  const document = { body, documentElement: {}, querySelector: s => s === '.cardputer-keys' ? keys : {} };
  vm.runInNewContext(readFileSync(new URL('../web/guides/orrery.js', import.meta.url), 'utf8'), {
    document, window: { addEventListener: (type, f) => { listeners[type] = f; } }, performance, setTimeout,
    MutationObserver: class { observe() {} }, KeyboardEvent: class { constructor(type, init) { Object.assign(this, init); } },
  });
  const press = (code, target, more = {}) => {
    const e = { code, target, prevented: false, stopped: false, preventDefault() { this.prevented = true; }, stopImmediatePropagation() { this.stopped = true; }, ...more };
    sent.length = 0; listeners.keydown(e); return e;
  };
  assert.equal(press('KeyZ', body).prevented, true);
  for (const code of ['F5', 'F12', 'PageDown', 'ArrowDown']) assert.equal(press(code, body).prevented, false, code);
  for (const target of [body, keys]) {   // Ctrl+R: neither played nor kept from the browser
    const e = press('KeyR', target, { ctrlKey: true });
    assert.deepEqual([e.prevented, e.stopped, sent.length], [false, true, 0]);
  }
  assert.equal(press('Digit1', body, { ctrlKey: true, altKey: true }).prevented, true);   // AltGr is the Opt key
});
