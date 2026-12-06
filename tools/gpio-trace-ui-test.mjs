// The page's GPIO trace panel (web/gpiotrace.js) against the messages the emulator sends: it shows
// what the emulator says (each `stat` carries the trace's state), draws each edge once by its
// sequence number, counts what it did not get, and drops what it drew when the generation changes.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../web/gpiotrace.js', import.meta.url), 'utf8');

function page() {
  const elements = new Map(), sent = [], labels = [], saved = [];
  const ctx = { fillRect() { labels.length = 0; }, fillText(text) { labels.push(text); }, beginPath() {}, moveTo() {}, lineTo() {}, stroke() {} };
  const element = id => {
    if (!elements.has(id)) elements.set(id, { id, style: {}, textContent: '', value: '', disabled: false, width: 640, height: 120, getContext: () => ctx, appendChild() {} });
    return elements.get(id);
  };
  let blob = '';
  const context = {
    window: { send: o => sent.push(o) },
    document: {
      readyState: 'complete', getElementById: element, querySelector: () => element('right'), body: element('body'),
      createElement: tag => tag === 'a' ? { click() { saved.push({ name: this.download, text: blob }); } } : element('card'),
    },
    URL: { createObjectURL: b => { blob = b.text; return 'blob:'; }, revokeObjectURL() {} },
    Blob: class { constructor(parts) { this.text = parts.join(''); } },
    setTimeout: () => 0,
  };
  vm.runInNewContext(source, context);
  const trace = context.window.GpioTrace;
  const edgesMessage = (gen, first, edges, counts = {}) => trace.message({ t: 'gpio_trace', gen, on: 1, cap: 64, len: edges.length, total: first + edges.length, dropped: 0, late: 0, first, edges, ...counts });
  const plain = v => JSON.parse(JSON.stringify(v));   // the page's objects are of another realm
  return {
    trace, edgesMessage, sent: () => plain(sent), labels: () => plain(labels), saved: () => plain(saved),
    stat: () => element('gpiotracestat').textContent,
    color: () => element('gpiotracestat').style.color,
    button: () => element('gpiotracestart').textContent,
    saveEnabled: () => !element('gpiotracevcd').disabled,
    type(pins, cap) { element('gpiotracepins').value = pins; element('gpiotracecap').value = cap; },
    click(id) { element(id).onclick(); },
  };
}

test('a start sends what was typed, and the emulator’s answer turns the button into stop', () => {
  const p = page();
  assert.equal(p.stat(), 'off');
  assert.equal(p.saveEnabled(), false);
  p.type('0 11', '99999999999');
  p.click('gpiotracestart');
  assert.deepEqual(p.sent(), [{ t: 'gpio_trace', cmd: 'start', cap: '99999999999', pins: '0 11' }]);
  assert.equal(p.button(), 'start', 'nothing changes until the emulator says so');
  p.edgesMessage(5, 0, []);
  assert.equal(p.button(), 'stop');
  assert.equal(p.saveEnabled(), true);
  assert.equal(p.stat(), 'on · 0/64 held · 0 recorded · 0 dropped');
});

test('each edge is drawn once by its sequence number, and what the page did not get is counted', () => {
  const p = page();
  p.edgesMessage(5, 0, [[1, 0, 1], [2, 0, 0], [3, 0, 1]]);
  p.edgesMessage(5, 2, [[3, 0, 1], [4, 0, 0]], { len: 4 });   // the third again, and a new one
  assert.equal(p.stat(), 'on · 4/64 held · 4 recorded · 0 dropped', 'four edges, none missing');
  p.edgesMessage(5, 10, [[11, 0, 1]], { len: 11 });   // 4..9 never came
  assert.equal(p.stat(), 'on · 11/64 held · 11 recorded · 0 dropped · 6 not drawn');
  const late = page();   // a page that joins with edge 7
  late.edgesMessage(5, 7, [[8, 0, 1]]);
  assert.equal(late.stat(), 'on · 1/64 held · 8 recorded · 0 dropped · 7 not drawn');
});

test('another generation (a start from another tab, or a new machine) clears what was drawn', () => {
  const p = page();
  p.edgesMessage(5, 0, [[1, 0, 1], [2, 11, 0]]);
  assert.deepEqual(p.labels(), ['gpio0', 'gpio11']);
  p.edgesMessage(6, 0, [[9, 3, 1]]);
  assert.deepEqual(p.labels(), ['gpio3'], 'no wave of the old trace');
  assert.equal(p.stat(), 'on · 1/64 held · 1 recorded · 0 dropped');
  p.trace.stat([7, 1, 16, 0, 0, 0, 0]);   // a stat names a newer one before its first edges come
  assert.deepEqual(p.labels(), []);
  assert.equal(p.stat(), 'on · 0/16 held · 0 recorded · 0 dropped');
});

test('a stat recovers a lost stop and a lost start, and no field means no trace', () => {
  const p = page();
  p.edgesMessage(5, 0, [[1, 0, 1]]);
  p.click('gpiotracestart');
  p.click('gpiotracestart');   // stop, stop: each is sent, the emulator answers each
  assert.deepEqual(p.sent().map(m => m.cmd), ['stop', 'stop']);
  p.trace.stat([5, 0, 64, 10, 12, 2, 1]);   // both answers lost: the next stat says it stopped
  assert.equal(p.button(), 'start');
  assert.equal(p.stat(), 'stopped · 10/64 held · 12 recorded · 2 dropped · 1 late · 11 not drawn');
  assert.equal(p.color(), '#f66');
  p.trace.stat([5, 1, 64, 10, 12, 2, 1]);   // another tab's start was lost: the stat says on
  assert.equal(p.button(), 'stop');
  p.trace.stat(undefined);   // a new machine without a trace
  assert.equal(p.stat(), 'off');
  assert.equal(p.button(), 'start');
  assert.equal(p.saveEnabled(), false);
});

test('a reconnect forgets the trace until the emulator says what it has, even the same generation', () => {
  const p = page();
  p.edgesMessage(1, 0, [[1, 0, 1], [2, 0, 0]]);
  p.trace.forget();
  assert.equal(p.stat(), 'off');
  p.edgesMessage(1, 0, [[5, 4, 1]]);   // a restarted emulator numbers its generations from 1 again
  assert.deepEqual(p.labels(), ['gpio4']);
  assert.equal(p.stat(), 'on · 1/64 held · 1 recorded · 0 dropped');
});

test('a refused start shows the reason until the next command; the VCD is saved as sent', () => {
  const p = page();
  p.trace.message({ t: 'gpio_trace_error', error: 'pins: 99 is not a GPIO of this chip' });
  assert.equal(p.stat(), 'off · ⚠ pins: 99 is not a GPIO of this chip');
  assert.equal(p.color(), '#f66');
  p.click('gpiotracestart');
  assert.equal(p.stat(), 'off');
  p.trace.message({ t: 'gpio_trace_vcd', gen: 3, total: 1, dropped: 0, late: 0, vcd: '$comment x $end\n' });
  assert.deepEqual(p.saved(), [{ name: 'gpio-trace.vcd', text: '$comment x $end\n' }]);
});
