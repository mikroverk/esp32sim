// The board page's GPIO trace panel. Start asks the emulator for a bounded trace
//   {"t":"gpio_trace","cmd":"start","cap":4096,"pins":"0,11"}   (pins empty: every pin)
// and it streams {"t":"gpio_trace","on","cap","len","total","dropped","first","edges":[[ns,pin,level]…]}:
// the ring's counts and its newest edges (times are emulated ns since power-on). Stop detaches it;
// "Save VCD" asks for {"t":"gpio_trace_vcd","vcd"} — the emulator's whole ring, with its drop count —
// and saves it. Off by default: until Start, the emulator runs exactly as without the panel.
(function () {
  'use strict';
  const KEEP = 4096;                 // edges kept here for the drawing; the emulator's ring is what is saved
  let edges = [], next = 0, missed = 0, on = false;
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
    $('gpiotracestart').onclick = () => {
      if (on) { send({ t: 'gpio_trace', cmd: 'stop' }); return; }
      edges = []; next = 0; missed = 0;
      send({ t: 'gpio_trace', cmd: 'start', cap: String(+$('gpiotracecap').value || 4096), pins: $('gpiotracepins').value.replace(/[^0-9,]/g, '') });
    };
    $('gpiotracevcd').onclick = () => send({ t: 'gpio_trace', cmd: 'vcd' });
  }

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

  function save(text) {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
    a.download = 'gpio-trace.vcd'; a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  function message(m) {
    if (m.t === 'gpio_trace_vcd') { save(m.vcd); return; }
    on = !!m.on;
    if (m.first > next) missed += m.first - next;
    next = m.first + m.edges.length;
    edges.push(...m.edges); if (edges.length > KEEP) edges.splice(0, edges.length - KEEP);
    $('gpiotracestart').textContent = on ? 'stop' : 'start';
    $('gpiotracevcd').disabled = false;
    const stat = $('gpiotracestat');
    stat.textContent = `${on ? 'on' : 'stopped'} · ${m.len}/${m.cap} held · ${m.total} recorded · ${m.dropped} dropped` + (missed ? ` · ${missed} not drawn` : '');
    stat.style.color = m.dropped ? '#f66' : '';
    draw();
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', build); else build();
  window.GpioTrace = { message };
})();
