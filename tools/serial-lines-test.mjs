import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
function log() {
  const lines = [], clear = {};
  const context = vm.createContext({ lines, $: () => clear, render() {} });
  vm.runInContext(html.slice(html.indexOf('function editLine('), html.indexOf('let link = null')), context);
  vm.runInContext(html.split('\n').find(line => line.startsWith("$('#clear').onclick")), context);
  return { add: context.addSerial, clear: clear.onclick, text: () => lines.map(l => l.text) };
}

test('plain console edits completed lines the same way across every split', () => {
  const data = 'ab\bc\r\nold\rnew\nplain\n\x1b[31mred\x1b[0m\n';
  for (let i = 0; i <= data.length; i++) {
    const page = log();
    page.add('usb', data.slice(0, i));
    page.add('usb', data.slice(i));
    assert.deepEqual(page.text(), ['ac', 'new', 'plain', 'red'], 'split at ' + i);
  }
});

test('Clear discards the partial line on every source', () => {
  const page = log();
  page.add('usb', 'history\npartial');
  page.add('uart0', 'prompt> ');
  page.clear();
  page.add('uart0', 'first\n');
  page.add('usb', 'second\n');
  assert.deepEqual(page.text(), ['first', 'second']);
});
