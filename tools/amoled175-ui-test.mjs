import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
const row = html.match(/<div class="row" id="amoled175buttons"[^>]*>(.*?)<\/div>/s)[1];

// The page's handlers for the board row, run against stand-ins for its elements.
function controls() {
  const fields = { '#amoled175usb': { checked: false }, '#amoled175bat': { checked: true }, '#amoled175mv': { value: '3900' }, '#amoled175pct': { value: '60' } };
  const buttons = [...row.matchAll(/<span class="boardbtn" data-(pin|power)="([^"]+)">([^<]+)/g)].map(([, kind, value, label]) => {
    const classes = new Set();
    return { dataset: { [kind]: value }, label, classList: {
      contains: name => classes.has(name),
      toggle(name, on) { if (on) classes.add(name); else classes.delete(name); },
    } };
  });
  const messages = [], timers = [];
  const context = vm.createContext({
    $: id => fields[id], document: { querySelectorAll: () => buttons }, performance: { now: () => 0 },
    send: message => messages.push(JSON.stringify(message)), setTimeout: callback => timers.push(callback), clearTimeout: id => { delete timers[id - 1]; },
  });
  vm.runInContext(html.slice(html.indexOf('const powerNumber'), html.indexOf('function turn(d)')), context);
  return { fields, buttons, messages, timers };
}

test('the row has the fields its handlers use, at the board\'s default battery', () => {
  for (const id of ['amoled175usb', 'amoled175bat', 'amoled175mv', 'amoled175pct']) assert.match(row, new RegExp(`id="${id}"`));
  assert.match(row, /id="amoled175usb">/, 'USB power starts out');
  assert.match(row, /id="amoled175bat" checked>/, 'the battery starts in');
  assert.match(row, /id="amoled175mv" value="3900"/);
  assert.match(row, /id="amoled175pct" value="60"/);
});

test('PWR is a power input and BOOT stays a GPIO button', () => {
  const { buttons, messages, timers } = controls();
  assert.deepEqual(buttons.map(b => b.label), ['BOOT (GPIO 0)', 'PWR']);
  for (const button of buttons) { button.onmousedown(); button.onmouseup(); }
  timers.forEach(callback => callback());
  assert.deepEqual(messages, [
    '{"t":"btn","pin":0,"v":1}', '{"t":"power","input":"key 1"}',
    '{"t":"btn","pin":0,"v":0}', '{"t":"power","input":"key 0"}',
  ]);
});

test('USB power and the battery fields send the words of the script\'s power', () => {
  const { fields, messages } = controls();
  fields['#amoled175usb'].checked = true; fields['#amoled175usb'].onchange();
  fields['#amoled175usb'].checked = false; fields['#amoled175usb'].onchange();
  fields['#amoled175mv'].value = '4100'; fields['#amoled175mv'].onchange();
  fields['#amoled175pct'].value = '87.6'; fields['#amoled175pct'].onchange();
  // What the emulator would refuse is brought into range here.
  fields['#amoled175mv'].value = '99999'; fields['#amoled175pct'].value = '-3'; fields['#amoled175pct'].onchange();
  fields['#amoled175mv'].value = ''; fields['#amoled175pct'].value = 'x'; fields['#amoled175mv'].onchange();
  fields['#amoled175bat'].checked = false; fields['#amoled175bat'].onchange();
  assert.deepEqual(messages.map(m => JSON.parse(m)), ['usb 1', 'usb 0', 'battery 4100 60', 'battery 4100 88', 'battery 8191 0', 'battery 0 0', 'battery none'].map(input => ({ t: 'power', input })));
});

test('a second press cancels only its own delayed release', () => {
  const { buttons: [boot, power], messages, timers } = controls();
  boot.onmousedown(); boot.onmouseup();
  power.onmousedown(); power.onmouseleave();
  boot.onmousedown();
  timers.forEach(callback => callback());
  assert.deepEqual(messages, ['{"t":"btn","pin":0,"v":1}', '{"t":"power","input":"key 1"}', '{"t":"power","input":"key 0"}']);
  boot.onmouseup();
  timers.at(-1)();
  assert.equal(messages.at(-1), '{"t":"btn","pin":0,"v":0}');
  assert.equal(messages.length, 4);
});
