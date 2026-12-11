import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../web/run.html', import.meta.url), 'utf8');
const emu = readFileSync(new URL('../web/emu.js', import.meta.url), 'utf8');
const workbench = readFileSync(new URL('../web/workbench.js', import.meta.url), 'utf8');

test('wroom32 is in emu.js selector, defaults to 4 MB flash / 0 MB PSRAM, and resolves ECO3 ROM', () => {
  const options = emu.match(/<select id="fw_board">(.*?)<\/select>/s)[1];
  assert.match(options, /<option>wroom32<\/option>/);
  const ctx = vm.createContext({ $: () => ({ onchange: null }) });
  vm.runInContext(
    emu.slice(emu.indexOf('const MEMORY ='), emu.indexOf('const readFile =')) +
    '\nglobalThis.mem = MEMORY.wroom32; globalThis.rom1 = romFor("wroom32"); globalThis.rom2 = romFor("esp32-wroom-32");',
    ctx,
  );
  assert.deepEqual(JSON.parse(JSON.stringify(ctx.mem)), [4, 0]);
  assert.equal(ctx.rom1, 'esp32_rev300_rom.elf');
  assert.equal(ctx.rom2, 'esp32_rev300_rom.elf');
});

test('wroom32 workbench metadata and cliCommand omit --tft-png', () => {
  const ctx = vm.createContext({});
  vm.runInContext(
    workbench.slice(workbench.indexOf('const BOARD ='), workbench.indexOf('function addRailSection')) +
    '\nglobalThis.spec = BOARD.wroom32; globalThis.chip1 = CHIP.wroom32; globalThis.chip2 = CHIP["esp32-wroom-32"]; globalThis.cliCommand = cliCommand;',
    ctx,
  );
  assert.equal(ctx.spec.soc, 'ESP32-D0WDQ6 rev 3');
  assert.equal(ctx.spec.board, 'Espressif ESP32-WROOM-32');
  assert.equal(ctx.chip1, 'esp32');
  assert.equal(ctx.chip2, 'esp32');
  for (const name of ['wroom32', 'esp32-wroom-32']) {
    const cmd = ctx.cliCommand('at', { files: { flash: 'factory_WROOM-32.bin' }, flash_mb: 4, seconds: 5 }, name);
    assert.match(cmd, /--chip esp32/);
    assert.match(cmd, new RegExp(`--board ${name}`));
    assert.doesNotMatch(cmd, /--tft-png/);
  }
});

test('wroom32 board announcement sets bare layout, header title, and UART0/term tab', () => {
  for (const terminal of [false, true]) {
    const clicked = [];
    const bareToggles = [];
    const elements = new Map();
    const element = id => {
      if (!elements.has(id)) {
        elements.set(id, {
          style: { display: 'none' },
          textContent: '',
          click() { clicked.push(id); },
          classList: { toggle(cls, on) { if (cls === 'bare') bareToggles.push(on); } },
        });
      }
      return elements.get(id);
    };
    const context = vm.createContext({
      $: element,
      window: { dispatchEvent() {}, EmuLink: { terminal } },
      CustomEvent: class {},
      document: { body: element('body'), querySelector: element, title: '' },
      URLSearchParams,
      location: { search: '' },
      ArrayBuffer,
      boardName: null,
      lcdRotation: 0,
      PANEL_ROTATE: {},
      setLcdRotation() {},
      lineHint() { return ''; },
    });
    vm.runInContext(html.slice(html.indexOf('const PANEL_TEXT'), html.indexOf('const PANEL_ROTATE')), context);
    vm.runInContext(html.slice(html.indexOf('function syncTitle()'), html.indexOf('function setEmulatorStatus')), context);
    context.data = JSON.stringify({ t: 'board', name: 'wroom32', chip: 'esp32' });
    vm.runInContext('handleMessage(data)', context);
    assert.equal(element('h1').textContent, 'ESP32 emulator — Espressif ESP32‑WROOM‑32');
    assert.equal(context.document.title, 'ESP32 emulator — Espressif ESP32‑WROOM‑32');
    assert.deepEqual(bareToggles, [true]);
    assert.equal(element('#lcdpanel').style.display, 'none');
    assert.deepEqual(clicked, [`.tabs button[data-src="${terminal ? 'term' : 'uart0'}"]`]);
  }
});
