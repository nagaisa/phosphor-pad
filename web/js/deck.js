// The deck: a device frame with a grid of keys. Used live and in the editor.
import { time } from './profiler.js';
import { viewTheme } from './looks.js';
import { S, emit, page, keyById, grid as gridSize, box, overlaps } from './store.js';
import { h } from './ui.js';
import { stripsFlash } from './effects.js';
import { renderKey, place, fmtTime } from './keys.js';
import { define, drawer, known, styleOf } from './packs.js';
import { reportProblem } from './api.js';
import { devicePrefs, onDevicePref } from './prefs.js';

// What surrounds the keys. A style's `pad` is [at least, times the border setting], as a share of a key;
// `titleBar` is extra room above the keys. terminal: a text-mode window border with a title; none: just the keys.
define('frame', [{ value: 'terminal', label: 'Terminal window', pad: [0.12, 0.6] }, { value: 'none', label: 'None', pad: [0, 0] }]);
define('keyStyle', [{ value: 'box', label: 'Box' }, { value: 'plain', label: 'Plain' }]);
define('bgStyle', [{ value: 'grid', label: 'Grid' }, { value: 'dots', label: 'Dots' }, { value: 'solid', label: 'Solid' }, { value: 'ambient', label: 'Album cover' }]);
define('pressFx', [{ value: 'none', label: 'None' }]);

const OLD_FRAMES = { device: 'monitor', slim: 'terminal' };
export const frameOf = (t) => known('frame', t.frame, known('frame', OLD_FRAMES[t.frame], 'terminal'));
const framePad = (t) => {
  const [least, share] = styleOf('frame', frameOf(t)).pad || [0, 1];
  return Math.max(least, (Math.max(0, Math.min(60, Number(t.frameSize ?? 24))) / 100) * share);
};
const titleBar = (t) => styleOf('frame', frameOf(t)).titleBar || 0;

/** Create a deck view. `onPointerDown(e, key|null, cell)` handles input. */
export function createDeck({ onPointerDown, editable = false }) {
  const grid = h('div.grid', { onPointerdown: (e) => {
    if (e.button > 0) return;
    const keyEl = e.target.closest('.key');
    const cellEl = e.target.closest('.cell');
    const k = keyEl ? keyById(keyEl.dataset.id) : null;
    const cell = cellEl ? { x: +cellEl.dataset.x, y: +cellEl.dataset.y, half: cellEl.dataset.half || null } : k ? { x: k.x, y: k.y, half: k.half || null } : null;
    if (k || cell) onPointerDown(e, k, cell, keyEl || cellEl);
  } });
  const device = h(`div.device${editable ? '.editable' : ''}`, {}, grid);
  const root = h('div.deck-area', {}, device);
  const ro = new ResizeObserver(() => fit());

  // Live view only: stand a landscape deck on end when the screen is clearly portrait.
  // Each layout can have its own size (Studio → Layout size).
  const dims = () => { const g = gridSize(); return S.flip && !editable ? { cols: g.rows, rows: g.cols } : g; };

  function fit() {
    const theme = viewTheme();
    const gap = Number(theme.gap) || 0;
    const cs = getComputedStyle(root);
    const r = {
      width: root.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight),
      height: root.clientHeight - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom),
    };
    if (r.width <= 0 || r.height <= 0) return;
    if (!editable) {
      const g = gridSize();
      const flip = g.cols > g.rows && r.height > r.width * 1.2;
      if (flip !== !!S.flip) { S.flip = flip; render(); return; }
    }
    const { cols, rows } = dims();
    // Solve for the key size u including the frame (its thickness is a share of u on each side).
    const padK = framePad(theme) * 2;
    const padV = padK + titleBar(theme);
    const cap = Number(theme.maxKey) > 0 ? Math.max(40, Number(theme.maxKey)) : Infinity;
    const u = Math.max(20, Math.floor(Math.min(cap,
      (r.width - gap * (cols - 1)) / (cols + padK),
      (r.height - gap * (rows - 1)) / (rows + padV),
    )));
    // "Fill the screen": keys stretch to use all the room in both directions (still no bigger than the cap);
    // the frame and text stay sized by the shorter side.
    let ux = u; let uy = u;
    const shape = editable ? 'look' : devicePrefs().fit;
    if (shape === 'fill' || (shape === 'look' && theme.keyShape === 'fill')) {
      ux = Math.max(u, Math.floor(Math.min(cap, (r.width - gap * (cols - 1) - padK * u) / cols)));
      uy = Math.max(u, Math.floor(Math.min(cap, (r.height - gap * (rows - 1) - padV * u) / rows)));
    }
    device.style.setProperty('--u', `${u}px`);
    // two tracks per cell (half keys use one): track + gap + track = one key
    const track = (n) => `${Math.max(1, (n - gap) / 2)}px`;
    grid.style.gridTemplateColumns = `repeat(${cols * 2}, ${track(ux)})`;
    grid.style.gridTemplateRows = `repeat(${rows * 2}, ${track(uy)})`;
  }

  function render() { time('page redraw', renderNow); }
  function renderNow() {
    emit('view'); // the page may wear another look (main.js puts it on)
    const p = page();
    const theme = viewTheme();
    const frame = frameOf(theme);
    const pad = framePad(theme);
    device.classList.remove(...[...device.classList].filter((c) => c.startsWith('frame-')));
    device.classList.add(`frame-${frame}`);
    device.classList.toggle('no-led', pad < 0.16); // too thin for the power light
    device.dataset.title = ` ${(p.name || 'PHOSPHOR')} `;
    device.style.setProperty('--pad', pad);
    device.style.setProperty('--gap', `${theme.gap}px`);
    device.style.setProperty('--r', `${theme.radius}px`);
    device.style.setProperty('--bright', `${(theme.brightness ?? 100) / 100}`);
    grid.classList.toggle('dimmed', (theme.brightness ?? 100) < 100);
    // empty spots: a whole cell, or the free half of a cell that has one half key
    const g = gridSize();
    const boxes = p.keys.map(box);
    const free = (b) => !boxes.some((o) => overlaps(o, b));
    const kids = [];
    const spot = (x, y, half) => {
      const b = box({ x, y, w: 1, h: 1, half });
      const sel = editable && S.cell && S.cell.x === x && S.cell.y === y && (S.cell.half || null) === half && !S.selected;
      const el = h(`div.cell${sel ? '.sel' : ''}${half ? '.half' : ''}`, { dataset: half ? { x, y, half } : { x, y } });
      place(el, S.flip && !editable ? { x: b.y, y: b.x, w: b.h, h: b.w } : b);
      kids.push(el);
    };
    for (let y = 0; y < g.rows; y++) {
      for (let x = 0; x < g.cols; x++) {
        const top = free(box({ x, y, w: 1, h: 1, half: 'top' }));
        const bottom = free(box({ x, y, w: 1, h: 1, half: 'bottom' }));
        if (top && bottom) spot(x, y, null);
        else if (top) spot(x, y, 'top');
        else if (bottom) spot(x, y, 'bottom');
      }
    }
    for (const k of p.keys) kids.push(renderKey(k));
    grid.replaceChildren(...kids);
    fit();
  }

  function update(id) {
    const el = grid.querySelector(`.key[data-id="${CSS.escape(id)}"]`);
    const k = keyById(id);
    if (el && k) renderKey(k, el);
  }

  ro.observe(root);
  const stop = onDevicePref((key) => { if (key !== 'fit') return; if (root.isConnected) fit(); else stop(); });
  return { root, grid, device, render, update, fit };
}

/** Geometry helpers for pointer → cell. */
export function cellFromPoint(grid, cx, cy) {
  const r = grid.getBoundingClientRect();
  const gap = Number(viewTheme().gap) || 0;
  const g = gridSize();
  const sx = (r.width + gap) / g.cols;
  const sy = (r.height + gap) / g.rows;
  const fy = (cy - r.top) / sy;
  // top: in the upper half of the cell (for dropping onto half keys)
  return { x: Math.floor((cx - r.left) / sx), y: Math.floor(fy), top: fy - Math.floor(fy) < 0.5, inside: cx >= r.left && cx <= r.right && cy >= r.top && cy <= r.bottom };
}

/** Reload the page with fresh files (the offline copy is dropped first), e.g. in a home-screen web app
 *  that has no reload button. */
export async function reloadPage() {
  try { await caches?.delete('phosphor-shell-1'); } catch { /* not a secure page: no offline copy */ }
  setTimeout(() => location.reload(), 120); // the key's press shows first
}

/** The look's press effect (Settings → Look → Keys), played once per press; theme packs draw them. None
 *  with the battery saver or reduced motion. */
function pressFx(el, e) {
  const fx = drawer('pressFx', viewTheme().pressFx);
  if (!fx || document.documentElement.dataset.saver === 'on' || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  try { fx(el, e); } catch (err) { reportProblem(`press effect ${viewTheme().pressFx}: ${err.message}`); }
}

/** For theme packs: a layer over a key (i.fx.fx-<name>) that goes away by itself, so the key can repaint
 *  underneath. --fx-x and --fx-y say where the finger is. rounded: with the key's corners; inside: kept
 *  within the key's shape. */
export function pressLayer(name, el, e, { rounded = false, inside = false, ms = 700 } = {}) {
  const grid = el.parentElement;
  if (!grid) return null;
  const cs = getComputedStyle(el);
  const r = el.getBoundingClientRect();
  const fx = h(`i.fx.fx-${name}`, { 'aria-hidden': 'true' });
  Object.assign(fx.style, { left: `${el.offsetLeft}px`, top: `${el.offsetTop}px`, width: `${el.offsetWidth}px`, height: `${el.offsetHeight}px` });
  if (rounded) fx.style.borderRadius = cs.borderRadius;
  if (inside) fx.style.clipPath = cs.clipPath;
  fx.style.setProperty('--fx-x', `${e.clientX - r.left}px`);
  fx.style.setProperty('--fx-y', `${e.clientY - r.top}px`);
  grid.append(fx);
  setTimeout(() => fx.remove(), ms);
  return fx;
}

/** Live input: press keys and drag faders. */
const HOLD_MS = 450;   // press this long for a key's long-press action
const DOUBLE_MS = 260; // a second tap within this time is a double tap
const pendingTap = new Map(); // key id → timer waiting to see if a second tap comes

/** Live deck presses. A plain key sends its press at once. A key with a long-press action waits
 *  to see how long the finger stays down; one with a double-tap action waits briefly after a tap. */
export function livePointer(socket, haptic) {
  return (e, k, _cell, el) => {
    if (!k || !(k.action || k.hold || k.double || k.toggle)) return;
    e.preventDefault();
    const a = S.actionMap.get(k.action);
    if (a?.fader) { startFader(e, k, el, socket, haptic); return; }
    const press = (kind) => {
      // Reload Page for this device works here, even while the connection to Phosphor is down
      if (kind === 'tap' && k.action === 'core.reload' && (k.settings?.where || 'this') === 'this') { reloadPage(); return; }
      if (!socket.send(kind === 'tap' ? { t: 'press', id: k.id } : { t: 'press', id: k.id, kind })) kind !== 'up' && el.dispatchEvent(new CustomEvent('offline', { bubbles: true }));
    };
    el.classList.add('down');
    pressFx(el, e); stripsFlash();
    haptic('tap');
    let holdTimer = null; let held = false;
    // a key that is down for as long as the finger is (a modifier, push to talk)
    if (a && !k.hold && !k.double && !k.toggle && (a.momentary === true || k.settings?.[a.momentary] === true)) { holdDown(e, el, press); return; }
    const x0 = e.clientX; const y0 = e.clientY;
    // a long press: the key's own long-press action, or one its action handles itself (e.g. preview a sound)
    const holds = !!k.hold || !!(a?.holds && k.settings?.[a.holds] === true);
    if (holds) {
      el.style.setProperty('--hold-ms', `${HOLD_MS}ms`);
      el.classList.add('holding');
      holdTimer = setTimeout(() => { held = true; el.classList.remove('holding'); el.classList.add('held'); haptic('hold'); press('hold'); }, HOLD_MS);
    }
    const done = (ev) => {
      if (ev.pointerId !== e.pointerId) return; // another finger
      clearTimeout(holdTimer);
      el.classList.remove('down', 'holding', 'held');
      window.removeEventListener('pointerup', done);
      window.removeEventListener('pointercancel', done);
      window.removeEventListener('pointermove', move);
      if (held || ev.type === 'pointercancel' || (!holds && !k.double)) return; // plain keys already sent
      if (!k.double) { press('tap'); return; }
      const waiting = pendingTap.get(k.id);
      if (waiting) { clearTimeout(waiting); pendingTap.delete(k.id); haptic('double'); press('double'); return; }
      pendingTap.set(k.id, setTimeout(() => { pendingTap.delete(k.id); press('tap'); }, DOUBLE_MS));
    };
    // sliding off the key cancels a long press
    const move = (ev) => { if (ev.pointerId === e.pointerId && holdTimer && Math.hypot(ev.clientX - x0, ev.clientY - y0) > 14) { clearTimeout(holdTimer); holdTimer = null; el.classList.remove('holding'); } };
    window.addEventListener('pointerup', done);
    window.addEventListener('pointercancel', done);
    window.addEventListener('pointermove', move);
    if (!holds && !k.double) press('tap'); // nothing to wait for: send at once
  };
}

/** A press that lasts as long as the finger does. It also ends when the page is hidden or left, as the
 *  finger lifting may never be heard then; if the connection goes, Phosphor lets go by itself. */
function holdDown(e, el, press) {
  press('down');
  const up = (ev) => {
    if (ev.pointerId !== undefined && ev.pointerId !== e.pointerId) return;
    if (ev.type === 'visibilitychange' && !document.hidden) return;
    for (const t of UPS) window.removeEventListener(t, up);
    document.removeEventListener('visibilitychange', up);
    el.classList.remove('down');
    press('up');
  };
  for (const t of UPS) window.addEventListener(t, up);
  document.addEventListener('visibilitychange', up);
}
const UPS = ['pointerup', 'pointercancel', 'blur', 'pagehide'];

/** What a fader or dial shows at v: a time for songs, otherwise a percentage. */
function showLevel(k, el, v) {
  el.dataset.value = v;
  el.style.setProperty('--v', `${v}%`);
  el.style.setProperty('--n', v);
  const val = el.querySelector('.k-val');
  const length = S.states[k.id]?.length;
  if (val) val.textContent = length ? fmtTime((v / 100) * length) : `${v}%`;
}

/** Sends a level at most 20 times a second; only where it was let go for keys that ask for that. */
function levelSender(k, socket) {
  const only = S.actionMap.get(k.action)?.release;
  let sent = 0; let timer = null;
  const send = (v, last) => {
    clearTimeout(timer);
    if (only && !last) return;
    const now = performance.now();
    if (last || now - sent > 50) { socket.send({ t: 'fader', id: k.id, value: v }); sent = now; } else timer = setTimeout(() => { socket.send({ t: 'fader', id: k.id, value: v }); sent = performance.now(); }, 50);
  };
  return send;
}

const SWEEP = 270; // degrees from 0 to 100 on a dial

function startFader(e, k, el, socket, haptic) {
  const dial = el.classList.contains('v-dial');
  // the same way the CSS draws it: up and down only on keys taller than wide
  const vertical = el.classList.contains('tall');
  clearTimeout(wheeling.get(k.id)?.timer); wheeling.delete(k.id);
  el.dataset.drag = '1';
  el.classList.add('down');
  const send = levelSender(k, socket);
  let lastTick = -1;
  // a dial turns by how far the finger goes around it, so touching it doesn't make it jump
  const middle = () => { const r = (el.querySelector('.k-dial') || el).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2, r: r.width / 2 }; };
  const from = Number(el.dataset.value) || 0;
  let turned = from; let was = null; let moved = false;
  const calc = (ev) => {
    if (dial) {
      const c = middle(); const x = ev.clientX - c.x; const y = ev.clientY - c.y;
      if (Math.hypot(x, y) < c.r * 0.2) { was = null; return Math.round(turned); } // no direction to speak of in the very middle
      const at = Math.atan2(y, x) * 180 / Math.PI;
      if (was !== null) { const d = ((at - was + 540) % 360) - 180; if (d) moved = true; turned = Math.max(0, Math.min(100, turned + (d / SWEEP) * 100)); }
      was = at;
      return Math.round(turned);
    }
    // the slider's own track (fader looks draw it smaller than the key), so the level follows the finger
    const t = el.querySelector('.k-track')?.getBoundingClientRect();
    const r = t && t.width > 1 && t.height > 1 ? t : el.getBoundingClientRect();
    const f = vertical ? (r.bottom - ev.clientY) / r.height : (ev.clientX - r.left) / r.width;
    return Math.round(Math.max(0, Math.min(1, f)) * 100);
  };
  const show = (v) => {
    showLevel(k, el, v);
    const tick = Math.floor(v / (dial ? 4 : 10));
    if (tick !== lastTick) { if (lastTick >= 0) haptic('tick'); lastTick = tick; }
  };
  const move = (ev) => { if (ev.pointerId !== e.pointerId) return; const v = calc(ev); if (dial && !moved) return; show(v); send(v); };
  const up = (ev) => {
    if (ev.pointerId !== e.pointerId) return;
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    if (ev.type !== 'pointercancel') { const v = calc(ev); if (!dial || moved) { show(v); send(v, true); } }
    delete el.dataset.drag;
    el.classList.remove('down');
    renderKey(k, el);
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', up);
  move(e);
}

/** Mouse wheel over a fader or dial: 2% a notch. */
const wheeling = new Map(); // key id → { timer }
export function liveWheel(grid, socket) {
  grid.addEventListener('wheel', (e) => {
    const el = e.target.closest('.key');
    const k = el && keyById(el.dataset.id);
    if (!k || !S.actionMap.get(k.action)?.fader || el.classList.contains('down') || !e.deltaY) return;
    e.preventDefault();
    const w = wheeling.get(k.id) || { send: levelSender(k, socket()), rest: 0 };
    wheeling.set(k.id, w);
    w.rest += (e.deltaMode === 0 ? e.deltaY / 100 : e.deltaMode === 1 ? e.deltaY / 3 : e.deltaY) * -2; // touchpads send many small steps
    const by = Math.trunc(w.rest); w.rest -= by;
    el.dataset.drag = '1'; // what comes back from the computer mustn't pull it away meanwhile
    const v = Math.max(0, Math.min(100, (Number(el.dataset.value) || 0) + by));
    if (by) { showLevel(k, el, v); w.send(v); }
    clearTimeout(w.timer);
    w.timer = setTimeout(() => { wheeling.delete(k.id); w.send(Number(el.dataset.value) || 0, true); delete el.dataset.drag; renderKey(k, el); }, 350);
  }, { passive: false });
}
