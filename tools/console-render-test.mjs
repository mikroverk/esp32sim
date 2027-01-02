import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
function page() {
  const frames = new Map(), lines = [];
  let count = 0, text = '', id = 0;
  const con = { set textContent(s) { count++; text = s; }, appendChild(node) { text += node.textContent; } };
  const ctx = vm.createContext({
    lines, con, view: 'usb', keySrc: () => ctx.view === 'usb' ? 'usb' : 'uart0',
    document: { createElement: () => ({}) },
    requestAnimationFrame(fn) { frames.set(++id, fn); return id; },
    cancelAnimationFrame(key) { frames.delete(key); },
  });
  vm.runInContext(html.slice(html.indexOf('function showTerm('), html.indexOf('let link = null')), ctx);
  return { add: ctx.addSerial, show(view) { ctx.view = view; ctx.render(); },
    flush() { const pending = [...frames.values()]; frames.clear(); for (const fn of pending) fn(); },
    count: () => count, text: () => text };
}

test('serial bursts draw once and an immediate tab change consumes pending work', () => {
  const p = page();
  p.add('usb', 'a\n'); p.add('usb', 'b\n'); p.flush();
  assert.equal(p.count(), 1);
  assert.equal(p.text(), 'a\nb\n');
  p.add('uart0', 'hidden\n'); p.flush();
  assert.equal(p.count(), 1);
  p.add('usb', 'c\n'); p.show('uart0'); p.flush();
  assert.equal(p.count(), 2);
  assert.equal(p.text(), 'hidden\n');
  p.show('all');
  assert.equal(p.text(), '[usb] a\n[usb] b\n[uart0] hidden\n[usb] c\n');
});

test('a hidden source can evict visible history and combined tabs show both sources', () => {
  const p = page();
  p.add('usb', 'old\n'); p.flush();
  p.add('uart0', 'x\n'.repeat(2000)); p.flush();
  assert.equal(p.text(), '');
  p.show('uart0+c6'); p.add('c6', 'peer\n'); p.flush();
  assert.ok(p.text().endsWith('[p4] x\n[c6] peer\n'));
  p.show('term'); p.add('usb', 'other\n'); p.flush();
  assert.equal(p.count(), 4);
});
