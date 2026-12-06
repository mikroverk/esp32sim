// A point on a panel view rotated clockwise by `rotate` degrees (0, 90, 180, 270), whose canvas
// is width x height, back in the panel's own coordinates: the controller never sees the rotation.
window.panelPoint = function (x, y, width, height, rotate) {
  switch (rotate) {
    case 90: return { x: y, y: width - 1 - x };
    case 180: return { x: width - 1 - x, y: height - 1 - y };
    case 270: return { x: height - 1 - y, y: x };
    default: return { x, y };
  }
};

// Up to `contacts()` simultaneous contacts (one unless the board's controller reports more), each
// sampled at most once per interval. Always deliver a contact's newest pending move, including
// before its release; never assign guest times. The first pointer is contact 0, whose messages
// carry no id; a second pointer is contact 1. With two contacts and a mouse, holding Alt on the
// press adds contact 1 opposite the pointer through the panel centre, for a pinch.
window.installTouchInput = function (canvas, send, { intervalMs = 40, trace = null, rotation = () => 0, contacts = () => 1 } = {}) {
  const slots = [0, 1].map((id) => ({ id, pointer: null, last: 0, pending: null, timer: null, mirror: false }));
  let sequence = 0;
  const now = () => performance.timeOrigin + performance.now();
  const sample = (e) => {
    const r = canvas.getBoundingClientRect();
    const x = Math.max(0, Math.min(canvas.width - 1, Math.round((e.clientX - r.left) * canvas.width / r.width)));
    const y = Math.max(0, Math.min(canvas.height - 1, Math.round((e.clientY - r.top) * canvas.height / r.height)));
    return { ...window.panelPoint(x, y, canvas.width, canvas.height, rotation()), id: ++sequence, event: e.type, arrivalMs: now() };
  };
  const opposite = (point) => {
    const [width, height] = rotation() % 180 ? [canvas.height, canvas.width] : [canvas.width, canvas.height];
    return { x: width - 1 - point.x, y: height - 1 - point.y };
  };
  const publish = (slot, point, down) => {
    slot.last = performance.now();
    const timing = trace ? { ...point, down: down ? 1 : 0, sentMs: now() } : undefined;
    if (timing) trace({ stage: 'page-send', ...timing });
    const message = { t: 'touch', x: point.x, y: point.y, down: down ? 1 : 0 };
    if (slot.id) message.id = slot.id;
    send(JSON.stringify(message), timing);
    if (slot.mirror) send(JSON.stringify({ t: 'touch', ...opposite(point), down: down ? 1 : 0, id: 1 }));
  };
  const flush = (slot) => {
    if (slot.timer !== null) clearTimeout(slot.timer);
    slot.timer = null;
    if (slot.pending) { const point = slot.pending; slot.pending = null; publish(slot, point, true); }
  };
  const held = (e) => slots.find((slot) => slot.pointer === e.pointerId);
  canvas.addEventListener('pointerdown', (e) => {
    const count = Math.min(slots.length, contacts());
    const slot = slots.slice(0, count).find((free) => free.pointer === null && !(free.id === 1 && slots[0].mirror));
    if (!slot || held(e)) return;
    slot.pointer = e.pointerId;
    slot.mirror = slot.id === 0 && count > 1 && !!e.altKey && slots[1].pointer === null;
    canvas.setPointerCapture(slot.pointer);
    publish(slot, sample(e), true);
  });
  canvas.addEventListener('pointermove', (e) => {
    const slot = held(e);
    if (!slot) return;
    slot.pending = sample(e);
    if (trace) trace({ stage: 'page-arrival', ...slot.pending });
    const remaining = intervalMs - (performance.now() - slot.last);
    if (remaining <= 0) flush(slot);
    else if (slot.timer === null) slot.timer = setTimeout(() => flush(slot), remaining);
  });
  const release = (e) => {
    const slot = held(e);
    if (!slot) return;
    flush(slot);
    publish(slot, sample(e), false);
    slot.pointer = null;
    slot.mirror = false;
  };
  canvas.addEventListener('pointerup', release);
  canvas.addEventListener('pointercancel', release);
  canvas.addEventListener('lostpointercapture', release);
};
