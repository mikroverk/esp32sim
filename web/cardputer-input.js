// Cardputer ADV physical layout from M5Cardputer's Keyboard.h.
// Board-coordinate input on this preset reserves x=256..269 for the keys.
function installCardputerInput(panel, send) {
  const rows = [
    ['`', '1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '-', '=', 'Del'],
    ['Tab', 'Q', 'W', 'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P', '[', ']', '\\'],
    ['Fn', 'Aa', 'A', 'S', 'D', 'F', 'G', 'H', 'J', 'K', 'L', ';', "'", 'Enter'],
    ['Ctrl', 'Opt', 'Alt', 'Z', 'X', 'C', 'V', 'B', 'N', 'M', ',', '.', '/', 'Space'],
  ];
  const codes = [
    ['Backquote', 'Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6',
      'Digit7', 'Digit8', 'Digit9', 'Digit0', 'Minus', 'Equal', 'Backspace'],
    ['Tab', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI',
      'KeyO', 'KeyP', 'BracketLeft', 'BracketRight', 'Backslash'],
    ['CapsLock', 'ShiftLeft', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH',
      'KeyJ', 'KeyK', 'KeyL', 'Semicolon', 'Quote', 'Enter'],
    ['ControlLeft', 'AltRight', 'AltLeft', 'KeyZ', 'KeyX', 'KeyC', 'KeyV',
      'KeyB', 'KeyN', 'KeyM', 'Comma', 'Period', 'Slash', 'Space'],
  ];
  const box = document.createElement('div');
  box.className = 'cardputer-keys';
  box.style.cssText = 'padding:12px 0;outline-offset:3px;max-width:720px';
  box.tabIndex = 0;
  box.setAttribute('aria-label', 'Cardputer ADV keyboard');
  const hint = document.createElement('p');
  hint.textContent = 'Click a key or focus this keyboard and type. Caps Lock acts as Fn.';
  box.append(hint);
  const bindings = new Map();
  const active = new Map();
  const buttons = [];
  let activeBoard = true;

  function bind(button, sendLevel, minHoldMs = 0) {
    const sources = new Set();
    let pressed = false;
    let pressedAt = 0;
    let releaseTimer;
    const setPressed = (down, notify = true) => {
      pressed = down;
      if (notify) sendLevel(down);
      button.style.fontWeight = down ? 'bold' : '';
      button.setAttribute('aria-pressed', String(down));
    };
    function update(source, down) {
      if (!activeBoard) return;
      const wasDown = sources.size > 0;
      if (down) sources.add(source);
      else sources.delete(source);
      if (wasDown === (sources.size > 0)) return;
      clearTimeout(releaseTimer);
      if (down) {
        if (!pressed) {
          pressedAt = performance.now();
          setPressed(true);
        }
      } else {
        const delay = minHoldMs - (performance.now() - pressedAt);
        if (delay > 0) releaseTimer = setTimeout(() => setPressed(false), delay);
        else setPressed(false);
      }
    }
    buttons.push({
      release() { for (const source of sources) update(source, false); },
      reset(notify) {
        sources.clear();
        clearTimeout(releaseTimer);
        if (pressed) setPressed(false, notify);
      },
    });
    button.setAttribute('aria-pressed', 'false');
    button.addEventListener('pointerdown', event => {
      if (!activeBoard || event.button !== 0) return;
      event.preventDefault();
      box.focus();
      button.setPointerCapture(event.pointerId);
      update(event.pointerId, true);
    });
    for (const event of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      button.addEventListener(event, e => update(e.pointerId, false));
    }
    // Keyboard and assistive-technology activation of an individual button.
    button.addEventListener('click', event => {
      if (event.detail !== 0) return;
      update('click', true);
      update('click', false);
    });
    return update;
  }

  rows.forEach((labels, y) => {
    const row = document.createElement('div');
    row.style.cssText = 'display:grid;grid-template-columns:repeat(14,minmax(0,1fr));gap:3px;margin-bottom:3px';
    labels.forEach((label, x) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'act';
      button.textContent = label;
      button.style.cssText = 'padding:4px 0;min-width:0;font-size:clamp(8px,1.2vw,13px);touch-action:none';
      bindings.set(codes[y][x], bind(button, down => send({t:'touch', x:256+x, y, down:+down})));
      row.append(button);
    });
    box.append(row);
  });

  const g0 = document.createElement('button');
  g0.type = 'button';
  g0.className = 'act';
  g0.textContent = 'G0';
  // Like the other boards' GPIO buttons, hold through firmware debounce.
  bind(g0, down => send({t:'btn', pin:0, v:+down}), 60);
  box.append(g0);
  panel.append(box);

  box.addEventListener('keydown', event => {
    if (!activeBoard || event.target !== box || event.metaKey) return;
    const code = {ShiftRight:'ShiftLeft', ControlRight:'ControlLeft'}[event.code] || event.code;
    const update = bindings.get(code);
    if (!update || (code === 'Tab' && event.shiftKey)) return;
    event.preventDefault();
    if (event.repeat || active.has(event.code)) return;
    active.set(event.code, update);
    update(event.code, true);
  });
  window.addEventListener('keyup', event => {
    const update = active.get(event.code);
    if (!update) return;
    event.preventDefault();
    active.delete(event.code);
    update(event.code, false);
  });
  const releaseHostKeys = () => {
    for (const [code, update] of active) update(code, false);
    active.clear();
  };
  box.addEventListener('blur', releaseHostKeys);
  window.addEventListener('blur', () => {
    releaseHostKeys();
    for (const button of buttons) button.release();
  });
  return {
    setActive(enabled, notify = false) {
      if (!enabled) {
        active.clear();
        for (const button of buttons) button.reset(notify);
      }
      activeBoard = enabled;
      box.hidden = !enabled;
    },
  };
}
