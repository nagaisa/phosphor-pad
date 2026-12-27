// App state, undo/redo and saving.
import { api } from './api.js';

export const S = {
  version: '', deck: null, actions: [], actionMap: new Map(), plugins: [], states: {},
  server: {}, security: {}, clientId: null, clockSkew: 0,
  pageId: null, history: [], mode: 'deck', selected: null, cell: null, saving: false, connected: false,
  clipboard: null,
};

const subs = new Map();
export const on = (ev, fn) => { (subs.get(ev) || subs.set(ev, new Set()).get(ev)).add(fn); return () => subs.get(ev).delete(fn); };
export const emit = (ev, ...a) => { for (const fn of subs.get(ev) || []) fn(...a); };

export const uid = (p = '') => p + Math.random().toString(36).slice(2, 8) + Date.now().toString(36).slice(-3);

export function setCatalog(actions) {
  S.actions = actions;
  S.actionMap = new Map(actions.map((a) => [a.id, a]));
}

export const page = () => S.deck.pages[S.pageId] || S.deck.pages[S.deck.home];

/** The layout (top-level page) a page belongs to. */
export function layoutRoot(d, pid) {
  let p = d.pages[pid];
  for (let i = 0; p?.parent && d.pages[p.parent] && i < 32; i++) p = d.pages[p.parent];
  return p;
}
/** Grid size of a page: its layout's own size, or the deck default. Sub-pages share their layout's. */
export function gridOf(d, pid) {
  const r = layoutRoot(d, pid);
  return r?.cols && r?.rows ? { cols: r.cols, rows: r.rows } : { cols: d.cols, rows: d.rows };
}
/** Grid size of the page on screen. */
export const grid = () => gridOf(S.deck, page()?.id);
export const keyById = (id, p = page()) => p?.keys.find((k) => k.id === id) || null;
/** A key's (or a spot's) box in cell units. Half keys fill the top or bottom half of their row. */
export const box = (k) => (k.half
  ? { x: k.x, y: k.y + (k.half === 'bottom' ? 0.5 : 0), w: k.w || 1, h: 0.5 }
  : { x: k.x, y: k.y, w: k.w || 1, h: k.h || 1 });
export const overlaps = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
/** The key covering cell (x, y), or just its top / bottom half when `half` is given. */
export const keyAt = (x, y, p = page(), half = null) => {
  const spot = box({ x, y, w: 1, h: 1, half });
  return p?.keys.find((k) => overlaps(box(k), spot)) || null;
};

// ── undo / redo ──
const undoStack = [];
const redoStack = [];
let last = { tag: null, at: 0 };

/** Change the deck. `tag` merges quick repeated edits (typing) into one undo step. */
export function mutate(fn, { tag = null, quiet = false } = {}) {
  const now = Date.now();
  if (!(tag && last.tag === tag && now - last.at < 1500)) {
    undoStack.push(JSON.stringify(S.deck));
    if (undoStack.length > 200) undoStack.shift();
    redoStack.length = 0;
  }
  last = { tag, at: now };
  fn(S.deck);
  save();
  emit('deck', { quiet });
}

function restore(from, to) {
  if (!from.length) return;
  to.push(JSON.stringify(S.deck));
  S.deck = JSON.parse(from.pop());
  last = { tag: null, at: 0 };
  if (!S.deck.pages[S.pageId]) S.pageId = S.deck.home;
  if (S.selected && !keyById(S.selected)) S.selected = null;
  save();
  emit('deck', { quiet: false });
}
export const undo = () => restore(undoStack, redoStack);
export const redo = () => restore(redoStack, undoStack);
export const canUndo = () => undoStack.length > 0;
export const canRedo = () => redoStack.length > 0;

const shape = (d) => `${d.cols}x${d.rows}|` + Object.values(d.pages)
  .map((p) => `${p.id}(${p.cols || ''}x${p.rows || ''}):${p.keys.map((k) => `${k.id}@${k.x},${k.y},${k.w},${k.h}`).join(';')}`).join('|');

// ── saving ──
let timer = null;
export function save() {
  clearTimeout(timer);
  S.saving = true;
  emit('saving');
  timer = setTimeout(saveNow, 300);
}
export async function saveNow() {
  clearTimeout(timer);
  if (!S.saving) return;
  const sent = JSON.stringify(S.deck);
  try {
    const r = await api('PUT', '/api/deck', { deck: S.deck, clientId: S.clientId });
    if (JSON.stringify(S.deck) !== sent) return; // more edits came in; their save follows
    S.saving = false;
    // The server may drop keys that no longer fit; stay in step with it.
    if (shape(r.deck) !== shape(S.deck)) { S.deck = r.deck; emit('deck', { quiet: false }); }
    emit('saving');
  } catch (err) {
    emit('save-error', err);
  }
}
