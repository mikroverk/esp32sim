import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
const handlers = html.slice(html.indexOf('function turn(d)'), html.indexOf('// ---- keyboard on the console'));
const cap = { target: { closest: s => s === '.cap' }, clientX: 30 };
const ring = { target: { closest: () => false }, clientX: 0 };
const space = { ...ring, key: ' ', preventDefault() {} };
const input = { ...space, target: { closest: s => s.includes('input') } };

function page() {
  const knob = { addEventListener() {} }, mark = { style: {} }, events = {}, sent = [];
  const window = { addEventListener(type, fn) { events[type] = fn; } };
  vm.runInNewContext(handlers, {
    window, boardName: 'atech14', knobAngle: 0, $: id => id === '#knob' ? knob : mark,
    send(m) { sent.push(m.t === 'knobpress' ? m.v : m.t); },
  });
  return { knob, window, events, sent };
}

test('Atech cap releases outside, a rotation ending on the cap only turns', () => {
  const { knob, window, sent } = page();
  knob.onmousedown(cap);
  window.onmouseup(ring);
  assert.deepEqual(sent, [1, 0]);
  knob.onmousedown(ring);
  window.onmousemove(cap);
  window.onmouseup(cap);
  assert.deepEqual(sent, [1, 0, 'knob']);
});

test('Space releases after focus moves, typing in an input leaves the switch alone', () => {
  const { window, sent } = page();
  window.onkeydown(space);
  window.onkeyup(input);
  assert.deepEqual(sent, [1, 0]);
  window.onkeydown(input);
  window.onkeyup(space);
  assert.deepEqual(sent, [1, 0]);
});

test('Space repeats and a simultaneous mouse press share one switch', () => {
  const { knob, window, sent } = page();
  window.onkeydown(space);
  window.onkeydown({ ...space, repeat: true });
  knob.onmousedown(cap);
  window.onkeyup(space);
  assert.deepEqual(sent, [1]);
  window.onmouseup(cap);
  assert.deepEqual(sent, [1, 0]);
});

for (const event of ['blur', 'esp32sim-board-replacing']) {
  test(event + ' releases the switch once and cancels a drag', () => {
    const { knob, window, events, sent } = page();
    window.onkeydown(space);
    knob.onmousedown(ring);
    events[event]();
    window.onmousemove(cap);
    window.onkeyup(space);
    window.onmouseup(cap);
    assert.deepEqual(sent, [1, 0]);
  });
}
