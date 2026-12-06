// The board page's GPIO trace panel. Start asks the emulator for a bounded trace
//   {"t":"gpio_trace","cmd":"start","cap":"4096","pins":"0,11"}   (pins empty or "all": every pin)
// and it streams {"t":"gpio_trace","gen","on","cap","len","total","dropped","late","first","edges":[[ns,pin,level]…]}:
// the trace's counts and its newest edges, numbered from `first` (times are emulated ns since power-on).
// Every `stat` carries the state as well (`gpio_trace`: [gen,on,cap,len,total,dropped,late], absent
// when the emulator has no trace), so a page that lost a message, joined late or reconnected has it
// again, and a new `gen` (a fresh start from any tab, or a new machine) clears what this page drew.
// Stop detaches the emulator's observer; "Save VCD" asks for {"t":"gpio_trace_vcd","vcd"} — the
// emulator's whole trace — and saves it. A start the emulator refuses answers {"t":"gpio_trace_error"}.
// Off by default: until Start, the emulator runs exactly as without the panel.
(function () {
  'use strict';
  const KEEP = 4096;                 // edges kept here for the drawing; the emulator's trace is what is saved
  // the trace this page draws: its generation (null: none), state and counts, the edges it has,
  // the sequence number of the next edge it expects, and how many it has received
  let gen = null, on = false, counts = null, edges = [], next = null, received = 0, error = '', shown = null;
  const $ = id => document.getElementById(id);
  const send = o => window.send && window.send(o);

  function build() {
    const card = document.createElement('div');
    card.className = 'card'; card.id = 'gpiotracepanel';
    card.innerHTML = `<details id="gpiotracedetails"><summary class="row" style="cursor:pointer;list-style:revert"><strong>GPIO trace</strong><span class="st" id="gpiotracestat">off</span></summary>
      <div class="row" style="margin-top:8px">
        <input type="text" id="gpiotracepins" placeholder="pins: all, or 0,11" style="flex:1;min-width:100px">
        <label class="st">edges <input type="number" id="gpiotracecap" value="4096" min="1" max="262144" style="width:80px"></label>
        <button class="act" id="gpiotracestart">start</button><button class="act" id="gpiotracevcd" disabled>save VCD</button></div>
      <canvas id="gpiotracecanvas" width="640" height="120" style="margin-top:8px;width:100%;background:#0b0d10;border-radius:8px"></canvas>
    </details>`;
    const right = document.querySelector('section.right');
    (right || document.body).appendChild(card);
    // the emulator checks pins and size and says what it refuses; the page sends them as typed
    $('gpiotracestart').onclick = () => {
      error = ''; show();
      if (on) send({ t: 'gpio_trace', cmd: 'stop' });
      else send({ t: 'gpio_trace', cmd: 'start', cap: String($('gpiotracecap').value).trim(), pins: String($('gpiotracepins').value) });
    };
    $('gpiotracevcd').onclick = () => send({ t: 'gpio_trace', cmd: 'vcd' });
    show();
  }

  function reset(g) { gen = g; edges = []; next = null; received = 0; }

  function draw() {
    const c = $('gpiotracecanvas'); if (!c) return;
    const g = c.getContext('2d'), W = c.width;
    const pins = [...new Set(edges.map(e => e[1]))].sort((a, b) => a - b);
    const H = Math.max(40, pins.length * 24 + 8); if (c.height !== H) c.height = H;
    g.fillStyle = '#0b0d10'; g.fillRect(0, 0, W, H);
    if (!edges.length) return;
    const t0 = edges[0][0], t1 = Math.max(edges[edges.length - 1][0], t0 + 1), x = t => 44 + (t - t0) / (t1 - t0) * (W - 52);
    g.font = '11px ui-monospace,Menlo,monospace';
    pins.forEach((p, i) => {
      const y0 = 8 + i * 24, hi = y0 + 2, lo = y0 + 16;
      g.fillStyle = '#9aa'; g.fillText('gpio' + p, 2, y0 + 13);
      g.strokeStyle = '#6cf'; g.beginPath();
      let level = null;
      for (const [t, pin, l] of edges) {
        if (pin !== p) continue;
        const X = x(t);
        if (level === null) g.moveTo(X, l ? hi : lo); else { g.lineTo(X, level ? hi : lo); g.lineTo(X, l ? hi : lo); }
        level = l;
      }
      if (level !== null) g.lineTo(W - 8, level ? hi : lo);
      g.stroke();
    });
  }

  // The state line and the buttons, written only when they change (`stat` comes 50 times a second).
  function show() {
    const stat = $('gpiotracestat'); if (!stat) return;
    const notDrawn = counts ? Math.max(0, counts.total - received) : 0;
    const text = (gen === null || !counts ? 'off'
      : `${on ? 'on' : 'stopped'} · ${counts.len}/${counts.cap} held · ${counts.total} recorded · ${counts.dropped} dropped`
        + (counts.late ? ` · ${counts.late} late` : '') + (notDrawn ? ` · ${notDrawn} not drawn` : ''))
      + (error ? ` · ⚠ ${error}` : '');
    const key = text + '|' + on + '|' + gen;
    if (key === shown) return;
    shown = key;
    stat.textContent = text;
    stat.style.color = error || (counts && (counts.dropped || counts.late)) ? '#f66' : '';
    $('gpiotracestart').textContent = on ? 'stop' : 'start';
    $('gpiotracevcd').disabled = gen === null;
  }

  function message(m) {
    if (m.t === 'gpio_trace_vcd') { save(m.vcd); return; }
    if (m.t === 'gpio_trace_error') { error = String(m.error || 'refused'); show(); return; }
    if (m.gen !== gen) { reset(m.gen); draw(); }
    on = !!m.on; counts = m;
    if (next === null) next = m.first;   // joined late: what came before is not drawn
    const fresh = m.edges.slice(Math.max(0, next - m.first));
    next = Math.max(next, m.first + m.edges.length);
    if (fresh.length) {
      received += fresh.length;
      edges.push(...fresh); if (edges.length > KEEP) edges.splice(0, edges.length - KEEP);
      draw();
    }
    show();
  }

  // the state in each `stat`: `s` is [gen,on,cap,len,total,dropped,late], or undefined with no trace
  function stat(s) {
    if (!Array.isArray(s)) { if (gen !== null) { reset(null); on = false; counts = null; draw(); show(); } return; }
    const [g, o, cap, len, total, dropped, late] = s;
    if (g !== gen) { reset(g); draw(); }
    on = !!o; counts = { cap, len, total, dropped, late };
    show();
  }

  // a new connection may be to another emulator: forget the trace until it says what it has
  function forget() { reset(null); on = false; counts = null; error = ''; draw(); show(); }

  function save(text) {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
    a.download = 'gpio-trace.vcd'; a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', build); else build();
  window.GpioTrace = { message, stat, forget };
})();
