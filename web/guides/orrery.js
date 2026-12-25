// Instructions for the ORRERY demo (wasm/fw/orrery.json, its `guide`): names on the Cardputer's keys, a start in four
// steps, and what every page's knobs do.
(() => {
  // key: [what it does, group]. The same as the firmware's main/keymap.c.
  const KEYS = {
    '`': ['SAVE', 'go'], '1': ['KNOB1 +', 'knob'], '2': ['KNOB2 +', 'knob'], '3': ['KNOB3 +', 'knob'], '4': ['KNOB4 +', 'knob'],
    '5': ['SELECT +', 'sel'], '6': ['ALGO +', 'sel'], '7': ['SCENE +', 'scene'], '8': ['ARP', 'go'], '-': ['OCT −', 'go'], Del: ['OCT +', 'go'],
    Tab: ['STRINGS', 'page'], Q: ['KNOB1 −', 'knob'], W: ['KNOB2 −', 'knob'], E: ['KNOB3 −', 'knob'], R: ['KNOB4 −', 'knob'],
    T: ['SELECT −', 'sel'], Y: ['ALGO −', 'sel'], U: ['SCENE −', 'scene'],
    Fn: ['LEAD', 'page'], Aa: ['BASS', 'page'], A: ['DRUMS', 'page'], Ctrl: ['SEQ', 'page'], Opt: ['FX', 'page'],
    G: ['VOL −', 'go'], K: ['VOL +', 'go'], Alt: ['REC', 'go'], Enter: ['SEL', 'go'], Space: ['PLAY', 'play'],
  };
  const NOTE = ['F', 'F#', 'G', 'G#', 'A', 'A#', 'B', 'C', 'C#', 'D', 'D#', 'E'];
  ['Z', 'S', 'X', 'D', 'C', 'F', 'V', 'B', 'H', 'N', 'J', 'M', ',', 'L', '.', ';', '/', "'", 'I', 'O', '9', 'P', '0', '[', ']', '=', '\\']
    .forEach((k, n) => { const name = NOTE[n % 12]; KEYS[k] = [name, name.length > 1 ? 'black' : 'white']; });

  // [name, keys that open it, what the page is for, KNOB1..4, SELECT, ALGORITHM, what the piano and others do]
  const PAGES = [
    ['PLAY', ['Fn', 'Fn'], 'Perform: bring the whole scene up and down.', ['Intensity', 'Movement', 'Brightness', 'Space (echo and reverb)'],
      'Section: INTRO, MAIN, LIFT, OUTRO', 'Key (not in band scenes)', 'The piano plays the lead. SEL (Enter) puts the four knobs back. A new section or key waits for the next bar.'],
    ['LEAD', ['Fn'], 'The sound you play over the scene.', ['Cutoff', 'Resonance', 'Glide', 'Level'],
      'Run: a rise of notes from each key', 'The sound, 0 to 100', 'The piano plays the lead. On sounds 1 and 12 to 99 only Level does anything.'],
    ['STRINGS', [], 'The string machine and the pads.', ['Attack', 'Release', 'Chorus', 'Phaser'], null, 'The sound: 4 strings, 14 pads',
      'The piano plays the strings. With a pad, KNOB3 is Depth and KNOB4 is Tone.'],
    ['BASS', ['Aa'], 'The bass, and the tempo.', ['Cutoff', 'Swing (backing scenes)', 'Tempo', 'Level'], 'The line it plays (band scenes)', 'The sound, 10 of them',
      'The piano plays the bass.'],
    ['DRUMS', ['A'], 'The rhythm machine.', ['Tempo', 'Level', 'Balance: dark to bright', 'Extras level'], null, 'The rhythm, 20 of them',
      'The white keys Z to / each choose a rhythm; hold two for both at once. S D F switch the tambourine, guiro and quijada. − and Del choose rhythm set A or B.'],
    ['CHORDS', ['Ctrl'], 'The chords the scene goes round.', ['Root', 'Kind (minor, major …)', 'Octave of the strings', 'Strings level; in backing scenes, the bass pattern'], 'Which chord', 'Which chord; in backing scenes, bars per chord',
      'The piano plays the strings. Press REC (Alt), then hold a chord on the piano to set it.'],
    ['STEPS', ['Ctrl', 'Ctrl'], 'Write your own sequence. In backing scenes: the bass line.', ['Note', 'Tie', 'Step length', 'Sequence on / off'], 'Which step', 'Which sequence, A to D',
      'Each piano key writes a note and moves on; ARP (8) writes a rest. Turn KNOB4 to ON and press PLAY. In backing scenes KNOB2 also marks accents, KNOB3 is note length and KNOB4 is 8, 12 or 16 steps.'],
    ['SONG', ['Ctrl', 'Ctrl', 'Ctrl'], 'The order your sequences play in. In backing scenes: SECTIONS.', ['The sequence in this slot', null, null, 'Song on / off'], 'Which slot', 'Same as KNOB1',
      'In backing scenes SELECT picks a section, the white keys switch its parts, KNOB1 is its energy, KNOB2 to 4 set the order and ALGORITHM switches the order on.'],
    ['MIX', ['Opt'], 'How loud everything is.', ['Strings', 'Lead', 'Bass', 'Drums'], 'Motion: slow filter sweeps', 'Reverb amount', 'The piano plays the lead.'],
    ['PARTS', ['Opt', 'Opt'], 'The background: wind and the effects box.', ['Wind', 'Wind colour', 'Effects box level', 'Echo on the lead'], 'Speed of the runs', 'Reverb on the lead',
      'The piano plays effects: runs on the white keys, single sounds (gull, thunder, zap …) on the black keys.'],
    ['FX SEQ', ['Opt', 'Opt', 'Opt'], 'What the effects box plays by itself.', ['When', 'Which sound', 'Note', 'Chance'], 'Which event', 'A ready pattern (rain, birds, storm …)', 'Start with ALGORITHM. If it is silent, raise KNOB3 on PARTS.'],
    ['ECHO', ['Opt', 'Opt', 'Opt', 'Opt'], 'The tape echo and the reverb.', ['Repeats', 'Tone', 'Echo on the strings', 'Echo on the lead'], 'Reverb room', 'Echo time, or off', 'The piano plays the lead.'],
  ];

  const css = `
  .oh { font:14px/1.5 -apple-system,"Segoe UI",Helvetica,Arial,sans-serif; color:var(--wb-ink,#1b1d20); margin:14px 0; max-width:760px; }
  .oh h2 { font-size:17px; margin:0 0 6px; } .oh h3 { font-size:14px; margin:18px 0 6px; }
  .oh p { margin:6px 0; } .oh ol { margin:6px 0; padding-left:22px; } .oh li { margin:5px 0; }
  .oh kbd { display:inline-block; min-width:1.6em; padding:0 6px; text-align:center; border:1px solid currentColor; border-radius:5px; font:600 12px/1.6 ui-monospace,Menlo,monospace; }
  .oh button { font:inherit; font-weight:600; padding:5px 11px; border-radius:8px; border:1px solid var(--wb-line,#d1d5db); background:var(--wb-button-bg,#fff); color:inherit; cursor:pointer; }
  .oh button[aria-pressed=true] { background:var(--wb-accent,#1c2a6b); color:var(--wb-accent-ink,#fff); }
  .oh .pages { display:flex; flex-wrap:wrap; gap:6px; margin:8px 0; }
  .oh table { border-collapse:collapse; width:100%; margin:8px 0; } .oh td { padding:4px 10px 4px 0; border-top:1px solid var(--wb-line,#e5e7eb); vertical-align:top; }
  .oh td:first-child { white-space:nowrap; width:1%; }
  .cardputer-keys { max-width:760px !important; } .cardputer-keys > p { display:none; }
  body.workbench .cardputer-keys button.act { background:#fff; }
  .cardputer-keys button.act { color:#17191c !important; background:#fff; border:1px solid #9aa1ab !important; border-radius:6px; line-height:1.15; min-height:44px; font-weight:700; }
  .cardputer-keys button.act[aria-pressed=true] { background:#34d399 !important; color:#06281b !important; }
  .cardputer-keys button small { display:block; font-size:clamp(6px,.8vw,9.5px); font-weight:600; margin-top:3px; white-space:nowrap; overflow:hidden; }
  .cardputer-keys .k-knob { background:#ffd9a8 !important; } .cardputer-keys .k-sel { background:#ffe98f !important; } .cardputer-keys .k-scene { background:#ffb3a3 !important; }
  .cardputer-keys .k-page { background:#bcdcff !important; } .cardputer-keys .k-go { background:#dfe3e8 !important; } .cardputer-keys .k-play { background:#9be8b8 !important; }
  .cardputer-keys button.act.k-black { background:#33373d !important; color:#fff !important; }
  .cardputer-keys button.act[aria-pressed=true] { background:#34d399 !important; color:#06281b !important; }
  body.oh-simple .wb-console-card, body.oh-simple #wbRail { display:none !important; } body.oh-simple main > .right { display:block !important; height:auto !important; }
  body.oh-simple #wbStage { min-height:calc(100vh - 68px); padding-top:14px !important; }
  body.oh-simple #lcdpanel > .row, body.oh-simple #gpiotracepanel { display:none !important; }
  #lcdpanel #lcd { width:520px !important; max-width:calc(100vw - 32px); height:auto !important; border-width:14px !important; max-height:none !important; image-rendering:pixelated; }
  .oh .speed { font-weight:600; }`;

  const K = k => `<kbd>${k === '`' ? '&#96;' : k}</kbd>`;
  const capName = { Aa: 'Shift', Fn: 'Caps Lock' };
  const button = key => [...document.querySelectorAll('.cardputer-keys button')].find(b => b.dataset.key === key);
  const keyboard = () => document.querySelector('.cardputer-keys');
  const focusKeys = () => keyboard()?.focus({ preventScroll: true });
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const tap = key => button(key)?.click();   // the page's own path for a click without a pointer: down, then up
  let tapping = Promise.resolve();
  const taps = keys => { tapping = tapping.then(async () => { for (const k of keys) { tap(k); await wait(180); } }); };

  function showPage(box, page, open) {
    const [name, keys, what, knobs, select, algo, more] = page;
    for (const b of box.querySelectorAll('.pages button')) b.setAttribute('aria-pressed', String(b.textContent === name));
    const row = (k, v) => v ? `<tr><td>${k}</td><td>${v}</td></tr>` : '';
    box.querySelector('.detail').innerHTML = `<p><strong>${name}</strong>: ${what} On the keyboard: ${
      name === 'STRINGS' ? K('Tab') : K(capName[keys[0]] || (keys[0] === 'Opt' ? 'right Alt/Option' : keys[0])) + (keys.length > 1 ? ` ${keys.length} times, coming from another page` : '')}.</p><table>${
      ['1', '2', '3', '4'].map((k, i) => row(`${K(k)} up ${K('QWER'[i])} down`, knobs[i])).join('')}${
      row(`${K('5')} up ${K('T')} down`, select && `SELECT: ${select}`)}${row(`${K('6')} up ${K('Y')} down`, algo && `ALGORITHM: ${algo}`)}</table><p>${more}</p>`;
    if (open) { taps(['Tab', ...keys]); focusKeys(); }   // STRINGS first, from where every page is a fixed number of presses
  }

  function install() {
    const panel = document.getElementById('lcdpanel'), keys = keyboard();
    if (!panel || !keys || document.querySelector('.oh')) return;
    const style = Object.assign(document.createElement('style'), { textContent: css });
    document.head.append(style);
    for (const b of keys.querySelectorAll('button')) {
      const key = b.dataset.key = b.textContent, does = KEYS[key];
      if (!does) continue;
      b.classList.add('k-' + does[1]);
      b.append(Object.assign(document.createElement('small'), { textContent: does[0] }));
      b.title = does[0];
    }
    const start = document.createElement('section');
    start.className = 'oh';
    start.innerHTML = `<h2>ORRERY: a small band that plays itself while you play over it</h2>
      <ol><li><button type="button" class="snd">Turn the sound on</button> Wait until the small screen shows <strong>1 DRIFT</strong>.</li>
      <li>Press ${K('Space')}: the band starts. ${K('Space')} again stops it.</li>
      <li>Press ${K('7')} for the next scene and ${K('U')} for the one before. There are 16; try <strong>2 PULSE</strong> or <strong>6 HIGH CLOUDS</strong>.</li>
      <li>Play over it with the bottom row, ${K('Z')} to ${K('/')}. The row above has the black keys.</li></ol>
      <p>Type on your own keyboard or click the keys below. On a non-US keyboard go by a key's <em>place</em>, not its letter.</p>
      <p class="speed" role="status"></p>`;
    panel.prepend(start);
    const box = document.createElement('section');
    box.className = 'oh';
    box.innerHTML = `<h3>Changing the sound</h3>
      <p>The screen is always on one <strong>page</strong>. The four knobs change the four values the screen names, so they do something else on every page.
      Click a page to open it on the synth and see its controls:</p><div class="pages"></div><div class="detail"></div>
      <h3>Good to know</h3><ul>
      <li>${K('G')} and ${K('K')} are the volume. ${K('8')} silences notes that hang.</li>
      <li>${K('-')} and ${K('Del')} (Backspace) move the piano down and up an octave on most pages.</li>
      <li>Hold ${K('Opt')} (right Alt/Option) and press ${K('1')} or ${K('Q')}: a filter sweep over everything.</li>
      <li>${K('Enter')} plays the page's part alone; again brings the others back.</li>
      <li>After a minute without a key the screen shows the planets; pressing ${K('G0')} twice shows them at once. Any key brings the page back.</li>
      <li>If the sound breaks up, look at the speed above the screen: below 100% this computer cannot keep up. The first half minute is the slowest.</li>
      <li>Reloading the page starts ORRERY from the beginning, without your changes.</li>
      <li><a href="https://github.com/joakimeriksson/orrery-fm1/blob/main/MANUAL.md" target="_blank" rel="noopener">The whole manual</a>, written for the FM-1: its EDIT is STRINGS here, GLO is LEAD, ENV is BASS and LFO is DRUMS.</li></ul>
      <button type="button" class="more">Show the emulator's console</button>`;
    panel.append(box);
    for (const page of PAGES) {
      const b = Object.assign(document.createElement('button'), { type: 'button', textContent: page[0] });
      b.onclick = () => showPage(box, page, true);
      box.querySelector('.pages').append(b);
    }
    showPage(box, PAGES[1], false);
    if (!(window.EmuLink && new URLSearchParams(location.search).has('wasm')))   // a native run keeps its flash over a page load
      for (const li of box.querySelectorAll('li')) if (li.textContent.startsWith('Reloading')) li.remove();
    start.querySelector('.snd').onclick = async e => {
      await document.getElementById('audioBtn').onclick();
      e.target.textContent = 'Sound is on'; e.target.setAttribute('aria-pressed', 'true');
      focusKeys();
    };
    const audio = document.getElementById('audioBtn');
    audio.addEventListener('click', focusKeys);
    const more = box.querySelector('.more');
    document.body.classList.add('oh-simple');
    more.onclick = () => { more.textContent = document.body.classList.toggle('oh-simple') ? "Show the emulator's console" : "Hide the emulator's console"; };
    // Emulated seconds against real ones, from the time the page's header shows.
    let last = null;
    const speed = setInterval(() => {
      const t = parseFloat(/t = ([\d.]+) s/.exec(document.getElementById('stat')?.textContent || '')?.[1]), now = performance.now() / 1000;
      if (last && t > last.t && now > last.now) {
        const pct = Math.min(100, Math.round(100 * (t - last.t) / (now - last.now)));
        start.querySelector('.speed').textContent = pct >= 97 ? 'Speed: 100%, real time' : `Speed: ${pct}% of a real Cardputer${pct < 90 ? '. The sound will break up' : ''}`;
      }
      if (t >= 0) last = { t, now };
    }, 3000);
    // Other firmware booted from the dialog, without a page load: these instructions are not its.
    window.addEventListener('esp32sim-board-replacing', () => {
      clearInterval(speed); audio.removeEventListener('click', focusKeys);
      for (const b of keys.querySelectorAll('button[data-key]')) {
        b.querySelector('small')?.remove(); b.removeAttribute('title'); b.classList.remove(...[...b.classList].filter(c => c.startsWith('k-')));
      }
      start.remove(); box.remove(); style.remove(); document.body.classList.remove('oh-simple');
    }, { once: true });
    focusKeys();
  }

  let capsAt = -1000;   // a Mac sends Caps Lock down on one press and up on the next, other systems both on each
  const caps = () => { if (performance.now() - capsAt > 500) tap('Fn'); capsAt = performance.now(); };

  // Typing plays from anywhere on the page, but not while a control or the console has the focus.
  window.addEventListener('keydown', e => {
    const keys = keyboard();
    if (!keys || !document.querySelector('.oh')) return;
    if (e.code === 'CapsLock' && (e.target === keys || e.target === document.body)) {
      e.preventDefault(); e.stopImmediatePropagation(); if (!e.repeat) caps(); focusKeys(); return;
    }
    // Ctrl with another key is the browser's (reload, find); with Alt it is a Windows AltGr, the Opt key.
    if (e.ctrlKey && !e.altKey && !/^Control/.test(e.code) && (e.target === keys || e.target === document.body)) { e.stopImmediatePropagation(); return; }
    if (e.target !== document.body || e.metaKey) return;
    const copy = new KeyboardEvent('keydown', { code: e.code, key: e.key, repeat: e.repeat, shiftKey: e.shiftKey, bubbles: true, cancelable: true });
    if (keys.dispatchEvent(copy)) return;   // not one of the Cardputer's: F5, Page Down and the like stay the browser's
    focusKeys();
    e.preventDefault();
  }, true);
  window.addEventListener('keyup', e => {
    if (e.code === 'CapsLock' && /Mac/.test(navigator.platform) && document.activeElement === keyboard()) caps();
  }, true);

  const watch = new MutationObserver(() => { if (keyboard()) { watch.disconnect(); install(); } });
  watch.observe(document.documentElement, { childList: true, subtree: true });
})();
