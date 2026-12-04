// Boot a firmware manifest (web/wasm/fw/<name>.json, the format of fw/README.md) in the emulator's
// worker with the virtual BLE controller on, and hand out the transport bluetooth.mjs drives: the
// peer's commands in, its `[ble]` lines out. The manifest's `ble` names the application ELF (or a
// copy with only its symbols) that locates the guest's controller functions. The transport closes
// when the guest stops (`stopped`, a failed boot, a worker error, `stop()`): every command still
// waiting fails, later ones fail at once, and `onClose` listeners learn why.
const KINDS = { rom: 0, bootloader: 1, ptable: 2, app: 3, elf: 4, flash: 5, script: 6, picture: 7 };

export function startEmulator({ fw, onSerial = () => {}, onLog = () => {}, onStatus = () => {} }) {
  const root = new URL('../wasm/', import.meta.url);
  const worker = new Worker(new URL('worker.js', root), { type: 'module' });
  const lineListeners = [], closeListeners = [];
  const waiting = new Map();
  const commands = new Map();           // id -> { resolve, reject } of a `ble` command
  let closed = null;                    // why the transport closed
  function close(reason) {
    if (closed) return;
    closed = reason;
    for (const { reject } of commands.values()) reject(new Error(reason));
    commands.clear();
    for (const f of closeListeners) f(reason);
  }
  let nextId = 1;
  let resolveStarted, rejectStarted;
  const started = new Promise((res, rej) => { resolveStarted = res; rejectStarted = rej; });
  const once = (key) => new Promise((res) => waiting.set(key, res));
  worker.onmessage = ({ data: m }) => {
    if (m.ble !== undefined) { for (const f of lineListeners) f(m.ble); return; }
    if (m.bleDone !== undefined) {
      const c = commands.get(m.bleDone); commands.delete(m.bleDone);
      if (c) m.ok ? c.resolve() : c.reject(new Error('refused (see the log)'));
      return;
    }
    if (m.text !== undefined) {
      let msg; try { msg = JSON.parse(m.text); } catch { return; }
      if (msg.t === 'serial') onSerial(msg.data, msg.src);
      return;
    }
    if (m.log !== undefined) { onLog(m.log); return; }
    if (m.ready) waiting.get('ready')?.();
    if (m.created !== undefined) waiting.get('created')?.(m.created);
    if (m.loaded !== undefined) waiting.get('load' + m.loaded)?.(m.ok);
    if (m.started !== undefined) {
      if (m.started) { onStatus('running'); resolveStarted(); }
      else { onStatus('boot failed: ' + (m.error || 'see the log')); rejectStarted(new Error(m.error || 'boot failed')); close('the emulator did not boot'); }
    }
    if (m.stopped !== undefined) { onStatus('stopped: code ' + m.stopped); close('the emulator stopped (code ' + m.stopped + ')'); }
  };
  worker.onerror = (e) => { e.preventDefault?.(); onStatus('worker error: ' + (e.message || 'see the console')); rejectStarted(new Error(e.message || 'worker error')); close('the emulator worker failed'); };
  const fetchBytes = async (u) => {
    const r = await fetch(new URL('fw/' + u, root), { cache: 'no-cache' });
    if (!r.ok) throw new Error(`${u}: ${r.status}` + (r.status === 404 && /_rom\.elf$/.test(u) ? ' — run tools/fetch-demo-assets.sh' : ''));
    return r.arrayBuffer();
  };
  (async () => {
    onStatus('loading the emulator…');
    const wasmResponse = await fetch(new URL('esp32sim.wasm', root));
    if (!wasmResponse.ok) throw new Error('wasm/esp32sim.wasm: ' + wasmResponse.status + (wasmResponse.status === 404 ? ' — build it: tools/wasm-build.sh' : ''));
    const wasm = await wasmResponse.arrayBuffer();
    const ready = once('ready');
    worker.postMessage({ op: 'init', wasm }, [wasm]);
    const man = await (await fetch(new URL(`fw/${fw}.json`, root), { cache: 'no-cache' })).json();
    if (!man.ble) throw new Error(`${fw}.json has no "ble" ELF for the virtual BLE controller`);
    const files = [];
    for (const [kind, u] of Object.entries(man.files || {})) for (const one of [].concat(u)) files.push([KINDS[kind], await fetchBytes(one)]);
    const elf = await fetchBytes(man.ble);
    await ready;
    onStatus('booting ' + fw + '…');
    const created = once('created');
    worker.postMessage({ op: 'create', board: man.board || 'none', flash_mb: man.flash_mb || 4, psram_mb: man.psram_mb ?? 0, jit: true });
    if (!await created) throw new Error('could not create the emulator');
    for (const [kind, data] of files) {
      const loaded = once('load' + kind);
      worker.postMessage({ op: 'load', kind, data }, [data]);
      if (!await loaded) throw new Error('could not load ' + Object.keys(KINDS)[kind]);
    }
    for (const spec of man.stubs || []) worker.postMessage({ op: 'stub', spec });
    worker.postMessage({ op: 'ble-virtual', elf }, [elf]);
    worker.postMessage({ op: 'start', appDirect: !!man.app_direct });
  })().catch((e) => { onStatus(e.message); rejectStarted(e); close(e.message); });

  const transport = {
    command(text) {
      if (closed) return Promise.reject(new Error(closed));
      const id = nextId++;
      const done = new Promise((resolve, reject) => commands.set(id, { resolve, reject }));
      worker.postMessage({ op: 'ble', id, command: text });
      return done;
    },
    onLine(f) { lineListeners.push(f); },
    onClose(f) { if (closed) queueMicrotask(() => f(closed)); else closeListeners.push(f); },
  };
  return { transport, started, stop: () => { worker.terminate(); close('the emulator was stopped'); } };
}
