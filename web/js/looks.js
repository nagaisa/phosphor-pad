// Look tabs: named, saved looks you can switch between in one tap, optionally sorted into folders.
// A look is a copy of the visual theme settings. Changing the theme shows on the deck at once, but the
// active look only changes when it is saved; until then it counts as having unsaved changes.
//
// d.looks is an ordered list of entries:
//   look:   { id, name, theme }
//   folder: { id, name, folder: true, looks: [look, ...] }   (one level: folders hold looks only)
import { uid, S, layoutRoot } from './store.js';

// Must match LOOK_KEYS in src/store.rs.
export const LOOK_KEYS = ['accent', 'keyColor', 'background', 'frame', 'frameSize', 'margin', 'gap', 'radius', 'keyStyle',
  'press', 'bgStyle', 'brightness', 'titleFont', 'textScale', 'iconScale', 'titleFit', 'scanlines', 'glow', 'curvature', 'flicker',
  'artStyle', 'caps', 'numberFont', 'statusFont', 'offlineStyle', 'offlineColor', 'offlineClosed', 'offlinePower', 'offlineSleep', 'bootStyle',
  'accent2', 'textColor', 'fringe', 'grain', 'rollbar', 'mask', 'pressFx', 'readout', 'beatGlow', 'artColor', 'faderStyle', 'strips'];
/** Look settings newer than some saved looks, with plain values: a look saved before them gets these,
 *  not whatever the last look had. Must match ADDED_LATER in src/store.rs. */
export const ADDED_LATER = { accent2: '', textColor: '', fringe: 0, grain: 0, rollbar: false, mask: 'none', pressFx: 'none', readout: 'plain', beatGlow: false, artColor: 'off', faderStyle: 'console', strips: 'off' };
const MAX_LOOKS = 48;

// ── the look on screen ──
// Usually the deck's theme, but a layout can wear its own saved look, a night look can take over in the
// evening, and the colours can come from the album art. Only this device's view changes; Settings still
// edits the deck's own theme.

/** Is it night by the deck's night hours ("21:00" to "07:00" wraps past midnight)? */
export function isNight(t = S.deck?.theme || {}, now = new Date()) {
  if (!t.nightLook && !t.nightDim) return false;
  const min = (v, d) => { const m = /^(\d{1,2}):(\d{2})$/.exec(v || d); return m ? (+m[1] % 24) * 60 + Math.min(59, +m[2]) : 0; };
  const from = min(t.nightFrom, '21:00'); const to = min(t.nightTo, '07:00'); const n = now.getHours() * 60 + now.getMinutes();
  return from === to ? false : from < to ? n >= from && n < to : n >= from || n < to;
}
/** Which saved look the page on screen wears, if not the deck's own: the layout's, else the night look. */
export function viewLookId(d = S.deck, pid = S.pageId) {
  const own = layoutRoot(d, d.pages[pid] ? pid : d.home)?.look;
  if (own) return own;
  return isNight(d.theme) && d.theme.nightLook ? d.theme.nightLook : null;
}
let artTint = null; // [accent, accent2] from the cover playing, or null
export const setArtTint = (c) => { artTint = c; viewCache = null; };
let viewCache = null;
/** The theme to draw with on this device right now. */
export function viewTheme() {
  const d = S.deck;
  if (!d) return {};
  if (viewCache) return viewCache;
  let t = d.theme;
  const id = viewLookId();
  const look = id && id !== d.activeLook ? allLooks(d).find((l) => l.id === id) : null; // the active look: show its unsaved edits
  if (look) t = { ...t, ...ADDED_LATER, ...look.theme };
  if (artTint && (t.artColor === 'accent' || t.artColor === 'both')) t = { ...t, accent: artTint[0], ...(t.artColor === 'both' ? { accent2: artTint[1] } : {}) };
  viewCache = t;
  queueMicrotask(() => { viewCache = null; }); // good for this turn: settings change in place
  return t;
}
const MAX_FOLDERS = 16;

const pick = (theme) => Object.fromEntries(LOOK_KEYS.filter((k) => theme[k] !== undefined).map((k) => [k, theme[k]]));
const clip = (name, fallback) => (String(name || '').trim() || fallback).slice(0, 40);

/** Every look, folders flattened, in display order. */
export function allLooks(d) {
  return (d.looks || []).flatMap((e) => (e.folder ? e.looks : [e]));
}
export const folders = (d) => (d.looks || []).filter((e) => e.folder);

/** Where an entry (look or folder) lives: { item, list, index, folder }. */
export function locate(d, id) {
  const top = d.looks || [];
  for (let i = 0; i < top.length; i++) {
    const e = top[i];
    if (e.id === id) return { item: e, list: top, index: i, folder: null };
    if (e.folder) {
      const j = e.looks.findIndex((l) => l.id === id);
      if (j >= 0) return { item: e.looks[j], list: e.looks, index: j, folder: e };
    }
  }
  return null;
}

const activeLook = (d) => (d.activeLook ? locate(d, d.activeLook)?.item || null : null);
const differs = (theme, saved) => LOOK_KEYS.some((k) => saved[k] !== undefined && theme[k] !== saved[k]);

/** The active look, if the deck shows changes that aren't saved in it. */
export function unsavedLook(d) {
  const look = activeLook(d);
  return look && differs(d.theme, look.theme) ? look : null;
}

/** Whether the theme on screen is saved as any look. */
export const isSaved = (d) => allLooks(d).some((l) => !differs(d.theme, l.theme));

/** Save the theme on screen into the active look. */
export function saveActiveLook(d) {
  const look = activeLook(d);
  if (look) look.theme = pick(d.theme);
}

/** Back to the active look as it was last saved. */
export function revertLook(d) {
  const look = activeLook(d);
  if (look) Object.assign(d.theme, look.theme);
}

/** Call before changing d.theme: looks saved by older versions lack newer settings, so note how those are now. */
export function completeLook(d) {
  const look = activeLook(d);
  if (look) look.theme = { ...pick(d.theme), ...look.theme };
}

/** Save the current theme as a new look (in a folder, if given) and make it the active tab. */
export function addLook(d, name, folderId = null) {
  d.looks = d.looks || [];
  if (allLooks(d).length >= MAX_LOOKS) return null;
  const look = { id: uid('look_'), name: clip(name, `Look ${allLooks(d).length + 1}`), theme: pick(d.theme) };
  const folder = folderId && locate(d, folderId)?.item;
  (folder?.folder ? folder.looks : d.looks).push(look);
  d.activeLook = look.id;
  return look;
}

export function addFolder(d, name) {
  d.looks = d.looks || [];
  if (folders(d).length >= MAX_FOLDERS) return null;
  const f = { id: uid('lf_'), name: clip(name, 'Folder'), folder: true, looks: [] };
  d.looks.push(f);
  return f;
}

/** Switch to a look: its settings replace the visual part of the theme. */
export function switchLook(d, id) {
  const look = locate(d, id)?.item;
  if (!look || look.folder) return;
  Object.assign(d.theme, ADDED_LATER, look.theme);
  d.activeLook = id;
}

/** Rename a look or a folder. */
export function renameLook(d, id, name) {
  const item = locate(d, id)?.item;
  if (item && String(name || '').trim()) item.name = clip(name);
}

export function duplicateLook(d, id) {
  const at = locate(d, id);
  if (!at || at.item.folder || allLooks(d).length >= MAX_LOOKS) return;
  const copy = { id: uid('look_'), name: clip(`${at.item.name} copy`), theme: { ...at.item.theme } };
  at.list.splice(at.index + 1, 0, copy);
  d.activeLook = copy.id;
  Object.assign(d.theme, copy.theme);
}

/** Delete a look, or a folder. A folder's looks are kept (moved out to where the folder was) unless withLooks. */
export function deleteLook(d, id, { withLooks = false } = {}) {
  const at = locate(d, id);
  if (!at) return;
  const gone = at.item.folder ? (withLooks ? at.item.looks.map((l) => l.id) : []) : [id];
  at.list.splice(at.index, 1, ...(at.item.folder && !withLooks ? at.item.looks : []));
  if (gone.includes(d.activeLook)) d.activeLook = null; // the current look stays on screen, just not saved to a tab
}

/**
 * Move a look or folder.
 *   into:   folder id to move into, or null for the top level
 *   before: id of the entry to place it in front of (in that list), or null for the end
 * Folders always stay at the top level.
 */
export function moveTo(d, id, { into = null, before = null } = {}) {
  if (id === before) return;
  const at = locate(d, id);
  if (!at) return;
  const target = into ? locate(d, into)?.item : null;
  if (into && !target?.folder) return;
  if (at.item.folder && into) return;
  const dest = target ? target.looks : d.looks;
  at.list.splice(at.index, 1);
  const i = before ? dest.findIndex((e) => e.id === before) : -1;
  dest.splice(i < 0 ? dest.length : i, 0, at.item);
}

/** Nudge an entry left/right (up/down) within its own list. */
export function moveLook(d, id, by) {
  const at = locate(d, id);
  if (!at) return;
  const j = at.index + by;
  if (j < 0 || j >= at.list.length) return;
  [at.list[at.index], at.list[j]] = [at.list[j], at.list[at.index]];
}

// ── sharing ──

const TEXT = { frame: 1, keyStyle: 1, press: 1, bgStyle: 1, titleFont: 1, titleFit: 1, artStyle: 1, numberFont: 1, statusFont: 1, offlineStyle: 1, offlineColor: 1, offlineClosed: 1, offlinePower: 1, offlineSleep: 1, bootStyle: 1, mask: 1, pressFx: 1, readout: 1, artColor: 1, faderStyle: 1 };
const COLOR = { accent: 1, keyColor: 1, background: 1 };
const COLOR_OR_NONE = { accent2: 1, textColor: 1 }; // "" = worked out from the phosphor colour
const FLAG = { curvature: 1, flicker: 1, caps: 1, rollbar: 1, beatGlow: 1 };

/** Download a look as a small file. An uploaded font isn't in it, so those become the built-in one. */
export function exportLook(look) {
  const theme = pick(look.theme);
  for (const k of ['titleFont', 'numberFont', 'statusFont']) if (/^(custom|local):/.test(theme[k] || '')) theme[k] = k === 'numberFont' ? 'same' : 'mono';
  const url = URL.createObjectURL(new Blob([JSON.stringify({ phosphor: 'look', version: 1, name: look.name, theme }, null, 2)], { type: 'application/json' }));
  const a = document.createElement('a');
  a.href = url; a.download = `${look.name.replace(/[^\p{L}\p{N} _-]/gu, '').trim() || 'look'}.phosphor-look.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 5000);
}

/** Reads a look file made by someone else: only known settings with sensible values get through. */
export function readLook(text) {
  let data = null;
  try { data = JSON.parse(text); } catch { /* below */ }
  if (data?.phosphor !== 'look' || !data.theme || typeof data.theme !== 'object') throw new Error('That isn’t a Phosphor look file');
  const ok = (k, v) => (COLOR[k] ? /^#[0-9a-f]{6}$/i.test(v) : COLOR_OR_NONE[k] ? v === '' || /^#[0-9a-f]{6}$/i.test(v) : TEXT[k] ? typeof v === 'string' && /^[a-z0-9-]{1,30}$/.test(v) : FLAG[k] ? typeof v === 'boolean' : typeof v === 'number' && v >= 0 && v <= 200);
  const theme = Object.fromEntries(LOOK_KEYS.filter((k) => data.theme[k] !== undefined && ok(k, data.theme[k])).map((k) => [k, data.theme[k]]));
  if (!theme.accent) throw new Error('That look file has no colours in it');
  return { name: clip(data.name, 'Shared look'), theme };
}
