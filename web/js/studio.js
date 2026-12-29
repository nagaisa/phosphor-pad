// Studio: edit pages, drag actions from the library onto keys, configure keys.
import { S, on, page, keyById, keyAt, box, overlaps, mutate, undo, redo, canUndo, canRedo, saveNow, uid, grid, gridOf, layoutRoot } from './store.js';
import { api } from './api.js';
import { styles } from './packs.js';
import { h, btn, iconBtn, toast, modal, confirmDialog, promptDialog, field, colorInput, segmented, pickFile } from './ui.js';
import { icon, svg, iconKind } from './icons.js';
import { iconPicker } from './iconpicker.js';
import { createDeck, cellFromPoint } from './deck.js';
import { renderKey, place } from './keys.js';
import { openSettings } from './settings.js';
import { previewAlert, previewEverywhere } from './alerts.js';
import { soundPicker } from './alertui.js';
import { allLooks, unsavedLook } from './looks.js';

const PRESETS = [
  { id: 'mini', label: 'Mini', cols: 3, rows: 2 },
  { id: 'standard', label: 'Standard', cols: 5, rows: 3 },
  { id: 'xl', label: 'XL', cols: 8, rows: 4 },
  { id: 'wide', label: 'Wide', cols: 10, rows: 4 },
];

let deck = null;
let els = {};
let exitFn = null;
let narrowTab = 'key';
let library = { query: '', open: new Set(['Media', 'System', 'Navigation']) };

// ───────────────────────── shell ─────────────────────────

export function mountStudio(root, { onExit }) {
  exitFn = onExit;
  S.mode = 'studio';
  S.selected = null;
  S.cell = null;
  deck = createDeck({ editable: true, onPointerDown: onDeckPointer });
  els = {
    bar: h('header.st-bar'),
    left: h('aside.st-left.panel', { dataset: { panel: 'pages' } }),
    inspector: h('section.st-inspector.panel', { dataset: { panel: 'key' } }),
    library: h('aside.st-lib.panel', { dataset: { panel: 'actions' } }),
    tabs: h('nav.st-tabs'),
  };
  const center = h('main.st-center', {}, h('div.st-deck', {}, deck.root), els.inspector);
  els.root = h('div.studio', { dataset: { tab: narrowTab } }, els.bar, h('div.st-body', {}, els.left, center, els.library), els.tabs);
  root.replaceChildren(els.root);
  renderAll();
}

export function unmountStudio() {
  saveNow();
  S.mode = 'deck';
  S.selected = null;
  S.cell = null;
  deck = null;
}

/** Selects a key in the editor (e.g. the one that was open before a reload). */
export function studioSelect(id) { if (S.mode === 'studio' && keyById(id)) select(id); }

export function studioActive() { return S.mode === 'studio' && deck; }

export function renderAll() {
  if (!studioActive()) return;
  renderBar();
  renderLeft();
  deck.render();
  renderInspector();
  renderLibrary();
  renderTabs();
}

export function studioUpdateKey(id) { deck?.update(id); }

on('deck', ({ quiet }) => { if (studioActive() && !quiet) renderAll(); });
on('saving', () => { if (studioActive()) renderBar(); });

function renderBar() {
  const p = page();
  const crumbs = [];
  for (let cur = p; cur; cur = cur.parent ? S.deck.pages[cur.parent] : null) crumbs.unshift(cur);
  els.bar.replaceChildren(
    h('div.brand', {}, h('span.logo', { html: logo() }), h('b', {}, 'Phosphor'), h('span.tag', {}, 'studio')),
    h('nav.crumbs', {}, crumbs.map((c, i) => [i ? h('span.sep', {}, '/') : null,
      h(`button${c.id === p.id ? '.on' : ''}`, { type: 'button', onClick: () => go(c.id) }, c.name)])),
    h('div.grow'),
    h(`span.save.mono${S.saving ? '.busy' : ''}`, {}, S.saving ? 'saving…' : 'saved'),
    iconBtn('undo', 'Undo (Ctrl+Z)', () => undo(), { disabled: !canUndo() }),
    iconBtn('redo', 'Redo (Ctrl+Shift+Z)', () => redo(), { disabled: !canRedo() }),
    iconBtn('settings', 'Settings', () => openSettings()),
    btn('Done', () => exitFn?.(), { cls: 'primary', ic: 'check' }));
}

function renderTabs() {
  const tabs = [['key', 'Key', 'edit'], ['actions', 'Actions', 'plus'], ['pages', 'Pages', 'layers']];
  els.tabs.replaceChildren(...tabs.map(([id, label, ic]) => h(`button${narrowTab === id ? '.on' : ''}`, { type: 'button', onClick: () => { narrowTab = id; els.root.dataset.tab = id; renderTabs(); } }, icon(ic, 16), label)));
}

function showTab(id) {
  if (narrowTab === id) return;
  narrowTab = id;
  if (els.root) els.root.dataset.tab = id;
  renderTabs();
}

export { go as studioGo };

function go(pageId) {
  if (!S.deck.pages[pageId]) return;
  S.pageId = pageId;
  S.selected = null;
  S.cell = null;
  try { localStorage.setItem('phosphor.page', pageId); } catch { /* ignore */ }
  renderAll();
}

function select(id, cell = null) {
  S.selected = id;
  S.cell = cell;
  deck.render();
  renderInspector();
  if (id || cell) showTab('key');
}

const logo = () => '<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2"><rect x="2.5" y="3.5" width="19" height="14" rx="1"/><path d="M8 21h8M12 17.5V21"/><path d="M6.5 8l3 2.5-3 2.5" stroke-linecap="square"/><path d="M11.5 13.5h5" stroke-width="2.4"/></svg>';

// ───────────────────────── geometry ─────────────────────────

// r: a box in cell units (see box()); half keys are half a cell tall
const fits = (p, r, ignore = []) => r.x >= 0 && r.y >= 0 && r.x + r.w <= grid().cols && r.y + r.h <= grid().rows
  && !p.keys.some((k) => !ignore.includes(k.id) && overlaps(r, box(k)));

function bestSize(p, x, y, [w, hgt], ignore = []) {
  for (let ww = w; ww >= 1; ww--) for (let hh = hgt; hh >= 1; hh--) if (fits(p, { x, y, w: ww, h: hh }, ignore)) return [ww, hh];
  return null;
}

/** A free half cell: {x, y, half}. */
function freeHalf(p) {
  for (let y = 0; y < grid().rows; y++) for (let x = 0; x < grid().cols; x++) {
    for (const half of ['top', 'bottom']) if (fits(p, box({ x, y, w: 1, h: 1, half }))) return { x, y, half };
  }
  return null;
}

/** Where a drop at cell c lands: a whole cell, or the top / bottom half next to a half key. */
function spotAt(c) {
  const p = page();
  if (!keyAt(c.x, c.y, p)) return { x: c.x, y: c.y, half: null };
  const half = c.top ? 'top' : 'bottom';
  const k = keyAt(c.x, c.y, p, half);
  return k && !k.half ? { x: c.x, y: c.y, half: null } : { x: c.x, y: c.y, half };
}

function freeSpot(p, w = 1, hgt = 1) {
  for (let y = 0; y <= grid().rows - hgt; y++) for (let x = 0; x <= grid().cols - w; x++) if (fits(p, { x, y, w, h: hgt })) return { x, y };
  return null;
}

// ───────────────────────── deck pointer ─────────────────────────

function onDeckPointer(e, k, cell, el) {
  e.preventDefault();
  if (!k) { select(null, cell); return; }
  if (e.target.closest('.k-resize')) { startResize(e, k, el); return; }
  const start = { x: e.clientX, y: e.clientY };
  const grab = cellFromPoint(deck.grid, e.clientX, e.clientY);
  const off = { x: Math.max(0, Math.min(k.w - 1, grab.x - k.x)), y: Math.max(0, Math.min(k.h - 1, grab.y - k.y)) };
  let dragging = false; let ghost = null; let target = null; let pageDrop = null;

  const move = (ev) => {
    const dx = ev.clientX - start.x; const dy = ev.clientY - start.y;
    if (!dragging) {
      if (Math.hypot(dx, dy) < 6) return;
      dragging = true;
      el.classList.add('lift');
      ghost = h('div.drop-ghost');
      deck.grid.append(ghost);
      document.body.classList.add('dragging');
    }
    el.style.transform = `translate(${dx}px, ${dy}px)`;
    const over = document.elementFromPoint(ev.clientX, ev.clientY)?.closest('[data-page-drop]');
    pageDrop?.classList.remove('drop');
    pageDrop = over && over.dataset.pageDrop !== S.pageId ? over : null;
    if (pageDrop) { pageDrop.classList.add('drop'); ghost.hidden = true; target = null; return; }
    ghost.hidden = false;
    const c = cellFromPoint(deck.grid, ev.clientX, ev.clientY);
    const nx = Math.max(0, Math.min(grid().cols - k.w, c.x - off.x));
    const ny = Math.max(0, Math.min(grid().rows - k.h, c.y - off.y));
    const half = k.half ? (c.top ? 'top' : 'bottom') : null; // a half key lands in the half under the pointer
    const p = page();
    const rect = box({ x: nx, y: ny, w: k.w, h: k.h, half });
    const hits = p.keys.filter((o) => o.id !== k.id && overlaps(rect, box(o)));
    let swap = null; let swapHalf = null; let ok = !hits.length;
    if (hits.length === 1) {
      const o = hits[0];
      swapHalf = o.half ? (k.half || 'top') : null;
      const spot = box({ x: k.x, y: k.y, w: o.w, h: o.h, half: swapHalf });
      if (fits(p, spot, [k.id, o.id]) && !overlaps(spot, rect)) { ok = true; swap = o.id; }
    }
    target = { x: nx, y: ny, half, ok, swap, swapHalf };
    place(ghost, rect);
    ghost.classList.toggle('bad', !ok);
  };
  const up = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    document.body.classList.remove('dragging');
    if (!dragging) { select(k.id, { x: k.x, y: k.y, half: k.half || null }); return; }
    el.classList.remove('lift');
    el.style.transform = '';
    ghost?.remove();
    if (pageDrop) { pageDrop.classList.remove('drop'); moveToPage(k.id, pageDrop.dataset.pageDrop); return; }
    if (!target?.ok || (target.x === k.x && target.y === k.y && target.half === (k.half || null))) return;
    mutate(() => {
      const me = keyById(k.id);
      if (target.swap) { const o = keyById(target.swap); o.x = me.x; o.y = me.y; if (o.half) o.half = target.swapHalf; }
      me.x = target.x; me.y = target.y;
      if (me.half) me.half = target.half;
    });
    S.selected = k.id;
    renderAll();
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', up);
}

function startResize(e, k, el) {
  e.stopPropagation();
  let size = { w: k.w, h: k.h };
  el.classList.add('resizing');
  const move = (ev) => {
    const c = cellFromPoint(deck.grid, ev.clientX, ev.clientY);
    const w = Math.max(1, Math.min(grid().cols - k.x, c.x - k.x + 1));
    const hh = k.half ? 1 : Math.max(1, Math.min(grid().rows - k.y, c.y - k.y + 1)); // half keys only get wider
    const b = box({ x: k.x, y: k.y, w, h: hh, half: k.half });
    if ((w !== size.w || hh !== size.h) && fits(page(), b, [k.id])) {
      size = { w, h: hh };
      place(el, b);
    }
  };
  const up = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    el.classList.remove('resizing');
    if (size.w !== k.w || size.h !== k.h) mutate(() => { const me = keyById(k.id); me.w = size.w; me.h = size.h; });
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
}

function moveToPage(id, pageId) {
  const dest = S.deck.pages[pageId];
  const k = keyById(id);
  if (!dest || !k) return;
  let spot = k.half ? null : freeSpot(dest, k.w, k.h); let w = k.w; let hh = k.h;
  if (k.half) { spot = freeHalf(dest); w = 1; hh = 1; }
  if (!spot && !k.half) { spot = freeSpot(dest); w = 1; hh = 1; }
  if (!spot) { toast(`No room on “${dest.name}”`, 'warn'); return; }
  mutate((d) => {
    const from = d.pages[S.pageId];
    const [moved] = from.keys.splice(from.keys.findIndex((x) => x.id === id), 1);
    Object.assign(moved, spot, { w, h: hh });
    d.pages[pageId].keys.push(moved);
  });
  S.selected = null;
  toast(`Moved to ${dest.name}`, 'success');
  renderAll();
}

// ───────────────────────── assigning actions ─────────────────────────

function defaultsFor(a) {
  const s = { ...(a.defaults || {}) };
  for (const f of a.fields || []) if ('default' in f && !(f.key in s)) s[f.key] = f.default;
  return s;
}

function newKey(props) {
  return { id: uid('k_'), x: 0, y: 0, w: 1, h: 1, action: null, settings: {}, title: '', icon: '', style: {}, ...props };
}

/** Put action `actionId` on the key at (x, y), creating the key if the spot is empty. */
function assign(actionId, x, y, half = null) {
  const a = S.actionMap.get(actionId);
  if (!a) return;
  const p = page();
  const existing = keyAt(x, y, p, half);
  let keyId = existing?.id;
  if (!existing && !half) {
    const size = bestSize(p, x, y, a.size || [1, 1]);
    if (!size) { toast('That spot is taken', 'warn'); return; }
  }
  mutate((d) => {
    const pg = d.pages[S.pageId];
    let k;
    if (existing) {
      k = pg.keys.find((q) => q.id === existing.id);
      k.action = actionId;
      k.settings = defaultsFor(a);
      k.title = '';
      if (iconKind(k.icon) !== 'image') k.icon = '';
      const grow = k.half ? null : bestSize(pg, k.x, k.y, [Math.max(k.w, a.size[0]), Math.max(k.h, a.size[1])], [k.id]);
      if (grow && (a.size[0] > 1 || a.size[1] > 1)) [k.w, k.h] = grow;
    } else if (half) {
      k = newKey({ x, y, half, action: actionId, settings: defaultsFor(a) }); // the free half next to a half key
      pg.keys.push(k);
      keyId = k.id;
    } else {
      const [w, hh] = bestSize(pg, x, y, a.size || [1, 1]);
      k = newKey({ x, y, w, h: hh, action: actionId, settings: defaultsFor(a) });
      pg.keys.push(k);
      keyId = k.id;
    }
    if (actionId === 'core.folder') {
      const pid = uid('p_');
      const n = Object.values(d.pages).filter((q) => q.parent === S.pageId).length + 1;
      d.pages[pid] = { id: pid, name: `Folder ${n}`, parent: S.pageId, keys: [newKey({ action: 'core.back', settings: {} })] };
      k.settings.page = pid;
    }
  }, { quiet: true });
  select(keyId, { x, y, half });
  renderLeft();
  renderBar();
}

// ───────────────────────── library ─────────────────────────

function renderLibrary() {
  const q = library.query.trim().toLowerCase();
  const groups = new Map();
  for (const a of S.actions) {
    if (q && !`${a.name} ${a.description} ${a.category}`.toLowerCase().includes(q)) continue;
    if (!groups.has(a.category)) groups.set(a.category, []);
    groups.get(a.category).push(a);
  }
  const order = ['Media', 'System', 'Navigation', 'Widgets', 'OBS Studio', 'Web'];
  const cats = [...groups.keys()].sort((x, y) => ((order.indexOf(x) + 1 || 99) - (order.indexOf(y) + 1 || 99)) || x.localeCompare(y));
  const search = h('div.lib-search', {}, icon('search', 15), h('input', {
    placeholder: 'Search actions', value: library.query,
    onInput: (e) => { library.query = e.target.value; const pos = e.target.selectionStart; renderLibrary(); const i = els.library.querySelector('input'); i.focus(); i.setSelectionRange(pos, pos); },
  }));
  const list = h('div.lib-list', {}, cats.map((cat) => {
    const open = q || library.open.has(cat);
    return h(`section.lib-cat${open ? '.open' : ''}`, {},
      h('button.lib-head', { type: 'button', onClick: () => { library.open.has(cat) ? library.open.delete(cat) : library.open.add(cat); renderLibrary(); } },
        icon(open ? 'chevron-down' : 'chevron-right', 14), h('span', {}, cat), h('span.count.mono', {}, groups.get(cat).length)),
      open ? h('div.lib-items', {}, groups.get(cat).map(libItem)) : null);
  }));
  els.library.replaceChildren(
    h('div.panel-head', {}, h('h3.mono', {}, 'Actions'), iconBtn('plug', 'Manage plugins', () => openSettings('plugins'))),
    search, list,
    h('p.lib-hint', {}, matchMedia('(pointer: coarse)').matches
      ? 'Select a key and tap an action, or hold an action a moment (or slide it sideways) and drag it onto a key. Swipe up and down to scroll.'
      : 'Drag an action onto a key, or select a key and tap an action.'));
}

function libItem(a) {
  const el = h('div.lib-item', { title: a.description, tabIndex: 0, role: 'button',
    onKeydown: (e) => { if (e.key === 'Enter') tapAssign(a); } },
  h('span.lib-icon', { html: a.icon?.startsWith('i:') ? svg(a.icon.slice(2), 18) : '' }, a.icon?.startsWith('i:') ? null : a.icon),
  h('span.lib-name', {}, a.name),
  a.size && (a.size[0] > 1 || a.size[1] > 1) ? h('span.lib-size.mono', {}, `${a.size[0]}×${a.size[1]}`) : null,
  a.live ? h('span.lib-live', { title: 'Live: shows information' }) : null);
  el.addEventListener('pointerdown', (e) => startLibraryDrag(e, a, el));
  return el;
}

function tapAssign(a) {
  const target = S.selected ? keyById(S.selected) : null;
  const cell = target ? { x: target.x, y: target.y, half: target.half || null } : S.cell;
  if (!cell) {
    const spot = freeSpot(page(), ...(a.size || [1, 1])) || freeSpot(page());
    if (!spot) { toast('This page is full. Select a key to replace its action.', 'warn'); return; }
    assign(a.id, spot.x, spot.y);
    return;
  }
  assign(a.id, cell.x, cell.y, cell.half || null);
}

/** Dragging an action out of the list. With a mouse it drags as soon as it moves. On a touch screen the
 *  list has to scroll, so a swipe up or down scrolls it; an action is picked up by holding it a moment,
 *  or by sliding it sideways (towards the deck). A tap still assigns it. */
const HOLD_TO_DRAG = 300;
function startLibraryDrag(e, a, el) {
  if (e.button > 0) return;
  const touch = e.pointerType !== 'mouse';
  const start = { x: e.clientX, y: e.clientY };
  let ghost = null; let hover = null;
  let armed = !touch;
  const armTimer = touch ? setTimeout(() => { armed = true; el.classList.add('lib-armed'); }, HOLD_TO_DRAG) : 0;
  // once picked up, the finger moving mustn't scroll the list instead
  const noScroll = (ev) => { if (armed && ev.cancelable) ev.preventDefault(); };
  if (touch) window.addEventListener('touchmove', noScroll, { passive: false });
  const move = (ev) => {
    if (!ghost) {
      const dx = ev.clientX - start.x; const dy = ev.clientY - start.y;
      if (Math.hypot(dx, dy) < (touch ? 10 : 6)) return;
      if (!armed) {
        if (Math.abs(dx) > Math.abs(dy) * 1.5) armed = true; // sideways: pull it out
        else { finish(); return; } // up or down: that's a scroll
      }
      clearTimeout(armTimer);
      ghost = h('div.lib-ghost', {}, el.querySelector('.lib-icon').cloneNode(true), h('span', {}, a.name));
      document.body.append(ghost);
      document.body.classList.add('dragging');
    }
    ghost.style.transform = `translate(${ev.clientX + 12}px, ${ev.clientY + 12}px)`;
    hover?.classList.remove('drop-target');
    const c = cellFromPoint(deck.grid, ev.clientX, ev.clientY);
    hover = null;
    if (c.inside) {
      const at = spotAt(c);
      const k = keyAt(at.x, at.y, page(), at.half);
      hover = k ? deck.grid.querySelector(`.key[data-id="${CSS.escape(k.id)}"]`)
        : deck.grid.querySelector(`.cell[data-x="${at.x}"][data-y="${at.y}"]${at.half ? `[data-half="${at.half}"]` : ':not([data-half])'}`);
      hover?.classList.add('drop-target');
    }
  };
  const finish = () => {
    clearTimeout(armTimer);
    el.classList.remove('lib-armed');
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    window.removeEventListener('touchmove', noScroll);
  };
  const up = (ev) => {
    finish();
    document.body.classList.remove('dragging');
    hover?.classList.remove('drop-target');
    if (!ghost) { if (ev.type === 'pointerup') tapAssign(a); return; }
    ghost.remove();
    const c = cellFromPoint(deck.grid, ev.clientX, ev.clientY);
    if (ev.type === 'pointerup' && c.inside) { const at = spotAt(c); assign(a.id, at.x, at.y, at.half); }
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', up);
}

// ───────────────────────── pages & deck size ─────────────────────────

function pageTree() {
  const pages = Object.values(S.deck.pages);
  const out = [];
  const walk = (parent, depth) => {
    for (const p of pages.filter((q) => (q.parent || null) === parent)) {
      out.push({ ...p, depth });
      walk(p.id, depth + 1);
    }
  };
  walk(null, 0);
  return out;
}

function renderLeft() {
  const tree = pageTree();
  const g = grid();
  const root = layoutRoot(S.deck, S.pageId);
  const preset = PRESETS.find((p) => p.cols === g.cols && p.rows === g.rows)?.id || 'custom';
  const roots = Object.values(S.deck.pages).filter((p) => !p.parent);
  const allSame = roots.every((p) => { const o = gridOf(S.deck, p.id); return o.cols === g.cols && o.rows === g.rows; });
  els.left.replaceChildren(
    h('div.panel-head', {}, h('h3.mono', {}, 'Pages'), iconBtn('plus', 'New page', () => addPage(null))),
    h('ul.pages', {}, tree.map((p) => h(`li${p.id === S.pageId ? '.on' : ''}`, { style: { '--d': p.depth } },
      h('button', { type: 'button', dataset: { pageDrop: p.id }, onClick: () => go(p.id) },
        icon(p.id === S.deck.home ? 'home' : p.parent ? 'folder' : 'file', 14),
        h('span', {}, p.name),
        h('span.count.mono', {}, p.keys.length))))),
    h('div.panel-head', {}, h('h3.mono', {}, 'Layout size')),
    h('p.lib-hint.size-for', {}, `For “${root?.name || 'this layout'}”`, Object.values(S.deck.pages).some((p) => p.parent && layoutRoot(S.deck, p.id) === root) ? ' and its sub-pages' : '', '. Each layout can have its own grid.'),
    h('div.presets', {}, [...PRESETS, { id: 'custom', label: 'Custom' }].map((pr) => h(`button${pr.id === preset ? '.on' : ''}`, {
      type: 'button', onClick: () => pr.id !== 'custom' && resizeLayout(pr.cols, pr.rows),
    }, h('span.pv', { style: { '--c': pr.cols || g.cols, '--r': pr.rows || g.rows } }, Array.from({ length: (pr.cols || g.cols) * (pr.rows || g.rows) }, () => h('i'))),
    h('span', {}, pr.label), h('span.mono.dim', {}, pr.cols ? `${pr.cols}×${pr.rows}` : `${g.cols}×${g.rows}`)))),
    h('div.steppers', {},
      stepper('Columns', g.cols, 1, 16, (v) => resizeLayout(v, g.rows)),
      stepper('Rows', g.rows, 1, 12, (v) => resizeLayout(g.cols, v))),
    ...(roots.length > 1 && !allSame
      ? [btn(`Use ${g.cols}×${g.rows} for all layouts`, () => resizeLayout(g.cols, g.rows, { all: true }), { cls: 'sm ghost size-all', ic: 'layers' })]
      : []),
    layoutLook(root));
}

/** A layout can wear one of the saved looks instead of the deck's own. */
function layoutLook(root) {
  if (!root) return null;
  const looks = allLooks(S.deck);
  const cur = looks.some((l) => l.id === root.look) ? root.look : '';
  return h('div.layout-look', {},
    h('div.panel-head', {}, h('h3.mono', {}, 'Layout look')),
    h('p.lib-hint', {}, looks.length
      ? `“${root.name}” and its sub-pages can wear a saved look of their own, e.g. red HUD for games. Settings → Look still changes the deck’s own look.`
      : 'Save a look first (Settings → Look), then a layout can wear it.'),
    looks.length ? h('select.in', { value: cur, 'aria-label': 'Layout look', onChange: (e) => {
      const v = e.target.value || null;
      mutate((d) => { d.pages[root.id].look = v; });
    } }, h('option', { value: '' }, 'The deck’s look'), looks.map((l) => h('option', { value: l.id, selected: l.id === cur }, l.name))) : null);
}

function stepper(label, value, min, max, set) {
  return h('div.stepper', {}, h('span.lbl', {}, label),
    h('div', {}, iconBtn('minus', `Fewer ${label.toLowerCase()}`, () => value > min && set(value - 1)), h('b.mono', {}, value), iconBtn('plus', `More ${label.toLowerCase()}`, () => value < max && set(value + 1))));
}

/** Resize the current layout (and its sub-pages), or with `all` every layout. */
async function resizeLayout(cols, rows, { all = false } = {}) {
  const d = S.deck;
  const root = layoutRoot(d, S.pageId);
  if (!root) return;
  const cur = gridOf(d, root.id);
  if (!all && cur.cols === cols && cur.rows === rows) return;
  const targets = new Set(all ? Object.values(d.pages).filter((p) => !p.parent).map((p) => p.id) : [root.id]);
  const affected = Object.values(d.pages).filter((p) => targets.has(layoutRoot(d, p.id)?.id));
  const lost = affected.reduce((n, p) => n + p.keys.filter((k) => k.x + k.w > cols || k.y + k.h > rows).length, 0);
  const what = all ? 'every layout' : `“${root.name}”`;
  if (lost && !await confirmDialog(`Make ${what} smaller?`, `${lost} key${lost > 1 ? 's' : ''} won’t fit and will be removed. You can undo this.`, { ok: 'Resize' })) return;
  mutate((dd) => {
    for (const id of targets) { dd.pages[id].cols = cols; dd.pages[id].rows = rows; }
    for (const p of affected) dd.pages[p.id].keys = dd.pages[p.id].keys.filter((k) => k.x + k.w <= cols && k.y + k.h <= rows);
    // The deck size is the default for new layouts and follows the latest choice. Layouts still
    // using the old default keep their size: pin it to them first.
    for (const p of Object.values(dd.pages)) if (!p.parent && !(p.cols && p.rows)) { p.cols = dd.cols; p.rows = dd.rows; }
    dd.cols = cols; dd.rows = rows;
    dd.preset = PRESETS.find((p) => p.cols === cols && p.rows === rows)?.id || 'custom';
  });
}

async function addPage(parent) {
  const name = await promptDialog('New page', { label: 'Name', value: `Page ${Object.keys(S.deck.pages).length + 1}`, ok: 'Create' });
  if (!name) return;
  const id = uid('p_');
  mutate((d) => { d.pages[id] = { id, name, parent, keys: parent ? [newKey({ action: 'core.back' })] : [] }; }, { quiet: true });
  go(id);
}

// ───────────────────────── inspector ─────────────────────────

function editKey(fn, { tag = null, rerender = false } = {}) {
  const id = S.selected;
  mutate(() => { const k = keyById(id); if (k) fn(k); }, { tag, quiet: true });
  deck.update(id);
  if (rerender) renderInspector();
  const prev = els.inspector.querySelector('.ins-preview');
  if (prev) { const k = keyById(id); if (k) prev.replaceChildren(previewKey(k)); }
}

function previewKey(k) {
  const el = renderKey({ ...k, x: 0, y: 0 });
  el.classList.remove('sel');
  el.querySelector('.k-resize')?.remove();
  el.style.gridColumn = el.style.gridRow = '';
  const b = box(k);
  return h('div.mini-key', { style: { '--aspect': `${b.w} / ${b.h}` } }, el);
}

function renderInspector() {
  if (!deck) return;
  const k = S.selected ? keyById(S.selected) : null;
  if (k) els.inspector.replaceChildren(keyInspector(k));
  else if (S.cell) els.inspector.replaceChildren(emptyInspector(S.cell));
  else els.inspector.replaceChildren(pageInspector());
}

const sec = (title, ...kids) => h('section.ins-sec', {}, title ? h('h4.mono', {}, title) : null, ...kids);

function actionSelect(value, onPick, { allowNone = true, exclude = [], noneLabel = '— no action —' } = {}) {
  const cats = new Map();
  for (const a of S.actions) { if (exclude.includes(a.id)) continue; if (!cats.has(a.category)) cats.set(a.category, []); cats.get(a.category).push(a); }
  return h('select.in', { value: value || '', onChange: (e) => onPick(e.target.value || null) },
    allowNone ? h('option', { value: '' }, noneLabel) : null,
    [...cats].map(([c, list]) => h('optgroup', { label: c }, list.map((a) => h('option', { value: a.id }, a.name)))));
}

function emptyInspector(cell) {
  const popular = ['media.now-playing', 'media.play-pause', 'system.run', 'system.hotkey', 'core.folder', 'core.open-url', 'widgets.clock', 'system.mic-mute']
    .map((id) => S.actionMap.get(id)).filter(Boolean);
  return h('div.ins', {},
    h('div.ins-head', {}, h('div.ins-preview.empty', {}, h('div.mini-key', {}, h('div.key.blank'))),
      h('div.ins-titles', {}, h('span.mono.dim', {}, `KEY ${cell.x + 1}·${cell.y + 1}${cell.half ? ` · ${cell.half.toUpperCase()} HALF` : ''}`), h('h3', {}, cell.half ? 'Empty half key' : 'Empty key'))),
    h('div.ins-cols', {},
      sec('Quick add', h('div.quick', {}, popular.map((a) => h('button', { type: 'button', onClick: () => assign(a.id, cell.x, cell.y, cell.half || null) },
        h('span', { html: svg(a.icon.slice(2), 18) }), h('span', {}, a.name))))),
      sec('Any action', actionSelect('', (id) => id && assign(id, cell.x, cell.y, cell.half || null), { allowNone: true }),
        h('p.help', {}, 'Or drag any action from the library onto a key.'),
        S.clipboard ? btn('Paste key here', () => paste(cell), { ic: 'clipboard' }) : null)));
}

function keyInspector(k) {
  const a = k.action ? S.actionMap.get(k.action) : null;
  const style = k.style || {};
  const fields = fieldsFor(a, () => keyById(k.id)?.settings,
    (key, v, rerender) => editKey((kk) => { kk.settings[key] = v; }, { tag: `s:${k.id}:${key}`, rerender }),
    (def, val) => (def.type === 'steps' ? stepsEditor(k.id, def, val) : null), false,
    (all) => editKey((kk) => { kk.settings = { ...all }; }, { rerender: true }));

  const actionSec = sec('Action',
    h('div.row', {}, actionSelect(k.action, (id) => {
      if (!id) editKey((kk) => { kk.action = null; kk.settings = {}; }, { rerender: true });
      else assign(id, k.x, k.y, k.half || null);
    })),
    a ? h('p.help', {}, a.description) : k.action ? h('p.warn', {}, `“${k.action}” is not available. Turn its plugin on in Settings → Plugins.`) : null,
    fields.length ? h('div.fields', {}, fields) : null,
    k.action === 'core.folder' && k.settings.page ? btn('Open folder', () => go(k.settings.page), { ic: 'folder-open', cls: 'sm' }) : null);

  const iconValue = k.icon;
  const iconPreview = h('div.icon-now', { html: iconValue?.startsWith('i:') ? svg(iconValue.slice(2), 22) : '' },
    iconKind(iconValue) === 'image' ? h('img', { src: iconValue, alt: '' }) : iconKind(iconValue) === 'text' ? iconValue : !iconValue ? h('span.dim.mono', {}, 'auto') : null);

  // Height: whole cells, or the top / bottom half of a row (two half keys share a cell)
  const setHeight = (v) => {
    const cur = keyById(k.id);
    const next = v === 'full' ? { x: cur.x, y: cur.y, w: cur.w, h: 1 } : { x: cur.x, y: cur.y, w: cur.w, h: 1, half: v };
    if (!fits(page(), box(next), [k.id])) {
      toast(v === 'full' ? 'The other half of this cell is in use' : 'That half is in use', 'warn');
      renderInspector();
      return;
    }
    editKey((kk) => { kk.h = 1; if (v === 'full') delete kk.half; else kk.half = v; }, { rerender: true });
    S.cell = { x: cur.x, y: cur.y, half: v === 'full' ? null : v };
    deck.render();
  };
  const heightRow = h('div.fld', {}, h('label.lbl', {}, 'Height'),
    segmented([{ value: 'full', label: 'Full' }, { value: 'top', label: 'Top half' }, { value: 'bottom', label: 'Bottom half' }],
      k.half || 'full', setHeight, { small: true }),
    h('span.help', {}, k.half ? 'Half keys share a cell: put another half key in the other half (e.g. CPU on top, RAM below). Drag the corner to make it wider.'
      : 'Make it a half key to fit two in one cell.'));

  const lookSec = sec('Appearance',
    a?.fader ? h('div.fld', {}, h('label.lbl', {}, 'Control'),
      segmented([{ value: 'fader', label: 'Fader' }, { value: 'dial', label: 'Dial' }], style.dial ? 'dial' : 'fader',
        (v) => editKey((kk) => { kk.style = { ...kk.style, dial: v === 'dial' || undefined }; }, { rerender: true }), { small: true }),
      h('span.help', {}, style.dial ? 'Turn it by dragging around it, or scroll over it. Fits a single key.' : 'Drag along it, or scroll over it. A dial does the same in less space.')) : null,
    a?.fader && !style.dial ? h('div.fld', {}, h('label.lbl', {}, 'Fader look'),
      segmented([{ value: '', label: 'Deck’s' }, ...styles('faderStyle')],
        style.faderStyle || '', (v) => editKey((kk) => { kk.style = { ...kk.style, faderStyle: v || undefined }; }, { rerender: true }), { small: true })) : null,
    heightRow,
    h('div.fld', {}, h('label.lbl', {}, 'Title'),
      h('div.row', {},
        h('input.in', { value: k.title, placeholder: a ? 'auto' : 'Title', onInput: (e) => editKey((kk) => { kk.title = e.target.value; }, { tag: `t:${k.id}` }) }),
        segmented([{ value: 'top', icon: 'arrow-up', title: 'Title at top' }, { value: 'middle', icon: 'minus', title: 'Title in the middle' }, { value: 'bottom', icon: 'arrow-down', title: 'Title at bottom' }],
          style.titlePos || 'bottom', (v) => editKey((kk) => { kk.style = { ...kk.style, titlePos: v }; }), { small: true }),
        iconBtn(style.hideTitle ? 'eye' : 'x', style.hideTitle ? 'Show title' : 'Hide title', () => editKey((kk) => { kk.style = { ...kk.style, hideTitle: !kk.style.hideTitle }; }, { rerender: true }), { class: style.hideTitle ? 'on' : '' }))),
    h('div.fld', {}, h('label.lbl', {}, 'Icon'),
      h('div.row', {}, iconPreview,
        btn('Choose', () => iconPicker((v) => editKey((kk) => { kk.icon = v; }, { rerender: true })), { cls: 'sm', ic: 'grid' }),
        btn('Image', () => uploadImage((url) => editKey((kk) => { kk.icon = url; }, { rerender: true })), { cls: 'sm', ic: 'image' }),
        iconValue ? iconBtn('x', 'Reset icon', () => editKey((kk) => { kk.icon = ''; }, { rerender: true })) : null)),
    h('div.cols2', {},
      h('div.fld', {}, h('label.lbl', {}, 'Background'), colorInput(style.bg || '', (v) => editKey((kk) => { kk.style = { ...kk.style, bg: v || undefined }; }, { tag: `bg:${k.id}` }))),
      h('div.fld', {}, h('label.lbl', {}, 'Text'), colorInput(style.fg || '', (v) => editKey((kk) => { kk.style = { ...kk.style, fg: v || undefined }; }, { tag: `fg:${k.id}` })))),
    h('div.cols2', {},
      field({ key: 'fit', label: 'Long title', type: 'select', options: [
        { value: '', label: `Deck default (${{ shrink: 'shrink', scroll: 'scroll', wrap: 'wrap' }[S.deck.theme.titleFit || 'shrink']})` },
        { value: 'shrink', label: 'Shrink to fit' }, { value: 'scroll', label: 'Scroll (rolling)' }, { value: 'wrap', label: 'Wrap' }] },
      style.titleFit || '', (v) => editKey((kk) => { kk.style = { ...kk.style, titleFit: v || undefined }; }, { rerender: true })),
      field({ key: 'ts', label: 'Title size', type: 'range', min: 0, max: 40, unit: 'px', help: '0 = fits the key' }, style.titleSize || 0,
        (v) => editKey((kk) => { kk.style = { ...kk.style, titleSize: v || undefined }; }, { tag: `ts:${k.id}` }))));

  return h('div.ins', {},
    h('div.ins-head', {},
      h('div.ins-preview', {}, previewKey(k), k.toggle ? previewOn(k) : null),
      h('div.ins-titles', {}, h('span.mono.dim', {}, `${a ? a.category.toUpperCase() : 'KEY'} · ${k.w}×${k.half ? '½' : k.h}`), h('h3', {}, a?.name || (k.action ? 'Missing action' : 'Blank key'))),
      h('div.ins-tools', {},
        iconBtn('copy', 'Copy key (Ctrl+C)', () => copy(k.id)),
        iconBtn('trash', 'Delete key (Delete)', () => removeKey(k.id)),
        iconBtn('x', 'Deselect (Esc)', () => select(null)))),
    h('div.ins-cols', {}, actionSec, lookSec, pressSec(k)));
}

const enc = encodeURIComponent;

/** The controls for an action's settings. get() reads them, set(key, value, rerender) changes one.
 *  A field with `only` shows just while another setting has one of the given values; one with `solo` only
 *  makes sense on a key of its own, not as a step. */
function fieldsFor(a, get, set, custom = null, step = false, setAll = null) {
  const all = (a?.fields || []).filter((f) => !(step && f.solo));
  const now = { ...(a ? defaultsFor(a) : {}), ...get() };
  const steers = new Set(all.flatMap((f) => Object.keys(f.only || {})));
  const pages = pageTree().map((p) => ({ id: p.id, label: `${'  '.repeat(p.depth)}${p.name}` }));
  const looks = allLooks(S.deck);
  const suggest = async (key) => (await api('GET', `/api/suggest?action=${enc(a.id)}&field=${enc(key)}&settings=${enc(JSON.stringify({ ...now, ...get() }))}`)).options;
  const shown = all.filter((f) => Object.entries(f.only || {}).every(([k, vals]) => vals.includes(now[k])))
    .map((f) => (f.type === 'alert-preview' ? alertPreviewField(f, () => ({ ...now, ...get() }))
      : f.type === 'auto' ? autoField(f, a, () => ({ ...now, ...get() }), setAll)
      : f.type === 'presets' ? presetsField(f, a, () => ({ ...now, ...get() }), setAll)
      : f.type === 'sound' ? soundField(f, get()?.[f.key], (v) => set(f.key, v, true), () => ({ ...now, ...get() }))
      : f.type === 'image' ? imageField(f, get()?.[f.key], (v) => set(f.key, v, true))
      : field(f, get()?.[f.key], (v) => set(f.key, v, steers.has(f.key)), { pages, looks, suggest, custom: f.type === 'steps' ? custom : null })));
  const reset = setAll ? resetButton(a, get, setAll) : null;
  return reset ? [...shown, reset] : shown;
}

// Reset to defaults puts back these kinds of setting; names, text, commands, pictures, sounds, pages and
// scene steps are kept.
const RESETS = new Set(['select', 'range', 'toggle', 'color']);

/** Settings with every option back at its default, the rest kept. */
function resetSettings(a, cur) {
  const out = { ...(cur || {}) };
  for (const f of a?.fields || []) {
    if (!RESETS.has(f.type)) continue;
    if ('default' in f) out[f.key] = f.default; else delete out[f.key];
  }
  return out;
}

function resetButton(a, get, setAll) {
  const opts = (a?.fields || []).filter((f) => RESETS.has(f.type));
  if (!opts.length) return null;
  const cur = { ...defaultsFor(a), ...(get() || {}) };
  const next = resetSettings(a, cur);
  const changed = opts.some((f) => JSON.stringify(cur[f.key] ?? null) !== JSON.stringify(next[f.key] ?? null));
  return h('div.fld.reset-row', {},
    btn('Reset to defaults', () => { setAll(resetSettings(a, get() || {})); toast('Options back to their defaults (Ctrl+Z undoes it)'); },
      { cls: 'sm', ic: 'undo', disabled: !changed, title: 'Puts every option back as it was on a new key. Names, text, pictures, sounds and steps stay.' }));
}

/** A button that asks the plugin to work settings out (e.g. Music Sync listening to what's playing). The
 *  plugin's route gets the settings now and answers {settings, summary}; the settings are applied together. */
/** Named set-ups kept by the plugin (its `route`): load one into this key, save this key's settings as
 *  one, or delete a saved one. Built-in ones can't be deleted. */
function presetsField(f, a, now, setAll) {
  const base = `/p/${enc(a.id.split('.')[0])}/${f.route}`;
  let list = [];
  const sel = h('select.in', {}, h('option', { value: '' }, 'Loading…'));
  const pick = () => list.find((p) => p.name === sel.value);
  const load = btn('Load', () => {
    const p = pick();
    if (!p || !setAll) return;
    setAll({ ...resetSettings(a, now()), ...p.settings }, true);
    toast(`“${p.name}” loaded into this key (Ctrl+Z undoes it)`, 'success');
  }, { cls: 'sm', ic: 'download', disabled: true });
  const del = btn('Delete', async () => {
    const p = pick();
    if (!p || p.builtin || !await confirmDialog(`Delete “${p.name}”?`, 'Keys set to this preset will say it’s missing.')) return;
    fill((await api('GET', `${base}?delete=${enc(p.name)}`)).presets);
  }, { cls: 'sm', ic: 'trash', disabled: true });
  const save = btn('Save as…', async () => {
    const name = await promptDialog('Save these settings as a preset', { label: 'Name', value: pick() && !pick().builtin ? pick().name : '', help: 'A saved preset with the same name is replaced.' });
    if (!name?.trim()) return;
    const keep = Object.fromEntries(Object.entries(now()).filter(([k]) => !['presets', 'auto'].includes(k)));
    try {
      fill((await api('GET', `${base}?save=${enc(name.trim())}&settings=${enc(JSON.stringify(keep))}`)).presets);
      sel.value = name.trim();
      update();
      toast(`Saved as “${name.trim()}”`, 'success');
    } catch (e) { toast(e.message, 'error'); }
  }, { cls: 'sm', ic: 'save' });
  const update = () => { const p = pick(); load.disabled = !p; del.disabled = !p || p.builtin; };
  sel.addEventListener('change', update);
  const fill = (l) => {
    list = l || [];
    const was = sel.value;
    sel.replaceChildren(h('option', { value: '' }, 'Choose a preset…'), ...list.map((p) => h('option', { value: p.name }, p.builtin ? `${p.name} (built in)` : p.name)));
    if (list.some((p) => p.name === was)) sel.value = was;
    update();
  };
  api('GET', base).then((r) => fill(r.presets)).catch((e) => { sel.replaceChildren(h('option', { value: '' }, e.message)); });
  return h('div.fld', {}, h('span.lbl', {}, f.label), sel, h('div.row.wrap', { style: { marginTop: '6px' } }, load, save, del), f.help ? h('p.help', {}, f.help) : null);
}

const autoNotes = new Map(); // what Auto calculate last said, per key and field, kept while the editor redraws

function autoField(f, a, now, setAll) {
  const at = `${S.selected}:${a.id}:${f.key}`;
  const note = h('p.help', {}, autoNotes.get(at) || f.help || '');
  let busy = false;
  const label = h('span', {}, f.text || f.label);
  const b = btn(label, async () => {
    if (busy || !setAll) return;
    busy = true;
    b.disabled = true;
    const secs = Number(f.seconds || 0);
    const start = Date.now();
    const was = label.textContent;
    const tick = setInterval(() => { label.textContent = secs ? `Listening… ${Math.max(0, Math.ceil(secs - (Date.now() - start) / 1000))} s` : 'Working…'; }, 200);
    try {
      const plugin = a.id.split('.')[0];
      const r = await api('GET', `/p/${enc(plugin)}/${f.route}?settings=${enc(JSON.stringify(now()))}`);
      if (r.summary) autoNotes.set(at, r.summary);
      note.textContent = r.summary || '';
      setAll({ ...now(), ...r.settings }, true);
      toast(r.summary || 'Done', 'success');
    } catch (e) {
      toast(e.message, 'error');
      note.textContent = e.message;
    } finally {
      clearInterval(tick);
      busy = false;
      if (b.isConnected) { b.disabled = false; label.textContent = was; }
    }
  }, { cls: 'sm', ic: 'zap' });
  return h('div.fld', {}, h('span.lbl', {}, f.label), h('div.row', {}, b), note);
}

/** A picture or GIF for a key: uploaded, shown small, removable. The value is its address. */
function imageField(f, value, onChange) {
  return h('div.fld', {}, h('span.lbl', {}, f.label),
    h('div.row.wrap', {},
      value ? h('img.img-pick', { src: value, alt: '' }) : h('span.mono.dim', { style: { marginRight: '8px' } }, 'None yet'),
      btn(value ? 'Change…' : 'Upload…', () => uploadImage((url) => onChange(url)), { cls: 'sm', ic: 'upload' }),
      value ? btn('Remove', () => onChange(''), { cls: 'sm', ic: 'x' }) : null),
    f.help ? h('p.help', {}, f.help) : null);
}

/** A sound file for a key (see alertui.js). The value is {url, name}; `now()` gives all the key's settings, for the volume. */
function soundField(f, value, onChange, now) {
  return h('div.fld', {}, h('span.lbl', {}, f.label), soundPicker(value, onChange, () => now()[f.volumeKey || 'golive_volume']),
    f.help ? h('p.help', {}, f.help) : null);
}

/** A button that shows the alert a key is set to raise. The field says where to find its parts:
 *  `style` (the setting holding "banner" or "full"), `title` (a setting, or `titleText`), `value`, `detail`. */
function alertPreviewField(f, now) {
  const make = () => {
    const s = now();
    if (f.rings) { // an alarm or timer: as alarm.rs raises it
      const key = S.selected ? keyById(S.selected) : null;
      const min = Number(s.snooze ?? 5);
      return { id: f.id, style: s[f.style] || 'full', level: 'done', title: String(key?.title || s.name || f.titleText).trim(), value: '', detail: f.detail,
        buttons: min > 0 ? [{ label: f.more.replace('{}', min) }] : [], sound: s.ring === 'none' ? '' : (s.ring === 'own' && s.sound?.url) || '/sounds/alarm.mp3', volume: Number(s[f.volume] ?? 80), repeat: true };
    }
    // the key's own picture (a channel's) when it has one, as the real alert would
    const image = S.selected ? S.states[S.selected]?.image : '';
    return { id: f.id || 'preview', style: s[f.style] || 'full', level: f.level || 'done', image: typeof image === 'string' && image.startsWith('https://') ? image : '',
      title: String(s[f.title] || f.titleText || 'Preview').trim(), value: f.value || '', detail: f.detail || '', buttons: (f.buttons || []).map((label) => ({ label })),
      sound: s[f.sound]?.url || '', volume: Number(s[f.volume] ?? 80), repeat: s[f.repeat] !== false };
  };
  return h('div.fld', {}, h('span.lbl', {}, f.label),
    h('div.pv-btns', {},
      btn(f.text || 'Preview', () => previewAlert(make()), { cls: 'sm', ic: 'eye' }),
      btn('Preview on every screen', () => previewEverywhere(make()), { cls: 'sm', ic: 'monitor' })),
    f.help ? h('p.help', {}, f.help) : null);
}

/** Shows how a toggle key looks while it's on. */
function previewOn(k) {
  const fake = `${k.id}__on`;
  S.states[fake] = { ...(S.states[k.id] || {}), on: true };
  const el = previewKey({ ...k, id: fake });
  delete S.states[fake];
  el.classList.add('on-preview');
  el.title = 'How it looks while on';
  return el;
}

/** Picks a second action (long press, double tap, or a toggle's "turn off") and edits its settings.
 *  get(key) → {action, settings} | null, set(key, {action, settings} | null). */
function subAction(k, get, set, tag, noneLabel) {
  const cur = get(k);
  const a = cur?.action ? S.actionMap.get(cur.action) : null;
  const exclude = ['core.multi', 'scenes.scene', ...S.actions.filter((x) => x.fader).map((x) => x.id)];
  return h('div.sub-action', {},
    actionSelect(cur?.action, (id) => editKey((kk) => set(kk, id ? { action: id, settings: defaultsFor(S.actionMap.get(id)) } : null), { rerender: true }), { exclude, noneLabel }),
    cur?.action && !a ? h('p.warn', {}, `“${cur.action}” is not available.`) : null,
    a?.fields?.length ? h('div.fields', {}, fieldsFor(a, () => get(keyById(k.id))?.settings,
      (key, v, rerender) => editKey((kk) => { const c = get(kk); if (c) c.settings = { ...(c.settings || {}), [key]: v }; }, { tag: `${tag}:${k.id}:${key}`, rerender }),
      null, false, (all) => editKey((kk) => { const c = get(kk); if (c) c.settings = { ...all }; }, { rerender: true }))) : null);
}

function pressSec(k) {
  const a = k.action ? S.actionMap.get(k.action) : null;
  if (a?.fader) return sec('Press', h('p.help', {}, 'Faders and dials are dragged, so they can’t be toggles or have long-press / double-tap actions.'));
  const t = k.toggle;
  const setT = (fn, opts) => editKey((kk) => { kk.toggle = { ...kk.toggle }; fn(kk.toggle); }, opts);
  const toggleRow = h('div.gest-row', {},
    field({ key: 'toggle', label: 'Toggle (on / off)', type: 'toggle', help: 'Each tap switches it on or off. While on it lights up and can show a different title, icon and colours.' }, !!t,
      (on) => editKey((kk) => { kk.toggle = on ? { title: '', icon: '', bg: '', fg: '', action: null, settings: {} } : null; }, { rerender: true })),
    t ? h('div.gest', {},
      h('div.cols2', {},
        h('div.fld', {}, h('label.lbl', {}, 'Title when on'), h('input.in', { value: t.title || '', placeholder: 'same', onInput: (e) => setT((tt) => { tt.title = e.target.value; }, { tag: `tt:${k.id}` }) })),
        h('div.fld', {}, h('label.lbl', {}, 'Icon when on'), h('div.row', {},
          h('div.icon-now', { html: t.icon?.startsWith('i:') ? svg(t.icon.slice(2), 22) : '' }, t.icon && !t.icon.startsWith('i:') ? (iconKind(t.icon) === 'image' ? h('img', { src: t.icon, alt: '' }) : t.icon) : !t.icon ? h('span.dim.mono', {}, 'same') : null),
          btn('Choose', () => iconPicker((v) => setT((tt) => { tt.icon = v; }, { rerender: true })), { cls: 'sm', ic: 'grid' }),
          t.icon ? iconBtn('x', 'Same icon as off', () => setT((tt) => { tt.icon = ''; }, { rerender: true })) : null))),
      h('div.cols2', {},
        h('div.fld', {}, h('label.lbl', {}, 'Background when on'), colorInput(t.bg || '', (v) => setT((tt) => { tt.bg = v || ''; }, { tag: `tbg:${k.id}` }))),
        h('div.fld', {}, h('label.lbl', {}, 'Text when on'), colorInput(t.fg || '', (v) => setT((tt) => { tt.fg = v || ''; }, { tag: `tfg:${k.id}` })))),
      h('div.fld', {}, h('label.lbl', {}, 'To turn it off, run'),
        subAction(k, (kk) => (kk.toggle?.action ? kk.toggle : null),
          (kk, v) => { kk.toggle = { ...kk.toggle, action: v?.action || null, settings: v?.settings || {} }; }, 'toff', '— the same action —'),
        h('span.help', {}, 'For things with separate start and stop, like “Start recording” / “Stop recording”.'))) : null);
  const gesture = (prop, label, help) => h('div.gest-row', {},
    h('label.lbl', {}, label),
    subAction(k, (kk) => kk[prop] || null, (kk, v) => { kk[prop] = v; }, prop, '— none —'),
    h('span.help', {}, help));
  return sec('Press',
    h('div.gest', {},
      toggleRow,
      gesture('hold', 'Long press', 'Hold the key for half a second. A bar fills along the bottom while you hold.'),
      gesture('double', 'Double tap', 'Two quick taps. Single taps wait a moment to tell them apart, so only add one if you need it.')));
}

/** A step in a few words, from its settings: "Game · Set to a level · 70%". */
function stepSummary(a, step) {
  const now = { ...defaultsFor(a), ...step.settings };
  const said = (f) => {
    const v = now[f.key];
    if (f.type === 'toggle') return v ? f.label : '';
    if (f.type === 'capture') return (v?.summary || 'not set').replace(/\n/g, ', ');
    if (f.type === 'page') return S.deck.pages[v]?.name || 'no page';
    if (f.type === 'look') return allLooks(S.deck).find((l) => l.id === v)?.name || 'no look';
    if (f.type === 'select') { const o = (f.options || []).find((x) => (x.value ?? x) === v); return o?.label ?? o ?? ''; }
    return v === undefined || v === '' ? f.placeholder || '' : `${v}${f.unit || ''}`;
  };
  const shown = (a.fields || []).filter((f) => f.type !== 'password' && f.type !== 'alert-preview' && f.type !== 'auto' && f.type !== 'presets' && !f.solo && Object.entries(f.only || {}).every(([k, vals]) => vals.includes(now[k])));
  return [...shown.map(said), a.fader ? `${step.value ?? 50}%` : ''].filter(Boolean).join(' · ');
}

let openStep = null; // in a scene only one step is open at a time: "key id:number"

function stepsEditor(keyId, def, steps) {
  const fieldKey = def.key;
  const list = h('div.steps');
  const set = (fn) => { editKey((kk) => { const s = [...(kk.settings[fieldKey] || [])]; fn(s); kk.settings[fieldKey] = s; }, { rerender: true }); };
  const exclude = def.capture ? ['core.multi', 'scenes.scene'] : ['core.multi'];
  if (def.capture) list.append(btn('Capture current setup', () => captureSetup((found, replace) => { openStep = null; set((s) => { if (replace) s.length = 0; s.push(...found); }); }, (steps || []).length), { ic: 'camera' }));
  (steps || []).forEach((step, i) => {
    const a = S.actionMap.get(step.action);
    const edit = (tag, rerender, fn) => editKey((kk) => { const s = [...(kk.settings[fieldKey] || [])]; s[i] = { ...s[i] }; fn(s[i]); kk.settings[fieldKey] = s; }, { tag: `st:${keyId}:${i}:${tag}`, rerender });
    const controls = [
      ...fieldsFor(a, () => keyById(keyId)?.settings[fieldKey]?.[i]?.settings, (key, v, rerender) => edit(key, rerender, (st) => { st.settings = { ...(st.settings || {}), [key]: v }; }), null, true,
        (all) => edit('reset', true, (st) => { st.settings = { ...all }; })),
      // a fader in a list of steps goes to a fixed level
      a?.fader ? field({ key: 'value', label: 'Move to', type: 'range', min: 0, max: 100, unit: '%' }, step.value ?? 50, (v) => edit('value', false, (st) => { st.value = v; })) : null,
    ].filter(Boolean);
    const at = `${keyId}:${i}`;
    const folded = def.capture && a && openStep !== at;
    if (folded) {
      list.append(h('div.step.folded', {}, h('div.step-head', {}, h('span.step-n.mono', {}, String(i + 1).padStart(2, '0')),
        h('button.step-sum', { type: 'button', title: 'Change this step', onClick: () => { openStep = at; renderInspector(); } }, h('b', {}, a.name), h('span', {}, stepSummary(a, step))),
        iconBtn('arrow-up', 'Move up', () => { openStep = null; set((s) => { [s[i - 1], s[i]] = [s[i], s[i - 1]]; }); }, { disabled: i === 0 }),
        iconBtn('trash', 'Remove step', () => { openStep = null; set((s) => s.splice(i, 1)); }))));
      return;
    }
    list.append(h('div.step', {},
      h('div.step-head', {}, h('span.step-n.mono', {}, String(i + 1).padStart(2, '0')),
        actionSelect(step.action, (id) => set((s) => { const to = S.actionMap.get(id); s[i] = { action: id, settings: id ? defaultsFor(to) : {}, ...(to?.fader ? { value: 50 } : {}) }; }), { exclude }),
        def.capture ? iconBtn('check', 'Done with this step', () => { openStep = null; renderInspector(); }) : null,
        iconBtn('arrow-up', 'Move up', () => { openStep = null; set((s) => { [s[i - 1], s[i]] = [s[i], s[i - 1]]; }); }, { disabled: i === 0 }),
        iconBtn('trash', 'Remove step', () => { openStep = null; set((s) => s.splice(i, 1)); })),
      step.action && !a ? h('p.warn', {}, `“${step.action}” is not available. Turn its plugin on in Settings → Plugins.`) : null,
      controls.length ? h('div.step-body', {}, controls) : null));
  });
  list.append(btn('Add step', () => { openStep = `${keyId}:${(steps || []).length}`; set((s) => s.push(def.capture ? { action: 'system.run', settings: defaultsFor(S.actionMap.get('system.run') || {}) } : { action: 'core.delay', settings: { ms: 300 } })); }, { ic: 'plus', cls: 'sm' }));
  return list;
}

/** Asks which parts of the current setup a scene should have. use(steps, replace) gets the steps for them. */
async function captureSetup(use, have) {
  const root = layoutRoot(S.deck, S.pageId);
  const look = allLooks(S.deck).find((l) => l.id === S.deck.activeLook);
  const rows = h('div.cap-list', {}, h('p.help', {}, 'Looking at how things are now…'));
  let parts = [];
  const take = (replace) => {
    const steps = parts.filter((p) => p.on).flatMap((p) => p.steps);
    if (!steps.length) { toast('Nothing is ticked', 'warn'); return; }
    use(steps, replace); dlg.close();
    toast(`${steps.length} ${steps.length === 1 ? 'step' : 'steps'} added`, 'success');
  };
  const dlg = modal({
    title: 'Capture current setup',
    body: h('div', {}, h('p.help', {}, 'Pick what this scene should put back. Every part becomes a step you can change or remove. To open apps too, add steps afterwards.'), rows),
    actions: [{ label: 'Cancel', run: (close) => close() }, ...(have ? [{ label: 'Add to the steps', run: () => take(false) }] : []), { label: have ? 'Replace the steps' : 'Use these', run: () => take(true), primary: true }],
  });
  let server = [];
  try { server = (await api('GET', '/p/scenes/capture')).parts; } catch (e) { toast(e.message, 'error'); }
  parts = [
    { label: 'Layout', detail: root.name, on: true, steps: [{ action: 'core.page', settings: { page: root.id } }] },
    look ? { label: 'Look', detail: look.name + (unsavedLook(S.deck) ? ' (without its unsaved changes)' : ''), on: true, steps: [{ action: 'scenes.look', settings: { look: look.id } }] }
      : { label: 'Look', detail: 'The look on screen isn’t saved. Save it in Settings → Look first.', on: false, steps: [] },
    ...server,
  ];
  rows.replaceChildren(...parts.map((p) => h(`label.cap-row${p.steps.length ? '' : '.off'}`, {},
    h('input', { type: 'checkbox', checked: p.on, disabled: !p.steps.length, onChange: (e) => { p.on = e.target.checked; } }),
    h('span', {}, h('span.lbl', {}, p.label), h('span.help', {}, p.detail)))));
}

function pageInspector() {
  const p = page();
  const isHome = S.deck.home === p.id;
  return h('div.ins', {},
    h('div.ins-head', {}, h('div.ins-titles', {}, h('span.mono.dim', {}, p.parent ? 'FOLDER PAGE' : 'PAGE'), h('h3', {}, p.name)),
      h('div.ins-tools', {},
        iconBtn('plus', 'New sub-page (folder)', () => addPage(p.id)),
        Object.keys(S.deck.pages).length > 1 ? iconBtn('trash', 'Delete page', () => deletePage(p.id)) : null)),
    h('div.ins-cols', {},
      sec('Page',
        field({ key: 'name', label: 'Name' }, p.name, (v) => { mutate((d) => { d.pages[p.id].name = v || 'Page'; }, { tag: `pn:${p.id}`, quiet: true }); renderLeft(); renderBar(); }),
        isHome ? h('p.help', {}, icon('home', 13), ' This is the home page.') : btn('Make home page', () => mutate((d) => { d.home = p.id; }), { ic: 'home', cls: 'sm' })),
      sec('How to build',
        h('ol.howto', {},
          h('li', {}, 'Drag an action from the library onto any key.'),
          h('li', {}, 'Click a key to change its settings, title, icon and color.'),
          h('li', {}, 'Drag keys to move or swap them. Drag the corner to make them bigger (Now Playing looks great at 2×2 or 4×2).'),
          h('li', {}, 'Use Folder to make sub-pages. Drop a key on a page in the list to move it there.')))));
}

async function deletePage(id) {
  const p = S.deck.pages[id];
  const kids = Object.values(S.deck.pages).filter((q) => q.parent === id).length;
  if (!await confirmDialog(`Delete “${p.name}”?`, `Its ${p.keys.length} keys${kids ? ` and ${kids} sub-page(s)` : ''} will be removed. You can undo this.`)) return;
  mutate((d) => {
    const drop = new Set([id]);
    let grew = true;
    while (grew) { grew = false; for (const q of Object.values(d.pages)) if (q.parent && drop.has(q.parent) && !drop.has(q.id)) { drop.add(q.id); grew = true; } }
    for (const pid of drop) delete d.pages[pid];
    if (!d.pages[d.home]) d.home = Object.keys(d.pages)[0];
  }, { quiet: true });
  go(p.parent && S.deck.pages[p.parent] ? p.parent : S.deck.home);
}

// ───────────────────────── icon picker / images ─────────────────────────

async function uploadImage(done) {
  const file = await pickFile('image/png,image/jpeg,image/gif,image/webp,image/svg+xml');
  if (!file) return;
  try {
    let blob = file;
    if (!/svg|gif/.test(file.type)) {
      const bmp = await createImageBitmap(file);
      const scale = Math.min(1, 288 / Math.max(bmp.width, bmp.height));
      const c = Object.assign(document.createElement('canvas'), { width: Math.round(bmp.width * scale), height: Math.round(bmp.height * scale) });
      c.getContext('2d').drawImage(bmp, 0, 0, c.width, c.height);
      blob = await new Promise((r) => c.toBlob(r, 'image/webp', 0.9)) || file;
    }
    const { url } = await api('POST', '/api/upload', blob, { raw: true, type: blob.type });
    done(url);
  } catch (err) { toast(err.message, 'error'); }
}

// ───────────────────────── clipboard & keyboard ─────────────────────────

function copy(id) {
  const k = keyById(id);
  if (!k) return;
  S.clipboard = JSON.parse(JSON.stringify(k));
  toast('Key copied. Select an empty key and press Ctrl+V.', 'info');
  renderInspector();
}

function paste(cell) {
  if (!S.clipboard) return;
  const p = page();
  const clip = S.clipboard;
  const at = cell || (clip.half && freeHalf(p)) || freeSpot(p, clip.w, clip.h) || freeSpot(p);
  if (!at) { toast('No free key on this page', 'warn'); return; }
  // a half spot gets a half key; a half key pasted on a whole cell goes in its top half
  const half = at.half || (clip.half ? 'top' : null);
  const existing = keyAt(at.x, at.y, p, half);
  const size = half ? (fits(p, box({ x: at.x, y: at.y, w: 1, h: 1, half }), existing ? [existing.id] : []) ? [1, 1] : null)
    : bestSize(p, at.x, at.y, [clip.w, clip.h], existing ? [existing.id] : []);
  if (!size) { toast('No room there', 'warn'); return; }
  const k = { ...JSON.parse(JSON.stringify(clip)), id: uid('k_'), x: at.x, y: at.y, w: size[0], h: size[1], half };
  if (!half) delete k.half;
  mutate((d) => {
    const pg = d.pages[S.pageId];
    if (existing) pg.keys = pg.keys.filter((q) => q.id !== existing.id);
    pg.keys.push(k);
  }, { quiet: true });
  select(k.id, { x: at.x, y: at.y, half });
}

function removeKey(id) {
  const k = keyById(id);
  mutate((d) => { const pg = d.pages[S.pageId]; pg.keys = pg.keys.filter((q) => q.id !== id); }, { quiet: true });
  select(null, k ? { x: k.x, y: k.y, half: k.half || null } : null);
}

export function studioKey(e) {
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key.toLowerCase() === 'z') { e.preventDefault(); e.shiftKey ? redo() : undo(); return true; }
  if (mod && e.key.toLowerCase() === 'y') { e.preventDefault(); redo(); return true; }
  if (mod && e.key.toLowerCase() === 'c' && S.selected) { e.preventDefault(); copy(S.selected); return true; }
  if (mod && e.key.toLowerCase() === 'v') { e.preventDefault(); paste(S.cell); return true; }
  if (mod && e.key.toLowerCase() === 'd' && S.selected) { e.preventDefault(); const k = keyById(S.selected); S.clipboard = JSON.parse(JSON.stringify(k)); paste(null); return true; }
  if (e.key === 'Escape') { if (S.selected || S.cell) select(null); else exitFn?.(); return true; }
  if ((e.key === 'Delete' || e.key === 'Backspace') && S.selected) { e.preventDefault(); removeKey(S.selected); return true; }
  const d = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] }[e.key];
  if (d) {
    e.preventDefault();
    const k = S.selected && keyById(S.selected);
    if (k) {
      // half keys step half a cell up / down
      let ny = k.y + d[1]; let half = k.half || null;
      if (half && d[1]) { const pos = k.y * 2 + (half === 'bottom' ? 1 : 0) + d[1]; ny = Math.floor(pos / 2); half = pos % 2 ? 'bottom' : 'top'; }
      const r = box({ x: k.x + d[0], y: ny, w: k.w, h: k.h, half });
      if (fits(page(), r, [k.id])) {
        mutate(() => { const me = keyById(k.id); me.x = k.x + d[0]; me.y = ny; if (half) me.half = half; }, { quiet: true });
        S.cell = { x: k.x + d[0], y: ny, half }; deck.render();
      }
    } else {
      const c = S.cell || { x: 0, y: 0 };
      const nx = Math.max(0, Math.min(grid().cols - 1, c.x + d[0])); const ny = Math.max(0, Math.min(grid().rows - 1, c.y + d[1]));
      const at = keyAt(nx, ny);
      select(at ? at.id : null, { x: nx, y: ny });
    }
    return true;
  }
  return false;
}
