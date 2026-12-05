import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../web/cardputer-input.js', import.meta.url), 'utf8');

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
  context.installCardputerInput(panel, message => messages.push({...message}));
  const box = panel.children[0];
  const dispatch = (target, name, fields = {}) => target.dispatchEvent(
    Object.assign(new Event(name, {cancelable: true}), fields));
  return {
    messages, window, box, dispatch,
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

const touch = (x, y, down) => ({t: 'touch', x: 256 + x, y, down});
const g0 = v => ({t: 'btn', pin: 0, v});

test('modifier, repeat and overlapping pointer inputs keep physical key state', () => {
  const p = keyboard();
  p.keyDown('CapsLock');
  p.keyDown('KeyA');
  p.keyDown('KeyA', {repeat: true});
  p.dispatch(p.button(2, 2), 'pointerdown', {button: 0, pointerId: 1});
  p.keyUp('KeyA');
  assert.deepEqual(p.messages, [touch(0, 2, 1), touch(2, 2, 1)]);
  p.dispatch(p.button(2, 2), 'pointercancel', {pointerId: 1});
  p.dispatch(p.button(2, 2), 'lostpointercapture', {pointerId: 1});
  p.keyUp('CapsLock');
  assert.deepEqual(p.messages, [touch(0, 2, 1), touch(2, 2, 1), touch(2, 2, 0), touch(0, 2, 0)]);
});

test('window blur releases both keyboard and pointer input', () => {
  const p = keyboard();
  p.keyDown('ShiftRight');
  p.dispatch(p.button(2, 2), 'pointerdown', {button: 0, pointerId: 1});
  p.dispatch(p.window, 'blur');
  p.keyUp('ShiftRight');
  p.dispatch(p.button(2, 2), 'pointerup', {pointerId: 1});
  assert.deepEqual(p.messages, [touch(1, 2, 1), touch(2, 2, 1), touch(1, 2, 0), touch(2, 2, 0)]);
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
