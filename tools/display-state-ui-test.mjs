// The page's CO5300 display state (web/run.html) against the `stat` messages the emulator sends:
// each carries `display` [on, sleeping, brightness] on a board whose panel has one. The page
// captions it in the panel's header and dims the shown canvas by the brightness value; the frames
// themselves are untouched.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');

function page() {
  const elements = new Map();
  const element = id => {
    if (!elements.has(id)) elements.set(id, { style: {}, textContent: '', classList: { toggle() {} } });
    return elements.get(id);
  };
  const context = vm.createContext({
    $: element, window: { dispatchEvent() {} }, CustomEvent: class {},
    document: { body: element('body'), querySelector: element },
    URLSearchParams, location: { search: '' }, ArrayBuffer,
    boardName: null, lcdRotation: 0, PANEL_ROTATE: {},
    setLcdRotation() {}, lineHint() { return ''; },
  });
  vm.runInContext(html.slice(html.indexOf('function syncTitle()'), html.indexOf('function setEmulatorStatus')), context);
  return {
    element,
    stat(display) {
      const m = { t: 'stat', time: 1.5, insns: 1e6, frames: 3, behind: 0, resyncs: 0, speed: 1, cam: 0, gpio_in: '0' };
      if (display !== undefined) m.display = display;
      context.data = JSON.stringify(m);
      vm.runInContext('handleMessage(data)', context);
    },
    caption: () => element('#lcdstate').textContent,
    filter: () => element('#lcd').style.filter,
  };
}

test('the panel header has a place for the display state', () => {
  const header = html.match(/<div class="card" id="lcdpanel"[^>]*>\s*<div class="row">(.*?)<\/div>/s)[1];
  assert.match(header, /<span class="st" id="lcdstat">[^<]*<\/span><span class="st" id="lcdstate"><\/span>/);
});

test('a stat with the display state captions it and dims the panel by its brightness', () => {
  const p = page();
  p.stat([1, 0, 128]);
  assert.equal(p.caption(), 'display on · awake · brightness 128');
  assert.equal(p.filter(), 'brightness(0.502)');
  assert.match(p.element('#stat').textContent, /^t = 1\.50 s/, 'the rest of the stat line is as before');
  p.stat([1, 0, 255]);
  assert.equal(p.caption(), 'display on · awake · brightness 255');
  assert.equal(p.filter(), '', 'full brightness is the picture as sent');
  p.stat([0, 1, 0]);
  assert.equal(p.caption(), 'display off · asleep · brightness 0');
  assert.equal(p.filter(), 'brightness(0)');
  p.stat([1, 1, 200]);
  assert.equal(p.caption(), 'display on · asleep · brightness 200');
});

test('a stat without the field clears the caption and the dimming', () => {
  const p = page();
  p.stat([1, 0, 64]);
  assert.equal(p.filter(), 'brightness(0.251)');
  p.stat();
  assert.equal(p.caption(), '');
  assert.equal(p.filter(), '', 'another board, or a new machine, starts undimmed');
  p.stat([1, 0]);
  assert.equal(p.caption(), '', 'a malformed field is no state');
});

test('an unchanged state leaves the header alone', () => {
  const p = page();
  p.stat([1, 0, 128]);
  p.element('#lcdstate').textContent = 'touched';
  p.stat([1, 0, 128]);
  assert.equal(p.caption(), 'touched', 'fifty stats a second rewrite nothing while the state holds');
  p.stat([1, 0, 127]);
  assert.equal(p.caption(), 'display on · awake · brightness 127');
});
