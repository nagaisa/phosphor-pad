// Layout tabs: every layout (top-level page) is a tab in the deck's top bar; folders group tabs.
//
// d.tabs is an ordered list of entries:
//   a page id (string)
//   folder: { id, name, folder: true, pages: [page id, ...] }   (one level: folders hold layouts only)
// Layouts missing from the list (e.g. just created) are shown at the end. Must match tabs() in src/store.rs.
import { uid } from './store.js';

const MAX_FOLDERS = 16;

/** Top-level pages: the layouts. Folder pages (opened by a key) belong to their layout. */
export const layouts = (d) => Object.values(d.pages).filter((p) => !p.parent).map((p) => p.id);

/** The tab list, cleaned up: unknown pages dropped, new layouts added at the end. Doesn't change d. */
export function tabList(d) {
  const tops = new Set(layouts(d));
  const seen = new Set();
  const out = [];
  for (const e of d.tabs || []) {
    if (typeof e === 'string') { if (tops.has(e) && !seen.has(e)) { seen.add(e); out.push(e); } } else if (e?.folder) {
      const pages = (e.pages || []).filter((pid) => tops.has(pid) && !seen.has(pid) && seen.add(pid));
      out.push({ ...e, pages });
    }
  }
  for (const pid of tops) if (!seen.has(pid)) out.push(pid);
  return out;
}

/** Use inside mutate() before changing tabs: makes d.tabs complete so it can be edited in place. */
const ready = (d) => { d.tabs = tabList(d); return d.tabs; };

const idOf = (e) => (typeof e === 'string' ? e : e.id);

/** Where an entry (layout id or folder id) is: { item, list, index, folder }. */
export function locateTab(tabs, id) {
  for (let i = 0; i < tabs.length; i++) {
    const e = tabs[i];
    if (idOf(e) === id) return { item: e, list: tabs, index: i, folder: null };
    if (e.folder) {
      const j = e.pages.indexOf(id);
      if (j >= 0) return { item: id, list: e.pages, index: j, folder: e };
    }
  }
  return null;
}

/** The layout a page belongs to (itself, or the top-level page above a folder page). */
export function layoutOf(d, pid) {
  let p = d.pages[pid];
  for (let guard = 0; p?.parent && guard < 50; guard++) p = d.pages[p.parent];
  return p?.id || null;
}

/** The id of the entry after `id` in its list, or null. */
export function nextTab(tabs, id) {
  const at = locateTab(tabs, id);
  return at ? (at.list[at.index + 1] !== undefined ? idOf(at.list[at.index + 1]) : null) : null;
}

export function addLayout(d, name, folderId = null) {
  const tabs = ready(d);
  const id = uid('p_');
  d.pages[id] = { id, name: String(name).slice(0, 60), parent: null, keys: [] };
  const f = folderId && tabs.find((e) => e.folder && e.id === folderId);
  (f ? f.pages : tabs).push(id);
  return id;
}

export function addTabFolder(d, name) {
  const tabs = ready(d);
  if (tabs.filter((e) => e.folder).length >= MAX_FOLDERS) return null;
  const f = { id: uid('tf_'), name: String(name || 'Folder').slice(0, 40), folder: true, pages: [] };
  tabs.push(f);
  return f;
}

export function renameTab(d, id, name) {
  name = String(name || '').trim();
  if (!name) return;
  if (d.pages[id]) d.pages[id].name = name.slice(0, 60);
  else { const f = ready(d).find((e) => e.folder && e.id === id); if (f) f.name = name.slice(0, 40); }
}

/** Copy a layout with its keys and its folder pages; the copy goes right after the original. */
export function duplicateLayout(d, id) {
  const tabs = ready(d);
  const map = new Map();
  const copyPage = (pid, parent) => {
    const src = d.pages[pid];
    const nid = uid('p_');
    map.set(pid, nid);
    d.pages[nid] = { ...structuredClone(src), id: nid, parent, name: parent ? src.name : `${src.name} copy`.slice(0, 60) };
    d.pages[nid].keys.forEach((k) => { k.id = uid('k_'); });
    for (const kid of Object.values(d.pages).filter((q) => q.parent === pid).map((q) => q.id)) if (!map.has(kid)) copyPage(kid, nid);
    return nid;
  };
  const nid = copyPage(id, null);
  // Keys in the copy that open the original's folder pages should open the copy's.
  for (const pid of map.values()) {
    for (const k of d.pages[pid].keys) if (map.has(k.settings?.page)) k.settings = { ...k.settings, page: map.get(k.settings.page) };
  }
  const at = locateTab(tabs, id);
  at.list.splice(at.index + 1, 0, nid);
  return nid;
}

/** Delete a layout and its folder pages. */
export function deleteLayout(d, id) {
  const drop = new Set([id]);
  let grew = true;
  while (grew) { grew = false; for (const q of Object.values(d.pages)) if (q.parent && drop.has(q.parent) && !drop.has(q.id)) { drop.add(q.id); grew = true; } }
  if (Object.keys(d.pages).length <= drop.size) return false; // always keep one layout
  for (const pid of drop) delete d.pages[pid];
  if (!d.pages[d.home]) d.home = layouts(d)[0];
  d.tabs = tabList(d);
  return true;
}

/** Delete a folder; its layouts move out to where the folder was. */
export function deleteTabFolder(d, id) {
  const tabs = ready(d);
  const i = tabs.findIndex((e) => e.folder && e.id === id);
  if (i >= 0) tabs.splice(i, 1, ...tabs[i].pages);
}

/** Move a layout or folder: into a folder (or null for the top), before an entry (or null for the end). */
export function moveTab(d, id, { into = null, before = null } = {}) {
  if (id === before) return;
  const tabs = ready(d);
  const at = locateTab(tabs, id);
  if (!at) return;
  const isFolder = typeof at.item !== 'string';
  const target = into ? tabs.find((e) => e.folder && e.id === into) : null;
  if (into && (!target || isFolder)) return;
  const dest = target ? target.pages : tabs;
  at.list.splice(at.index, 1);
  const i = before ? dest.findIndex((e) => idOf(e) === before) : -1;
  dest.splice(i < 0 ? dest.length : i, 0, at.item);
}

export function nudgeTab(d, id, by) {
  const at = locateTab(ready(d), id);
  if (!at) return;
  const j = at.index + by;
  if (j < 0 || j >= at.list.length) return;
  [at.list[at.index], at.list[j]] = [at.list[j], at.list[at.index]];
}

// ── whole layouts: saving, templates and files ──

/** A layout with its folder pages, grid size and the look it wears, as a bundle that stands on its own. */
export function layoutBundle(d, id, allLooks) {
  const pages = {};
  const walk = (pid) => {
    pages[pid] = structuredClone(d.pages[pid]);
    for (const q of Object.values(d.pages)) if (q.parent === pid && !pages[q.id]) walk(q.id);
  };
  walk(id);
  const root = d.pages[id];
  const g = root.cols && root.rows ? { cols: root.cols, rows: root.rows } : { cols: d.cols, rows: d.rows };
  const look = root.look ? allLooks(d).find((l) => l.id === root.look) : null;
  return { phosphor: 'layout', version: 1, name: root.name, cols: g.cols, rows: g.rows, root: id, pages,
    look: look ? { name: look.name, theme: structuredClone(look.theme) } : null };
}

/** Add a layout from a bundle (a template, a saved one or a file) with new ids, after the others or in a folder.
 *  Its look comes along as a saved look, or an identical one already saved is used. Returns the new layout's id. */
export function addLayoutFrom(d, bundle, { name, folderId = null, allLooks, maxLooks = 48 } = {}) {
  const tabs = ready(d);
  const map = new Map(Object.keys(bundle.pages).map((pid) => [pid, uid('p_')]));
  for (const [old, nid] of map) {
    const src = bundle.pages[old];
    const page = { ...structuredClone(src), id: nid, parent: src.parent ? map.get(src.parent) || null : null, look: null };
    page.keys = (page.keys || []).map((k) => {
      const key = { ...k, id: uid('k_') };
      if (map.has(key.settings?.page)) key.settings = { ...key.settings, page: map.get(key.settings.page) };
      return key;
    });
    if (old !== bundle.root && !page.parent) continue; // only the layout's own pages
    d.pages[nid] = page;
  }
  const root = d.pages[map.get(bundle.root)];
  root.parent = null;
  root.name = String(name || bundle.name || 'Layout').slice(0, 60);
  root.cols = bundle.cols; root.rows = bundle.rows;
  if (bundle.look?.theme) {
    const same = (t) => JSON.stringify(Object.entries(t).sort()) === JSON.stringify(Object.entries(bundle.look.theme).sort());
    let look = allLooks(d).find((l) => same(l.theme));
    if (!look && allLooks(d).length < maxLooks) {
      look = { id: uid('look_'), name: String(bundle.look.name || root.name).slice(0, 40), theme: structuredClone(bundle.look.theme) };
      (d.looks = d.looks || []).push(look);
    }
    if (look) root.look = look.id;
  }
  const f = folderId && tabs.find((e) => e.folder && e.id === folderId);
  (f ? f.pages : tabs).push(root.id);
  return root.id;
}
