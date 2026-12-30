// Settings dialog.
import { S, mutate, emit, on, gridOf, saveNow, layoutRoot } from './store.js';
import { tabList, layoutOf, nextTab, locateTab, addLayout, addTabFolder, renameTab, duplicateLayout, deleteLayout, deleteTabFolder, moveTab, nudgeTab, layoutBundle, addLayoutFrom } from './tabs.js';
import { TEMPLATES, TEMPLATE_GROUPS } from './templates.js';
import { api } from './api.js';
import { eventAlertsField, checklistField, levelsField, sourceRulesField, soundsPage } from './alertui.js';
import { buzz, canVibrate, sampleVibration, styleHelp, testVibration, vibrateStyles } from './vibrate.js';
import { alertStyles, previewAlert, previewAlerts, previewEverywhere, showRecent } from './alerts.js';
import { h, btn, iconBtn, toast, modal, confirmDialog, choiceDialog, promptDialog, field, colorInput, segmented, pickFile, popMenu } from './ui.js';
import { unsavedLook, isSaved, saveActiveLook, revertLook, completeLook, addLook, addFolder, switchLook, renameLook, duplicateLook, deleteLook, moveLook, moveTo, allLooks, folders, locate } from './looks.js';
import { icon } from './icons.js';
import { frameOf, livePointer } from './deck.js';
import { renderKey } from './keys.js';
import { devicePrefs, storedPrefs, setDevicePref, saving, knowsBattery, charging } from './prefs.js';
import { fontOptions, fontStack } from './fonts.js';
import { SOURCES, statusItems } from './statusline.js';
import { previewOffline, styleOf, wordsOf, WORDS } from './offline.js';
import { startBoot, bootStyles } from './boot.js';
import { previewIdle } from './idle.js';
import { exportLook, readLook, viewLookId, LOOK_KEYS } from './looks.js';
import { watch, lines, report, wantedVizFps } from './perf.js';
import { profileText } from './profiler.js';
import { lightsDebug } from './lightsdebug.js';
import { allPacks, known, packsInUse, styles, styleOf as styleNamed } from './packs.js';

// Real CRT phosphor types and a few modern extras.
const ACCENTS = [['#33ff66', 'P1 green'], ['#7dff4f', 'P39 lime'], ['#ffb000', 'P3 amber'], ['#ff7a1a', 'Orange'], ['#e8f0ec', 'P4 white'],
  ['#5ce1ff', 'Ice'], ['#6d8bff', 'Blue'], ['#ff4fd8', 'Magenta'], ['#ff4d4d', 'Red']];
const TABS = [['look', 'Look', 'palette'], ['tabs', 'Tabs', 'folder'], ['plugins', 'Plugins', 'plug'], ['sounds', 'Sounds', 'volume-2'], ['device', 'Device', 'cpu'], ['debug', 'Debugging', 'code'], ['connect', 'Connect', 'wifi'], ['security', 'Security', 'lock'], ['backup', 'Backup', 'archive'], ['about', 'About', 'info']];

let open = null;

export function openSettings(tab = 'look') {
  open?.close();
  const nav = h('nav.set-nav');
  const pane = h('div.set-pane');
  const show = (id) => {
    const moved = nav.dataset.cur !== id; // another tab starts at its top; the same one keeps its place
    nav.dataset.cur = id;
    nav.querySelectorAll('button').forEach((b) => b.classList.toggle('on', b.dataset.tab === id));
    pane.replaceChildren(VIEWS[id](() => show(id)));
    if (moved) pane.scrollTop = 0;
  };
  nav.append(...TABS.map(([id, label, ic]) => h('button', { type: 'button', dataset: { tab: id }, onClick: () => show(id) }, icon(ic, 15), h('span', {}, label))));
  const refresh = () => { if (nav.dataset.cur === 'plugins' && !pane.contains(document.activeElement)) show('plugins'); };
  document.addEventListener('phosphor:plugins', refresh);
  const packsChanged = () => { if (['look', 'device', 'debug'].includes(nav.dataset.cur)) show(nav.dataset.cur); };
  document.addEventListener('phosphor:themepacks', packsChanged);
  // Shown on every settings page while the selected look has changes that aren't saved.
  const bar = h('div.unsaved', { role: 'status' });
  const again = () => show(nav.dataset.cur);
  const paintBar = () => {
    const look = unsavedLook(S.deck);
    bar.hidden = !look;
    pane.querySelector('.lk-look.on .lk-state')?.replaceChildren(look ? 'unsaved changes' : 'in use');
    if (!look || bar.dataset.look === look.id + look.name) { if (!look) delete bar.dataset.look; return; }
    bar.dataset.look = look.id + look.name;
    bar.replaceChildren(h('i.led'), h('span', {}, `Unsaved changes to “${look.name}”`),
      btn('Discard', () => { mutate(revertLook); again(); }, { cls: 'sm' }),
      btn('Save as new', async () => { if (await saveAsNew()) again(); }, { cls: 'sm' }),
      btn('Save', () => { mutate(saveActiveLook); toast(`Saved “${look.name}”`, 'success'); again(); }, { cls: 'sm primary' }));
  };
  const off = on('deck', paintBar);
  open = modal({ title: 'Settings', size: 'wide', cls: 'settings', body: h('div.set-outer', {}, h('div.set-layout', {}, nav, pane), bar),
    mayClose: settleLook,
    onClose: () => { off(); document.removeEventListener('phosphor:plugins', refresh); document.removeEventListener('phosphor:themepacks', packsChanged); open = null; } });
  show(tab);
  paintBar();
}

const block = (title, desc, ...kids) => h('section.set-block', {}, h('h3', {}, title), desc ? h('p.dim', {}, desc) : null, ...kids);
// Theme edits show on the deck straight away; the active look keeps what was last saved in it.
export const theme = (fn, tag) => mutate((d) => { completeLook(d); fn(d.theme); }, { tag });

async function saveAsNew() {
  const name = await promptDialog('Save as a new look', { label: 'Name', value: `Look ${allLooks(S.deck).length + 1}` });
  if (!name) return false;
  let look;
  mutate((d) => { look = addLook(d, name); });
  toast(look ? `Saved “${look.name}”` : 'There’s no room for more looks. Delete one first.', look ? 'success' : 'error');
  return !!look;
}

/** Before something replaces or leaves the look on screen: ask about unsaved changes. False = stay. */
async function settleLook() {
  const look = unsavedLook(S.deck);
  if (!look) return true;
  const answer = await choiceDialog('Unsaved changes', `“${look.name}” has changes that aren’t saved.`, [
    { label: 'Keep editing', value: null }, { label: 'Discard', value: 'discard', danger: true }, { label: 'Save', value: 'save', primary: true }]);
  if (answer === 'save') mutate(saveActiveLook);
  if (answer === 'discard') mutate(revertLook);
  return !!answer;
}

/** The same for a theme that belongs to no saved look, before another one replaces it. */
async function settleLoose() {
  if (S.deck.activeLook || isSaved(S.deck) || packLooks().some((p) => wears(S.deck.theme, p))) return true;
  const answer = await choiceDialog('This look isn’t saved', 'The deck’s current look will be lost if you switch now.', [
    { label: 'Cancel', value: null }, { label: 'Switch anyway', value: 'lose', danger: true }, { label: 'Save it first', value: 'save', primary: true }]);
  return answer === 'save' ? saveAsNew() : !!answer;
}
const settle = async () => (await settleLook()) && settleLoose();

// Look tabs manager. Folders sort tabs into groups; on the deck a folder is one tab that opens a menu.
const collapsed = new Set(); // folder ids folded in this list (only here; the deck always shows folders as menus)

/** Saved looks as tabs: tap to switch. Changes go into the selected one when it's saved. */
function looksBlock(again) {
  const d = S.deck;
  const entries = d.looks || [];
  const count = allLooks(d).length;
  const fols = folders(d);
  const change = (fn) => { mutate(fn); again(); };

  const newLook = async (folderId = null) => {
    const name = await promptDialog(folderId ? `New look in “${locate(d, folderId)?.item.name}”` : 'Save look',
      { label: 'Name', value: `Look ${count + 1}`, ok: 'Save' });
    if (name?.trim()) { collapsed.delete(folderId); change((dd) => addLook(dd, name, folderId)); }
  };
  const newFolder = async () => {
    const name = await promptDialog('New folder', { label: 'Name', value: `Folder ${fols.length + 1}`, ok: 'Create' });
    if (name?.trim()) change((dd) => addFolder(dd, name));
  };
  const rename = async (item) => {
    const name = await promptDialog(item.folder ? 'Rename folder' : 'Rename look', { label: 'Name', value: item.name, ok: 'Rename' });
    if (name?.trim()) change((dd) => renameLook(dd, item.id, name));
  };
  const nudge = (id) => {
    const at = locate(d, id);
    return [
      { label: 'Move up', ic: 'arrow-up', disabled: at.index === 0, onClick: () => change((dd) => moveLook(dd, id, -1)) },
      { label: 'Move down', ic: 'arrow-down', disabled: at.index === at.list.length - 1, onClick: () => change((dd) => moveLook(dd, id, 1)) },
    ];
  };

  const lookMenu = (l, folder) => (e) => popMenu(e.currentTarget, [
    { label: 'Rename', ic: 'edit', onClick: () => rename(l) },
    { label: 'Duplicate', ic: 'copy', onClick: async () => { if (await settle()) change((dd) => duplicateLook(dd, l.id)); } },
    { label: 'Save to a file', ic: 'download', onClick: () => exportLook(l) },
    ...nudge(l.id),
    fols.length ? { sep: true } : null,
    fols.length ? { header: 'Folder' } : null,
    fols.length ? { label: 'No folder', ic: 'file', on: !folder, onClick: folder ? () => change((dd) => moveTo(dd, l.id, { before: next(dd, folder.id) })) : null } : null,
    ...fols.map((f) => ({ label: f.name, ic: 'folder', on: folder?.id === f.id, onClick: () => { collapsed.delete(f.id); change((dd) => moveTo(dd, l.id, { into: f.id })); } })),
    { sep: true },
    { label: 'Delete', ic: 'trash', danger: true, onClick: async () => {
      if (await confirmDialog(`Delete “${l.name}”?`, 'The deck keeps its current look; only the saved copy is removed. You can undo this.')) change((dd) => deleteLook(dd, l.id));
    } },
  ], { align: 'end' });

  const folderMenu = (f) => (e) => popMenu(e.currentTarget, [
    { label: 'New look here', ic: 'plus', onClick: () => newLook(f.id) },
    { label: 'Rename', ic: 'edit', onClick: () => rename(f) },
    ...nudge(f.id),
    { sep: true },
    { label: f.looks.length ? 'Delete folder, keep looks' : 'Delete folder', ic: 'trash', danger: true, onClick: () => change((dd) => deleteLook(dd, f.id)) },
    f.looks.length ? { label: `Delete folder and its ${f.looks.length} look${f.looks.length > 1 ? 's' : ''}`, ic: 'trash', danger: true, onClick: async () => {
      if (await confirmDialog(`Delete “${f.name}” and its looks?`, 'The deck keeps its current look. You can undo this.')) change((dd) => deleteLook(dd, f.id, { withLooks: true }));
    } } : null,
  ], { align: 'end' });

  const grip = () => h('span.lk-grip', { title: 'Drag to move', 'aria-hidden': 'true' }, icon('grip', 15));
  const lookRow = (l, folder) => h(`div.lk-row.lk-look${l.id === d.activeLook ? '.on' : ''}`, { dataset: { id: l.id, folder: folder?.id || '' } },
    grip(),
    h('button.lk-main', { type: 'button', 'aria-pressed': String(l.id === d.activeLook), style: { '--c': l.theme.accent || 'var(--accent)' },
      onClick: async () => { if (l.id !== S.deck.activeLook && await settle()) change((dd) => switchLook(dd, l.id)); } }, h('i.sw'), h('span', {}, l.name),
    l.id === d.activeLook ? h('small.lk-state', {}, unsavedLook(d) ? 'unsaved changes' : 'in use') : null),
    iconBtn('more', `Options for ${l.name}`, lookMenu(l, folder)));
  const folderRow = (f) => {
    const shut = collapsed.has(f.id);
    const hasActive = f.looks.some((l) => l.id === d.activeLook);
    return h(`div.lk-folder${shut ? '.shut' : ''}`, {},
      h(`div.lk-row.lk-fhead${hasActive ? '.has-on' : ''}`, { dataset: { id: f.id, isFolder: '1' } },
        grip(),
        h('button.lk-main', { type: 'button', 'aria-expanded': String(!shut),
          onClick: () => { if (shut) collapsed.delete(f.id); else collapsed.add(f.id); again(); } },
        icon(shut ? 'chevron-right' : 'chevron-down', 14), icon(shut ? 'folder' : 'folder-open', 16), h('span', {}, f.name),
        h('small', {}, String(f.looks.length)),
        f.looks.slice(0, 6).map((l) => h('i.dot', { style: { '--c': l.theme.accent || 'var(--accent)' } }))),
        iconBtn('more', `Options for ${f.name}`, folderMenu(f))),
      shut ? null : h('div.lk-kids', {}, f.looks.map((l) => lookRow(l, f)),
        f.looks.length ? null : h('div.lk-empty', { dataset: { into: f.id } }, 'Empty: drag looks here, or use ⋯ → New look here')));
  };

  const list = h('div.lk-list', {}, entries.map((e) => (e.folder ? folderRow(e) : lookRow(e, null))));
  list.addEventListener('pointerdown', (e) => dragTree(e, list, (id) => next(S.deck, id), (id, to) => {
    if (to.into) collapsed.delete(to.into);
    change((dd) => moveTo(dd, id, to));
  }));
  const actions = h('div.row.lk-actions', {},
    btn(count ? 'New look' : 'Save this look', () => newLook(), { ic: 'plus' }),
    btn('New folder', newFolder, { ic: 'folder' }),
    btn('Open from file', async () => {
      const f = await pickFile('.json,application/json');
      if (!f) return;
      try {
        const l = readLook(await f.text());
        if (!await settle()) return;
        change((dd) => { if (!addLook(dd, l.name)) throw new Error('There’s no room for more looks. Delete one first.'); Object.assign(dd.theme, l.theme); saveActiveLook(dd); });
        toast(`Added “${l.name}”`, 'success');
      } catch (err) { toast(err.message, 'error'); }
    }, { ic: 'upload' }));
  return block('Saved looks', count
    ? 'Tap a look to switch the whole deck to it. Changes below show on the deck right away, and are kept in the look when you press Save. Drag ⠿ to reorder or to sort looks into folders.'
    : 'Save looks you like, e.g. "Night" or "Streaming", and switch between them in one tap. Folders keep lots of looks tidy.',
  entries.length ? list : null, actions);
}

/** The id of the entry after `id` in its list (to put something right after it), or null. */
function next(d, id) {
  const at = locate(d, id);
  return at?.list[at.index + 1]?.id || null;
}

/**
 * Drag a row by its grip: reorder, move into or out of folders. Works with mouse and touch.
 * nx(id) gives the id after an entry in its list; drop(id, { into, before }) applies the move.
 */
function dragTree(e, list, nx, drop) {
  const handle = e.target.closest('.lk-grip');
  if (!handle || e.button > 0) return;
  const row = handle.closest('.lk-row');
  const id = row.dataset.id;
  const isFolder = !!row.dataset.isFolder;
  const src = isFolder ? row.parentElement : row;
  e.preventDefault();
  const box = row.getBoundingClientRect();
  const ghost = row.cloneNode(true);
  ghost.classList.add('lk-ghost');
  Object.assign(ghost.style, { width: `${box.width}px`, left: `${box.left}px`, top: `${box.top}px` });
  document.body.append(ghost);
  src.classList.add('lk-dragging');
  const dy = e.clientY - box.top;
  let target = null;
  let mark = null;
  const setMark = (el, cls) => {
    if (mark) mark.el.classList.remove(mark.cls);
    mark = el ? { el, cls } : null;
    el?.classList.add(cls);
  };

  const find = (x, y) => {
    const el = document.elementFromPoint(x, y);
    if (!el || !list.contains(el)) return null;
    if (el === list) { // below the last row: the end of the list, outside any folder
      const last = list.lastElementChild;
      return last && y > last.getBoundingClientRect().bottom - 2 && !src.contains(last) ? { el: last, cls: 'drop-after', into: null, before: null } : null;
    }
    const empty = el.closest('.lk-empty');
    if (empty) return isFolder ? null : { el: empty, cls: 'drop-into', into: empty.dataset.into, before: null };
    const r = el.closest('.lk-row');
    if (!r || src.contains(r)) return null;
    const rb = r.getBoundingClientRect();
    const f = (y - rb.top) / rb.height;
    const rid = r.dataset.id;
    if (r.dataset.isFolder) {
      if (isFolder || f < 0.25) return f < 0.5 ? { el: r, cls: 'drop-before', into: null, before: rid } : { el: r.parentElement, cls: 'drop-after', into: null, before: nx(rid) };
      return { el: r, cls: 'drop-into', into: rid, before: null };
    }
    const fid = r.dataset.folder || null;
    if (isFolder && fid) { // a folder can't go inside a folder: place it around the folder instead
      const fr = r.closest('.lk-folder').getBoundingClientRect();
      const top = y < fr.top + fr.height / 2;
      return top ? { el: r.closest('.lk-folder').firstChild, cls: 'drop-before', into: null, before: fid }
        : { el: r.closest('.lk-folder'), cls: 'drop-after', into: null, before: nx(fid) };
    }
    return f < 0.5 ? { el: r, cls: 'drop-before', into: fid, before: rid } : { el: r, cls: 'drop-after', into: fid, before: nx(rid) };
  };

  const move = (ev) => {
    ghost.style.top = `${ev.clientY - dy}px`;
    target = find(ev.clientX, ev.clientY);
    setMark(target?.el, target?.cls);
    const pane = list.closest('.set-pane');
    if (pane) { // scroll while dragging near the edges
      const pb = pane.getBoundingClientRect();
      if (ev.clientY < pb.top + 40) pane.scrollTop -= 12; else if (ev.clientY > pb.bottom - 40) pane.scrollTop += 12;
    }
  };
  const end = (ev) => {
    removeEventListener('pointermove', move);
    removeEventListener('pointerup', end);
    removeEventListener('pointercancel', end);
    ghost.remove();
    src.classList.remove('lk-dragging');
    setMark(null);
    if (ev.type === 'pointerup' && target && target.before !== id) drop(id, { into: target.into, before: target.before });
  };
  addEventListener('pointermove', move);
  addEventListener('pointerup', end);
  addEventListener('pointercancel', end);
}

// ───────── layout tabs ─────────
const tabCollapsed = new Set();

/** A small picture of a layout: its keys' boxes on its grid. */
export const layoutMini = (cols, rows, boxes) => h('span.lt-mini', { 'aria-hidden': 'true', style: { gridTemplateColumns: `repeat(${cols}, 1fr)`, gridTemplateRows: `repeat(${rows}, 1fr)`, aspectRatio: `${cols} / ${rows}` } },
  boxes.map(([x, y, w, hh]) => h('i', { style: { gridColumn: `${x + 1} / span ${w || 1}`, gridRow: `${y + 1} / span ${hh || 1}` } })));

/** Plugins a bundle's keys need that are off or not installed. */
function missingPlugins(bundle) {
  const need = new Set();
  for (const p of Object.values(bundle.pages)) for (const k of p.keys || []) if (k.action && !S.actionMap.has(k.action)) need.add(k.action.split('.')[0]);
  return [...need].map((id) => S.plugins.find((p) => p.id === id)?.name || id);
}

/** Pick what a new layout starts from: blank, a template, one of your saved layouts or a file. Resolves to
 *  { blank: true }, { bundle } or null. */
function chooseLayout() {
  return new Promise((resolve) => {
    let done = false;
    const finish = (v, close) => { done = true; close(); resolve(v); };
    const saved = h('div.lt-grid', {}, h('p.help', {}, 'Loading…'));
    const card = (name, desc, mini, onClick, extra) => h('div.lt-card', {},
      h('button.lt-pick', { type: 'button', onClick }, mini, h('b', {}, name), desc ? h('small', {}, desc) : null), extra || null);
    const m = modal({ title: 'New layout', size: 'wide', cls: 'lt-dialog', onClose: () => { if (!done) resolve(null); }, body: (close) => {
      const fill = async () => {
        try {
          const { layouts } = await api('GET', '/api/layouts');
          saved.replaceChildren(...(layouts.length ? layouts.map((l) => card(l.name,
            `${l.cols}×${l.rows} · ${l.keys} keys${l.pages > 1 ? ` · ${l.pages} pages` : ''}${l.look ? ` · look “${l.look}”` : ''}`,
            layoutMini(l.cols, l.rows, l.boxes),
            async () => { try { finish({ bundle: (await api('GET', `/api/layouts/${encodeURIComponent(l.id)}`)).bundle }, close); } catch (err) { toast(err.message, 'error'); } },
            iconBtn('trash', `Delete ${l.name}`, async () => {
              if (!await confirmDialog(`Delete “${l.name}” from your layouts?`, 'Layouts already on the deck stay.')) return;
              try { await api('DELETE', `/api/layouts/${encodeURIComponent(l.id)}`); fill(); } catch (err) { toast(err.message, 'error'); }
            }))) : [h('p.help', {}, 'None yet. On any layout, ⋯ → Save to your layouts keeps a copy here.')]));
        } catch (err) { saved.replaceChildren(h('p.help', {}, err.message)); }
      };
      fill();
      const fromFile = async () => {
        const file = await pickFile('.json,application/json');
        if (!file) return;
        try {
          const raw = JSON.parse(await file.text());
          finish({ bundle: (await api('POST', '/api/layouts', { bundle: raw, check: true })).bundle }, close);
        } catch (err) { toast(err instanceof SyntaxError ? 'That file isn’t a Phosphor layout' : err.message, 'error'); }
      };
      return h('div.lt-body', {},
        h('div.lt-grid', {}, card('Blank', 'An empty layout to fill yourself', h('span.lt-mini.lt-blank', {}), () => finish({ blank: true }, close))),
        TEMPLATE_GROUPS.map((g) => [h('h3.lt-head', {}, `Templates: ${g}`),
        h('div.lt-grid', {}, TEMPLATES.filter((t) => t.group === g).map((t) => {
          const miss = missingPlugins(t.bundle);
          const size = `${t.bundle.cols}×${t.bundle.rows}`;
          return card(t.bundle.name, miss.length ? `${size} · ${t.desc}. Needs ${miss.join(', ')} (off or not installed): those keys wait until it’s on.` : `${size} · ${t.desc}`,
            layoutMini(t.bundle.cols, t.bundle.rows, t.bundle.pages.p.keys.map((kk) => [kk.x, kk.y, kk.w, kk.h])),
            () => finish({ bundle: structuredClone(t.bundle) }, close));
        }))]),
        h('h3.lt-head', {}, 'Your layouts'),
        saved,
        h('div.row.lt-file', {}, btn('Open a layout file…', fromFile, { ic: 'upload' }), h('small.dim', {}, 'A .phosphor-layout.json from ⋯ → Save to a file, on this deck or another.')));
    } });
    return m;
  });
}

/** Layouts (top-level pages) as tabs on the deck, sorted into folders. */
function tabsView(again) {
  const d = S.deck;
  const tabs = tabList(d);
  const fols = tabs.filter((e) => e.folder);
  const cur = layoutOf(d, S.pageId);
  const change = (fn) => { mutate(fn); again(); };
  const keyCount = (pid) => Object.values(d.pages).filter((p) => layoutOf(d, p.id) === pid).reduce((n, p) => n + p.keys.length, 0);
  const openPage = async (pid, edit = false) => { if (!await settleLook()) return; open?.close(); emit('open-page', pid, edit); };

  const newLayout = async (folderId = null) => {
    const from = await chooseLayout();
    if (!from) return;
    const name = await promptDialog(folderId ? `New layout in “${tabs.find((e) => e.id === folderId)?.name}”` : 'New layout',
      { label: 'Name', value: from.bundle ? from.bundle.name : `Layout ${tabs.length + 1}`, ok: 'Create' });
    if (!name?.trim()) return;
    tabCollapsed.delete(folderId);
    let id;
    change((dd) => { id = from.bundle ? addLayoutFrom(dd, from.bundle, { name: name.trim(), folderId, allLooks }) : addLayout(dd, name.trim(), folderId); });
    toast(from.bundle ? `“${name.trim()}” added. Open it, or use ⋯ → Edit keys to change it.` : `“${name.trim()}” created. Use ⋯ → Edit keys to fill it.`);
    return id;
  };
  const saveLayout = async (pid) => {
    const name = await promptDialog('Save to your layouts', { label: 'Name', value: d.pages[pid].name, ok: 'Save',
      help: 'Keeps a copy of this layout, its folder pages, grid size and look, to add again from New layout (on any device). The same name replaces the older copy.' });
    if (!name?.trim()) return;
    try {
      await api('POST', '/api/layouts', { bundle: { ...layoutBundle(S.deck, pid, allLooks), name: name.trim() } });
      toast(`“${name.trim()}” saved to your layouts`, 'success');
    } catch (err) { toast(err.message, 'error'); }
  };
  const exportLayout = (pid) => {
    const b = layoutBundle(S.deck, pid, allLooks);
    const url = URL.createObjectURL(new Blob([JSON.stringify(b, null, 2)], { type: 'application/json' }));
    const a = h('a', { href: url, download: `${b.name.replace(/[^\p{L}\p{N} _-]/gu, '').trim() || 'layout'}.phosphor-layout.json` });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 5000);
  };
  const newFolder = async () => {
    const name = await promptDialog('New folder', { label: 'Name', value: `Folder ${fols.length + 1}`, ok: 'Create' });
    if (name?.trim()) change((dd) => addTabFolder(dd, name.trim()));
  };
  const rename = async (id, label, value) => {
    const name = await promptDialog(`Rename ${label}`, { label: 'Name', value, ok: 'Rename' });
    if (name?.trim()) change((dd) => renameTab(dd, id, name));
  };
  const nudge = (id) => {
    const at = locateTab(tabs, id);
    return [
      { label: 'Move up', ic: 'arrow-up', disabled: at.index === 0, onClick: () => change((dd) => nudgeTab(dd, id, -1)) },
      { label: 'Move down', ic: 'arrow-down', disabled: at.index === at.list.length - 1, onClick: () => change((dd) => nudgeTab(dd, id, 1)) },
    ];
  };

  const layoutMenu = (pid, folder) => (e) => popMenu(e.currentTarget, [
    { label: 'Open', ic: 'play', onClick: () => openPage(pid) },
    { label: 'Edit keys', ic: 'edit', onClick: () => openPage(pid, true) },
    { label: 'Rename', ic: 'type', onClick: () => rename(pid, 'layout', d.pages[pid].name) },
    { label: 'Duplicate', ic: 'copy', onClick: () => change((dd) => duplicateLayout(dd, pid)) },
    { label: 'Save to your layouts', ic: 'save', onClick: () => saveLayout(pid) },
    { label: 'Save to a file', ic: 'download', onClick: () => exportLayout(pid) },
    pid === d.home ? null : { label: 'Make home layout', ic: 'home', onClick: () => change((dd) => { dd.home = pid; }) },
    ...nudge(pid),
    fols.length ? { sep: true } : null,
    fols.length ? { header: 'Folder' } : null,
    fols.length ? { label: 'No folder', ic: 'file', on: !folder, onClick: folder ? () => change((dd) => moveTab(dd, pid, { before: nextTab(tabList(dd), folder.id) })) : null } : null,
    ...fols.map((f) => ({ label: f.name, ic: 'folder', on: folder?.id === f.id, onClick: () => { tabCollapsed.delete(f.id); change((dd) => moveTab(dd, pid, { into: f.id })); } })),
    { sep: true },
    { label: 'Delete', ic: 'trash', danger: true, disabled: Object.values(d.pages).filter((q) => !q.parent).length <= 1, onClick: async () => {
      if (await confirmDialog(`Delete “${d.pages[pid].name}”?`, `Its ${keyCount(pid)} keys and any folder pages inside it will be removed. You can undo this.`)) change((dd) => deleteLayout(dd, pid));
    } },
  ], { align: 'end' });

  const folderMenu = (f) => (e) => popMenu(e.currentTarget, [
    { label: 'New layout here', ic: 'plus', onClick: () => newLayout(f.id) },
    { label: 'Rename', ic: 'type', onClick: () => rename(f.id, 'folder', f.name) },
    ...nudge(f.id),
    { sep: true },
    { label: f.pages.length ? 'Delete folder, keep layouts' : 'Delete folder', ic: 'trash', danger: true, onClick: () => change((dd) => deleteTabFolder(dd, f.id)) },
  ], { align: 'end' });

  const grip = () => h('span.lk-grip', { title: 'Drag to move', 'aria-hidden': 'true' }, icon('grip', 15));
  const layoutRow = (pid, folder) => h(`div.lk-row.lk-look${pid === cur ? '.on' : ''}`, { dataset: { id: pid, folder: folder?.id || '' } },
    grip(),
    h('button.lk-main', { type: 'button', 'aria-pressed': String(pid === cur), onClick: () => openPage(pid) },
      icon(pid === d.home ? 'home' : 'grid', 15), h('span', {}, d.pages[pid].name),
      h('small', {}, `${gridOf(d, pid).cols}×${gridOf(d, pid).rows} · ${pid === cur ? 'showing' : `${keyCount(pid)} keys`}`)),
    iconBtn('more', `Options for ${d.pages[pid].name}`, layoutMenu(pid, folder)));
  const folderRow = (f) => {
    const shut = tabCollapsed.has(f.id);
    return h(`div.lk-folder${shut ? '.shut' : ''}`, {},
      h(`div.lk-row.lk-fhead${f.pages.includes(cur) ? '.has-on' : ''}`, { dataset: { id: f.id, isFolder: '1' } },
        grip(),
        h('button.lk-main', { type: 'button', 'aria-expanded': String(!shut),
          onClick: () => { if (shut) tabCollapsed.delete(f.id); else tabCollapsed.add(f.id); again(); } },
        icon(shut ? 'chevron-right' : 'chevron-down', 14), icon(shut ? 'folder' : 'folder-open', 16), h('span', {}, f.name),
        h('small', {}, String(f.pages.length))),
        iconBtn('more', `Options for ${f.name}`, folderMenu(f))),
      shut ? null : h('div.lk-kids', {}, f.pages.map((pid) => layoutRow(pid, f)),
        f.pages.length ? null : h('div.lk-empty', { dataset: { into: f.id } }, 'Empty: drag layouts here, or use ⋯ → New layout here')));
  };

  const list = h('div.lk-list', {}, tabs.map((e) => (e.folder ? folderRow(e) : layoutRow(e, null))));
  list.addEventListener('pointerdown', (e) => dragTree(e, list, (id) => nextTab(tabList(S.deck), id), (id, to) => {
    if (to.into) tabCollapsed.delete(to.into);
    change((dd) => moveTab(dd, id, to));
  }));
  const t = d.theme;
  return h('div', {},
    block('Layout tabs', 'Each layout is a full set of keys with its own tab on the deck. Tap one to open it; drag ⠿ to reorder or to sort layouts into folders. On the deck, a folder is one tab with a menu.',
      list,
      h('div.row.lk-actions', {}, btn('New layout', () => newLayout(), { ic: 'plus' }), btn('New folder', newFolder, { ic: 'folder' }))),
    block('On the deck', null,
      field({ key: 'layoutTabs', label: 'Show layout tabs in the top bar', type: 'toggle', help: 'Shown when you have two or more layouts. The strip scrolls when they don’t all fit. Arrow keys ← → also switch layouts.' },
        t.layoutTabs !== false, (v) => mutate((dd) => { dd.theme.layoutTabs = v; })),
      field({ key: 'offscreen', label: 'Live keys off screen', type: 'select',
        options: [opt('layout', 'Pause other layouts'), opt('page', 'Pause other pages too'), opt('all', 'Keep everything running')],
        help: 'Clocks, meters, players and other live keys stop updating (and polling the host computer) while no deck has their layout on screen, and pick up again when you open it. Timers, Now Playing and every screen-wide alert keep running either way.' },
        t.offscreen || 'layout', (v) => mutate((dd) => { dd.theme.offscreen = v; }))));
}

/** Night hours: another saved look, and/or a dimmer, warmer screen. */
function nightBlock(t, set, again) {
  const looks = allLooks(S.deck);
  const time = (key, label, dflt) => h('label.fld', {}, h('span.lbl', {}, label),
    h('input.in', { type: 'time', value: /^\d{1,2}:\d{2}$/.test(t[key] || '') ? t[key].padStart(5, '0') : dflt, onChange: (e) => { if (e.target.value) set(key)(e.target.value); } }));
  return block('Night', 'From evening to morning on every device, by each device’s own clock. A layout with its own look keeps it.',
    h('div.fld', {}, h('span.lbl', {}, 'Night look'),
      h('select.in', { onChange: (e) => { set('nightLook')(e.target.value); again(); } },
        h('option', { value: '' }, looks.length ? 'None' : 'None (save a look first)'),
        looks.map((l) => h('option', { value: l.id, selected: l.id === t.nightLook }, l.name)))),
    field({ key: 'nightDim', label: 'Dim and warm the screen', type: 'toggle', help: 'Darker, with less blue, so a deck on the desk at night doesn’t light up the room.' }, !!t.nightDim, (v) => { set('nightDim')(v); again(); }),
    t.nightLook || t.nightDim ? h('div.cols2', {}, time('nightFrom', 'From', '21:00'), time('nightTo', 'Until', '07:00')) : null);
}

// A pack also puts these back, so nothing is left over from the one before.
const PACK_BASE = { caps: true, curvature: true, flicker: false, brightness: 100, numberFont: 'same', statusFont: 'mono', gap: 8, offlineStyle: 'alert', offlineColor: 'warning', offlineClosed: 'auto', offlinePower: 'auto', offlineSleep: 'auto', bootStyle: 'auto',
  accent2: '', textColor: '', fringe: 0, grain: 0, rollbar: false, mask: 'none', pressFx: 'none', readout: 'plain', beatGlow: false, artColor: 'off', faderStyle: 'console', strips: 'off' };
export const packTheme = (look) => ({ ...PACK_BASE, ...Object.fromEntries(Object.entries(look.theme || {}).filter(([k]) => LOOK_KEYS.includes(k))) });
/** Whether a theme is this pack look, unchanged. */
const wears = (t, look) => Object.entries(packTheme(look)).every(([k, v]) => t[k] === v);
export const packLooks = () => packsInUse().flatMap((p) => p.looks);

/** A small picture of a look: its screen, a key, and a lit key in the highlight colour. */
export const packMini = (look) => {
  const t = packTheme(look);
  return h(`span.pk-mini.pk-${t.keyStyle || 'box'}.pk-bg-${t.bgStyle || 'grid'}`, { 'aria-hidden': 'true', style: { '--pb': t.background, '--pk': t.keyColor, '--pa': t.accent, '--pa2': t.accent2 || t.accent, '--pt': t.textColor || t.accent } },
    h('i', {}, 'A'), h('i.on', {}, 'B'));
};
/** The styles a look asks for that no theme pack in use has. */
const lacks = (look) => ['keyStyle', 'bgStyle', 'frame', 'readout', 'faderStyle', 'pressFx'].filter((k) => { const v = packTheme(look)[k]; return v && !styleNamed(k, v); });

/** Packs by the group in their pack.toml (or on their own): [[name, packs], …]. */
const grouped = (packs) => [...packs.reduce((m, p) => m.set(p.group || p.name, [...(m.get(p.group || p.name) || []), p]), new Map())];

/** Settings → Look → Theme packs: a button for each look, by group. */
function packsBlock(t, again) {
  const pick = (look) => async () => {
    // trying looks one after another shouldn't ask each time; hand-made changes are worth asking about
    if (!packLooks().some((q) => wears(S.deck.theme, q)) && !await settle()) return;
    theme((th) => Object.assign(th, packTheme(look))); again();
  };
  const on = (look) => t.accent === look.theme.accent && t.keyStyle === look.theme.keyStyle && t.background === look.theme.background;
  return block('Theme packs', `Colours, font, key style and the disconnected screen in one tap. ${S.deck.activeLook ? 'The selected look keeps its own settings until you press Save. ' : ''}Everything below can still be changed.`,
    h('div.presets.look-presets', {}, grouped(packsInUse().filter((p) => p.looks.length)).map(([name, packs]) => [h('div.pk-group', {}, name),
      packs.flatMap((p) => p.looks).map((look) => h(`button${on(look) ? '.on' : ''}`, { type: 'button', style: { '--c': look.swatch || look.theme.accent }, onClick: pick(look), title: lacks(look).length ? 'Some of its styles are in a theme pack that’s off' : null },
        packMini(look), h('b', {}, look.name), h('span.dim', {}, look.description || '')))])),
    managePacks());
}

/** Adding theme packs, turning them off and removing them. */
let managing = false; // the list and its groups stay open while the settings redraw
const openGroups = new Set();
function managePacks() {
  const attempt = async (fn) => { try { await fn(); } catch (err) { toast(err.message, 'error'); } };
  const added = ({ result }) => toast(`Added ${result.name}`, 'success');
  const trust = 'A theme pack can contain a script that runs in the deck. Only add ones you trust.';
  const fromFile = async () => {
    const f = await pickFile('.zip,application/zip');
    if (f) await attempt(async () => added(await api('POST', '/api/themepacks/install', f, { raw: true, type: 'application/zip' })));
  };
  const fromLink = () => {
    const input = h('input.in', { placeholder: 'https://…/themepack.zip' });
    modal({ title: 'Add a theme pack from a link', body: h('div', {}, h('p.dim', {}, trust), input), actions: [
      { label: 'Cancel', run: (c) => c() },
      { label: 'Add', primary: true, run: (c) => attempt(async () => { added(await api('POST', '/api/themepacks/install', { url: input.value.trim() })); c(); }) },
    ] });
  };
  const remove = async (p) => {
    if (await confirmDialog(`Remove ${p.name}?`, 'Looks that use its styles fall back to plain ones.', { ok: 'Remove' })) await attempt(() => api('DELETE', `/api/themepacks/${p.id}`));
  };
  const row = (p) => {
    const n = Object.values(p.styles).reduce((sum, l) => sum + l.length, 0);
    return h(`div.pk-row${p.enabled ? '' : '.off'}`, {},
      h('div.pk-text', {}, h('b', {}, p.name), h('span.dim', {}, p.error || [p.description, p.looks.length > 1 ? `${p.looks.length} looks` : '', n ? `${n} style${n > 1 ? 's' : ''}` : ''].filter(Boolean).join(' · '))),
      p.source === 'installed' ? iconBtn('trash', `Remove ${p.name}`, () => remove(p)) : null,
      p.error ? null : h('label.switch', { title: p.enabled ? 'Turn off' : 'Turn on' }, h('input', { type: 'checkbox', checked: p.enabled,
        onChange: (e) => attempt(() => api('POST', `/api/themepacks/${p.id}/${e.target.checked ? 'enable' : 'disable'}`)) }), h('i')));
  };
  return h('details.pk-manage', { open: managing, onToggle: (e) => { managing = e.target.open; } }, h('summary', {}, 'Add or remove theme packs'),
    grouped(allPacks()).map(([name, packs]) => {
      if (packs.length === 1 && !packs[0].group) return row(packs[0]);
      const on = packs.filter((p) => p.enabled).length;
      return h('details.pk-set', { open: openGroups.has(name), onToggle: (e) => { openGroups[e.target.open ? 'add' : 'delete'](name); } },
        h('summary', {}, h('b', {}, name), h('span.dim', {}, on === packs.length ? `${on}` : `${on} of ${packs.length} on`)),
        h('div.row.wrap', {}, btn(on ? 'Turn all off' : 'Turn all on', () => attempt(async () => {
          for (const p of packs) if (!p.error && p.enabled === !!on) await api('POST', `/api/themepacks/${p.id}/${on ? 'disable' : 'enable'}`);
        }), { cls: 'sm' })),
        packs.map(row));
    }),
    h('div.row.wrap', {}, btn('Add .zip', fromFile, { ic: 'upload', cls: 'sm' }), btn('From link', fromLink, { ic: 'link', cls: 'sm' }),
      btn('Rescan folder', () => attempt(async () => { await api('POST', '/api/themepacks/rescan'); toast('Rescanned data/themepacks', 'success'); }), { ic: 'search', cls: 'sm' })),
    h('p.help', {}, `Turning one off hides its looks and styles on every device. ${trust} Make your own: see docs/THEMEPACKS.md.`));
}

const opt = (value, label) => ({ value, label });

function lookView(again) {
  const t = S.deck.theme;
  const set = (key, tag) => (v) => theme((th) => { th[key] = v; }, tag);
  const setAgain = (key) => (v) => { theme((th) => { th[key] = v; }); again(); };
  const seg = (label, options, value, onChange, help) => h('div.fld', {}, h('span.lbl', {}, label),
    segmented(options, value, onChange), help ? h('p.help', {}, help) : null);
  const frame = frameOf(t);
  const worn = viewLookId();
  const wornName = worn && worn !== S.deck.activeLook ? allLooks(S.deck).find((l) => l.id === worn)?.name : null;
  const why = wornName && (layoutRoot(S.deck, S.pageId)?.look === worn ? 'this layout’s own look' : 'the night look');

  return h('div', {},
    wornName ? h('p.note.worn-note', {}, `The screen now shows “${wornName}”, ${why}. The settings below change the deck’s own look, which shows on the other layouts${why === 'the night look' ? ' once the night is over' : ''}.`) : null,
    looksBlock(again),
    packsBlock(t, again),

    block('Phosphor', 'The colour of the glowing text, and the tube it sits in.',
      h('div.fld', {}, h('span.lbl', {}, 'Phosphor colour'), h('div.accents', {},
        ACCENTS.map(([c, name]) => h(`button${t.accent === c ? '.on' : ''}`, { type: 'button', style: { '--c': c }, title: name, onClick: () => { theme((th) => { th.accent = c; }); again(); } })),
        colorInput(t.accent, set('accent', 'acc'), { allowEmpty: false }))),
      h('div.cols2', {},
        h('div.fld', {}, h('span.lbl', {}, 'Key colour'), colorInput(t.keyColor, set('keyColor', 'kc'), { allowEmpty: false })),
        h('div.fld', {}, h('span.lbl', {}, 'Screen colour'), colorInput(t.background, set('background', 'bg'), { allowEmpty: false }))),
      h('div.cols2', {},
        h('div.fld', {}, h('span.lbl', {}, 'Highlight colour'), colorInput(t.accent2 || '', set('accent2', 'ac2')),
          h('p.help', {}, 'Lit keys, the frame’s name tag and the brightest stars. Empty: the phosphor colour.')),
        h('div.fld', {}, h('span.lbl', {}, 'Key text colour'), colorInput(t.textColor || '', set('textColor', 'txc')),
          h('p.help', {}, 'Empty: a lighter shade of the phosphor colour. A key’s own colour still wins.'))),
      seg('Background', styles('bgStyle'), t.bgStyle || 'grid', set('bgStyle'),
        'Album cover shows whatever is playing behind the deck, drawn in the album art style below. Backgrounds that move hold still with the battery saver. A light screen colour turns the whole deck dark-on-light.'),
      seg('Colours from the album art', [opt('off', 'Off'), opt('accent', 'Phosphor colour'), opt('both', 'Both colours')], ['accent', 'both'].includes(t.artColor) ? t.artColor : 'off', set('artColor'),
        'While something with a cover plays, the deck glows in the cover’s strongest colour (and, with Both, its second colour for lit keys). Back to the look’s own colours when it stops.'),
      field({ key: 'beatGlow', label: 'Pulse with the music', type: 'toggle', help: 'A glow behind the keys beats with the bass of whatever the host computer plays. Uses the Audio Visualizer plugin; no visualizer key needed. Off with the battery saver.' },
        !!t.beatGlow, set('beatGlow')),
      seg('Light strips', [opt('off', 'Off'), opt('press', 'Presses & alerts'), opt('music', 'Music too')], ['press', 'music'].includes(t.strips) ? t.strips : 'off', set('strips'),
        'Thin lines of light in pieces around the deck, like the lights on the back of some phones. They flash when you press a key and blink while an alert is up; Music too makes them follow the bass, middle and treble of what the host computer plays (uses the Audio Visualizer plugin). They stay still with the battery saver.')),

    block('CRT', 'Old-monitor effects. Turn them down if text looks soft.',
      field({ key: 'scanlines', label: 'Scanlines', type: 'range', min: 0, max: 100, unit: '%' }, t.scanlines ?? 35, set('scanlines', 'scn')),
      field({ key: 'glow', label: 'Glow', type: 'range', min: 0, max: 100, unit: '%', help: 'How much the phosphor blooms around text and lines.' }, t.glow ?? 55, set('glow', 'glw')),
      field({ key: 'curvature', label: 'Curved glass', type: 'toggle', help: 'Darkened, rounded corners like a tube screen.' }, t.curvature !== false, set('curvature')),
      field({ key: 'flicker', label: 'Flicker', type: 'toggle', help: 'A faint, constant shimmer. Off is easier on the eyes.' }, !!t.flicker, set('flicker')),
      seg('Screen mask', [opt('none', 'None'), opt('grille', 'Stripes'), opt('dots', 'Dots'), opt('lcd', 'LCD grid')], t.mask || 'none', set('mask'),
        'The fine pattern of a real screen up close: the colour stripes of a Trinitron-style tube, the dots of a shadow-mask tube, or the gaps between LCD pixels.'),
      field({ key: 'grain', label: 'Grain', type: 'range', min: 0, max: 100, unit: '%', help: 'Moving film or tape noise over the screen.' }, t.grain ?? 0, set('grain', 'grn')),
      field({ key: 'fringe', label: 'Colour fringing', type: 'range', min: 0, max: 100, unit: '%', help: 'Red and blue edges, like a worn tube or a VHS tape. Costs some speed on older tablets.' }, t.fringe ?? 0, set('fringe', 'frg')),
      field({ key: 'rollbar', label: 'Rolling bar', type: 'toggle', help: 'A faint band drifting down the screen, like a camera filming a CRT.' }, !!t.rollbar, set('rollbar')),
      seg('Album art', [opt('dither', 'Colour pixels'), opt('mono', 'Phosphor pixels'), opt('tint', 'Tinted'), opt('color', 'Full colour')], t.artStyle || 'dither', set('artStyle'),
        'Pixels redraws covers like an old computer: in a retro colour palette, or only in the phosphor colour. Tinted keeps the detail in one colour.')),

    block('Frame', 'What surrounds the keys.',
      seg('Style', styles('frame'), frame, setAgain('frame')),
      frame !== 'none'
        ? field({ key: 'frameSize', label: styleNamed('frame', frame)?.sizeLabel || 'Border space', type: 'range', min: 2, max: 50, unit: '%', help: 'As a share of one key.' }, t.frameSize ?? 24, set('frameSize', 'fs'))
        : null,
      field({ key: 'margin', label: 'Space around the deck', type: 'range', min: 0, max: 60, unit: 'px' }, t.margin ?? 14, set('margin', 'mg'))),

    block('Layout', 'How the deck uses the screen. These stay put when you switch looks or packs.',
      seg('Key shape', [opt('square', 'Square'), opt('fill', 'Fill the screen')], t.keyShape === 'fill' ? 'fill' : 'square', set('keyShape'),
        `Fill the screen stretches the keys to use all the room, so they come out wider or taller than square.${storedPrefs().fit === 'look' ? '' : ' This device has its own choice (Settings → Device → Key size), so this won’t change it here.'}`),
      seg('Largest key', [opt(0, 'No limit'), opt(100, 'Small'), opt(150, 'Medium'), opt(220, 'Large')], [100, 150, 220].includes(Number(t.maxKey)) ? Number(t.maxKey) : 0, set('maxKey'),
        'On a big screen, keeps the keys from growing past this and leaves the extra room around them.'),
      seg('Deck position', [opt('center', 'Centre'), opt('top', 'Top')], t.deckAlign === 'top' ? 'top' : 'center', set('deckAlign'), 'Where the keys sit when the screen has room to spare.'),
      seg('Bar position', [opt('top', 'Top'), opt('bottom', 'Bottom')], t.barPos === 'bottom' ? 'bottom' : 'top', set('barPos'),
        'The bar with the pages, layout tabs and settings. At the bottom it sits just above the status line, closer to your thumbs.')),

    nightBlock(t, set, again),

    block('Keys', null,
      seg('Style', styles('keyStyle'), t.keyStyle || 'box', set('keyStyle')),
      seg('Faders', styles('faderStyle'), known('faderStyle', t.faderStyle, 'console'), set('faderStyle'),
        'Volume, brightness and other sliders. A key can pick its own in the editor.'),
      seg('When pressed', [opt('invert', 'Invert'), opt('flash', 'Flash'), opt('sink', 'Sink'), opt('none', 'Nothing')], t.press || 'invert', set('press')),
      seg('Press effect', styles('pressFx'), known('pressFx', t.pressFx, 'none'), set('pressFx'),
        'Plays once on top of the above each time a key is pressed. Off with the battery saver.'),
      field({ key: 'gap', label: 'Spacing', type: 'range', min: 0, max: 24, unit: 'px' }, t.gap, set('gap', 'gap')),
      field({ key: 'radius', label: 'Corners', type: 'range', min: 0, max: 24, unit: 'px' }, t.radius, set('radius', 'rad')),
      field({ key: 'brightness', label: 'Brightness', type: 'range', min: 20, max: 100, unit: '%' }, t.brightness ?? 100, set('brightness', 'br'))),

    block('Text & icons', null,
      fontPick(t, 'Key font', 'titleFont', 'mono', 'Play / Pause · Mic Mute · Discord', again),
      fontPick(t, 'Big numbers', 'numberFont', 'same', '12:34   56%   -1:07', again, { same: 'Same as key font' }),
      seg('Numbers drawn as', styles('readout'), known('readout', t.readout, 'plain'), set('readout'),
        'Clocks, meters, timers and counters.'),
      fontPick(t, 'Status line font', 'statusFont', 'mono', 'MAIN> PLAY / PAUSE [OK 4MS]', again),
      h('div.fld', {}, h('span.lbl', {}, 'Your fonts'),
        h('div.font-list', {},
          (t.fonts || []).map((f) => h('span.font-chip', {},
            h('span', { style: { fontFamily: fontStack(`custom:${f.id}`, t) } }, f.name),
            iconBtn('x', `Remove ${f.name}`, () => {
              theme((th) => {
                th.fonts = (th.fonts || []).filter((x) => x.id !== f.id);
                for (const k of ['titleFont', 'numberFont', 'statusFont']) if (th[k] === `custom:${f.id}`) th[k] = k === 'numberFont' ? 'same' : 'mono';
              });
              again();
            }))),
          btn('Upload font…', async () => { if (await uploadFont()) again(); }, { ic: 'upload', cls: 'sm' })),
        h('p.help', {}, 'TTF, OTF, WOFF or WOFF2, e.g. a dot-matrix font like NDot 57. Phosphor keeps the file, so the font shows on every phone and tablet too. Then pick it above.')),
      field({ key: 'caps', label: 'UPPERCASE titles', type: 'toggle' }, t.caps !== false, set('caps')),
      seg('Long titles', [opt('shrink', 'Shrink to fit'), opt('scroll', 'Scroll'), opt('wrap', 'Wrap')], t.titleFit || 'shrink', set('titleFit'),
        'Titles always size themselves to the key. This decides what happens when one is still too long. Each key can override it.'),
      seg('Scroll speed', [opt('slow', 'Slow'), opt('normal', 'Normal'), opt('fast', 'Fast')], t.scrollSpeed || 'normal', set('scrollSpeed'),
        'How fast text that doesn’t fit rolls by, e.g. long song titles.'),
      field({ key: 'textScale', label: 'Text size', type: 'range', min: 70, max: 150, step: 5, unit: '%' }, t.textScale ?? 100, set('textScale', 'tsc')),
      field({ key: 'iconScale', label: 'Icon size', type: 'range', min: 60, max: 140, step: 5, unit: '%' }, t.iconScale ?? 100, set('iconScale', 'isc'))),

    block('Behaviour', null,
      field({ key: 'boot', label: 'Boot sequence', type: 'toggle', help: 'Plays when the deck opens, and when it comes back after more than half a minute away. Tap to skip it.' }, t.boot !== false, setAgain('boot')),
      t.boot !== false ? [
        seg('Boot style', bootStyles(), t.bootStyle || 'auto', set('bootStyle'), 'Match the look picks the one that suits the look on screen.'),
        h('div.fld', {}, btn('Preview', () => startBoot(document.body, { preview: true }), { cls: 'sm' }))] : null,
      seg('When disconnected', [opt('alert', 'Red alert'), opt('caution', 'Caution bars'), opt('simple', 'Small label')], t.offlineStyle || 'alert', (v) => { set('offlineStyle')(v); again(); },
        'What the deck shows when it can’t reach Phosphor. Very short dropouts don’t trigger it.'),
      h('div.cols2', {}, [['offlineClosed', 'When Phosphor is closed'], ['offlinePower', 'When the host computer shuts down, restarts or logs out'], ['offlineSleep', 'When the host computer sleeps']].map(([key, label]) =>
        field({ key, label, type: 'select', options: [opt('auto', 'Automatic'), opt('terminate', 'Termination'), opt('standby', 'Standby'), opt('alert', 'Red alert'), opt('caution', 'Caution bars'), opt('simple', 'Small label')] }, t[key] || 'auto', setAgain(key)))),
      h('div.fld', {}, h('p.help', {}, 'Automatic shows Termination when Phosphor is closed and Standby for the rest, or the small label if that’s picked above. After a crash or a lost network the deck shows the screen picked above.')),
      seg('Warning colours', [opt('warning', 'Orange and red'), opt('theme', 'Match the theme')], t.offlineColor || 'warning', set('offlineColor')),
      offlineWords(t, again),
      field({ key: 'showBar', label: 'Show the top bar', type: 'toggle', help: 'Turn off for a clean, full-screen pad, without the status line too. Tap the edge where it was to bring the bar back.' }, t.showBar, setAgain('showBar')),
      t.showBar ? field({ key: 'statusLine', label: 'Show the status line', type: 'toggle', help: 'The command line at the bottom, which says what each press did.' }, t.statusLine !== false, setAgain('statusLine')) : null,
      t.showBar && t.statusLine !== false ? [statusBlock(t, again),
        field({ key: 'statusClock', label: 'Clock in the status line', type: 'toggle' }, t.statusClock !== false, set('statusClock'))] : null,
      field({ key: 'haptics', label: 'Vibrate on press', type: 'toggle', help: 'On Android. Its length and style are set per device, in Settings → Device.' }, t.haptics, set('haptics'))));
}

/** What the disconnect screens say, per reason. Empty fields keep Phosphor's own words; they're the same in every look. */
let wordsFor = 'closed';
function offlineWords(t) {
  const box = h('div.off-words');
  const draw = () => {
    const mine = t.offlineText?.[wordsFor] || {};
    const [title, text, word] = wordsOf(wordsFor);
    const style = styleOf(wordsFor);
    const set = (f) => (v) => theme((th) => {
      const all = { ...th.offlineText }; const one = { ...all[wordsFor], [f]: v.trim() };
      if (!one[f]) delete one[f];
      if (Object.keys(one).length) all[wordsFor] = one; else delete all[wordsFor];
      th.offlineText = all; t = th;
    }, `ow-${wordsFor}-${f}`);
    const input = (f, label, n, placeholder, help) => h('div.fld', {}, h('label.lbl', { for: `ow-${f}` }, label),
      h('input.in', { id: `ow-${f}`, type: 'text', maxlength: n, placeholder, value: mine[f] || '', autocomplete: 'off', onInput: (e) => set(f)(e.target.value) }), help ? h('p.help', {}, help) : null);
    box.replaceChildren(
      h('div.fld', {}, h('label.lbl', { for: 'ow-for' }, 'Preview and your own words'),
        h('div.row', {}, h('select.in', { id: 'ow-for', value: wordsFor, onChange: (e) => { wordsFor = e.target.value; draw(); } }, WORDS.map(([v, l]) => h('option', { value: v, selected: v === wordsFor }, l))),
          style === 'simple' ? null : btn('Preview', () => previewOffline(wordsFor), { cls: 'sm' })),
        h('p.help', {}, style === 'simple' ? 'This one only shows the small label, which has no words to change.' : 'Leave a field empty for the usual text. Your words stay when you switch looks.')),
      ...(style === 'simple' ? [] : [
        h('div.cols2', {}, input('title', 'Big title', 28, title), style === 'alert' || style === 'terminate' ? input('word', 'Small word', 9, word, 'In the hexagons behind it.') : null),
        input('text', 'Message', 90, text)]));
  };
  draw();
  return box;
}

/** Status line settings: the prompt, which things it shows (several at once), and how. */
function statusBlock(t, again) {
  const items = statusItems(t);
  const setItems = (next) => { theme((th) => { th.statusShow = next; }); again(); };
  const pick = h('div.st-pick', {}, SOURCES.map(([v, label]) => {
    const at = items.indexOf(v);
    return h(`button${at >= 0 ? '.on' : ''}`, {
      type: 'button', 'aria-pressed': at >= 0 ? 'true' : 'false',
      onClick: () => setItems(at >= 0 ? items.filter((x) => x !== v) : [...items, v]),
    }, at >= 0 && items.length > 1 ? h('b', {}, String(at + 1)) : null, label);
  }));
  const set = (key, tag) => (v) => theme((th) => { th[key] = v; }, tag);
  return h('div', {},
    h('div.fld', {}, h('span.lbl', {}, 'Status line prompt'),
      h('input.in', { value: t.statusPrompt || '', placeholder: 'Page name, e.g. MAIN',
        onInput: (e) => theme((th) => { th.statusPrompt = e.target.value.slice(0, 40); }, 'stp') }),
      h('p.help', {}, 'Your own name for the prompt, e.g. user → USER>. Use {page} for the page name: user@deck:{page}$. Empty shows the page name.')),
    h('div.fld', {}, h('span.lbl', {}, 'Status line shows'), pick,
      h('p.help', {}, items.length
        ? 'Pick as many as you like; the numbers are the order. Tap one again to remove it.'
        : 'Nothing picked: just the prompt. Pick as many as you like.')),
    items.length > 1
      ? h('div.fld', {}, h('span.lbl', {}, 'Several things'),
        segmented([{ value: 'row', label: 'Side by side' }, { value: 'cycle', label: 'Take turns' }], t.statusMulti || 'row', (v) => { theme((th) => { th.statusMulti = v; }); again(); }))
      : null,
    items.length > 1 && t.statusMulti === 'cycle'
      ? field({ key: 'statusCycle', label: 'Seconds each', type: 'range', min: 2, max: 30, unit: 's' }, t.statusCycle ?? 6, set('statusCycle', 'stc'))
      : null,
    items.includes('custom')
      ? field({ key: 'statusText', label: 'Your text', type: 'text', placeholder: 'e.g. ON AIR · !discord' }, t.statusText || '', set('statusText', 'stx'))
      : null,
    !items.includes('presses')
      ? field({ key: 'statusPresses', label: 'Show button presses too', type: 'toggle', help: 'A press shows for a few seconds, then the line goes back.' }, t.statusPresses !== false, set('statusPresses'))
      : null,
    h('p.help', { style: { marginBottom: '14px' } }, 'Button presses types out what each key does (PLAY, PAUSE, MIC MUTE…) and whether it worked. Last notification needs the Notifications plugin; its settings decide whether message text shows.'));
}

/** A plugin setting that's a link the plugin makes (e.g. an install link with a token), plus a status line. */
function linkField(f) {
  const body = h('div.row', {}, h('span.dim.mono', {}, 'Loading…'));
  const el = h('div.fld', {}, h('span.lbl', {}, f.label), body, f.help ? h('p.help', {}, f.help) : null);
  let shown = '';
  let first = true;
  const load = () => api('GET', f.from).then((r) => {
    // a sign-in in progress ("wait") is checked again every few seconds while this field is on screen
    if (r.wait && (first || el.isConnected)) setTimeout(() => { if (el.isConnected) load(); }, 3000);
    first = false;
    const now = JSON.stringify(r);
    if (now === shown) return;
    shown = now;
    body.replaceChildren(
      r.href ? h('a.btn.sm', { href: r.href, target: '_blank', rel: 'noopener' }, icon(r.wait ? 'link' : 'download', 15), r.label || 'Open') : null,
      r.status ? h(`span.mono.${r.ok ? 'ok-text' : 'dim'}`, { style: { marginLeft: r.href ? '10px' : '0' } }, r.status) : null);
  }).catch((e) => body.replaceChildren(h('span.dim', {}, e.message)));
  load();
  return el;
}

/** A font picker: built-ins, uploaded fonts, upload a new one, or a font installed on the device. */
function fontPick(t, label, key, def, sample, again, extra = {}) {
  const cur = t[key] || def;
  const sel = h('select.in', {
    onChange: async (e) => {
      const v = e.target.value;
      if (v === '__upload') { if (!(await uploadFont(key))) sel.value = cur; again(); return; }
      if (v === '__local') {
        const name = await promptDialog('Use an installed font', { label: 'The font’s name as installed on this device, e.g. NDot 57. It only shows on devices that have it: upload the file to use it everywhere.', ok: 'Use font' });
        if (name) theme((th) => { th[key] = `local:${name}`; });
        again();
        return;
      }
      theme((th) => { th[key] = v; });
      again();
    },
  }, fontOptions(t, cur, extra).map((o) => h('option', { value: o.value }, o.label)),
  h('option', { value: '__upload' }, 'Upload a font file…'), h('option', { value: '__local' }, 'Installed font…'));
  sel.value = cur;
  const shown = key === 'numberFont' && cur === 'same' ? t.titleFont : cur;
  return h('div.fld', {}, h('span.lbl', {}, label), sel,
    h('div.font-sample', { style: { fontFamily: fontStack(shown, t) } }, sample));
}

/** Upload a font file into the deck's fonts (and use it for `useFor`, if given). Returns true when added. */
async function uploadFont(useFor) {
  const file = await pickFile('.ttf,.otf,.woff,.woff2');
  if (!file) return false;
  try {
    const { url } = await api('POST', '/api/upload', file, { raw: true, type: 'application/octet-stream' });
    if (!/\.(ttf|otf|woff2?)$/.test(url)) throw new Error('That file isn’t a font');
    const id = url.split('/').pop().split('.')[0];
    const name = file.name.replace(/\.(ttf|otf|woff2?)$/i, '').replace(/[_]+/g, ' ').trim().slice(0, 40) || 'Font';
    theme((th) => {
      th.fonts = [...(th.fonts || []).filter((f) => f.id !== id), { id, name, url }];
      if (useFor) th[useFor] = `custom:${id}`;
    });
    toast(`Added ${name}`, 'ok');
    return true;
  } catch (e) { toast(e.message, 'error'); return false; }
}

function pluginsView() {
  const busy = (el, fn) => async () => {
    el.disabled = true; el.classList.add('busy');
    try { await fn(); } catch (err) { toast(err.message, 'error'); } finally { el.disabled = false; el.classList.remove('busy'); }
  };
  const fromFile = btn('Install .zip', null, { ic: 'upload' });
  fromFile.onclick = busy(fromFile, async () => {
    const f = await pickFile('.zip,application/zip');
    if (!f) return;
    const r = await api('POST', '/api/plugins/install', f, { raw: true, type: 'application/zip' });
    toast(r.result.status === 'active' ? `Installed ${r.result.id} ${r.result.version}` : `Installed, but it failed to start: ${r.result.error}`, r.result.status === 'active' ? 'success' : 'warn');
  });
  const fromUrl = btn('From link', () => {
    const input = h('input.in', { placeholder: 'https://…/plugin.zip' });
    modal({ title: 'Install plugin from a link', body: h('div', {}, h('p.dim', {}, 'Only install plugins you trust: they run with full access to the host computer.'), input), actions: [
      { label: 'Cancel', run: (c) => c() },
      { label: 'Install', primary: true, run: async (c) => { try { const r = await api('POST', '/api/plugins/install', { url: input.value.trim() }); toast(`Installed ${r.result.id}`, 'success'); c(); } catch (err) { toast(err.message, 'error'); } } },
    ] });
  }, { ic: 'link' });
  const check = btn('Check updates', null, { ic: 'refresh' });
  check.onclick = busy(check, async () => {
    const { results } = await api('POST', '/api/plugins/check-updates');
    const n = results.filter((r) => r.update).length;
    toast(!results.length ? 'No plugins have an update link' : n ? `${n} update(s) available` : 'Everything is up to date', n ? 'info' : 'success');
  });
  const rescan = btn('Rescan folder', null, { ic: 'search' });
  rescan.onclick = busy(rescan, async () => { await api('POST', '/api/plugins/rescan'); toast('Rescanned data/plugins', 'success'); });

  const list = [...S.plugins].sort((a, b) => (a.source === b.source ? a.name.localeCompare(b.name) : a.source === 'installed' ? -1 : 1));
  return h('div', {},
    block('Plugins', 'Every action comes from a plugin. Install, update, reload or switch them off without restarting.', h('div.row.wrap', {}, fromFile, fromUrl, check, rescan)),
    h('div.plugins', {}, list.map((p) => pluginCard(p, busy))),
    h('p.help', {}, 'Write your own: see docs/PLUGINS.md. A plugin in data/plugins with the same id as a built-in one replaces it.'));
}

/** A plugin setting. Selects with `optionsFrom` (a URL answering {options: [{value, label}]})
 *  fill their list when shown, e.g. the audio devices on this computer. */
function settingField(f, value, onChange, all = {}) {
  if (f.type === 'link') return linkField(f);
  if (f.type === 'event-alerts') return eventAlertsField(f, value, onChange);
  if (f.type === 'checklist') return checklistField(f, value, onChange);
  if (f.type === 'levels') return levelsField(f, value, onChange, all[f.evenIfOff] === false);
  if (f.type === 'source-rules') return sourceRulesField(f, value, onChange);
  if (f.type === 'app-rules') return rulesField(f, value, onChange);
  if (f.type === 'button') return h('div.fld', {}, h('span.lbl', {}, f.label), btn(f.text, () => api('GET', f.from).then((r) => { if (r?.message) toast(r.message, r.level || 'success'); }).catch((err) => toast(err.message, 'error')), { cls: 'sm' }), f.help ? h('p.help', {}, f.help) : null);
  if (f.type !== 'select' || !f.optionsFrom) return field(f, value, onChange);
  const cur = value ?? f.default ?? '';
  const base = (f.options || []).map((o) => (typeof o === 'object' ? o : { value: o, label: o }));
  const withCur = (opts) => (opts.some((o) => o.value === cur) || cur === '' ? opts : [...opts, { value: cur, label: `${cur} (not found)` }]);
  const el = field({ ...f, options: withCur(base) }, cur, onChange);
  api('GET', f.optionsFrom).then(({ options }) => {
    const sel = el.querySelector('select');
    if (!sel || !options?.length) return;
    const now = sel.value;
    sel.replaceChildren(...withCur(options).map((o) => h('option', { value: o.value }, o.label)));
    sel.value = now;
  }).catch(() => {});
  return el;
}

/** Auto Layouts: which app opens which layout. The first match from the top wins. */
function rulesField(f, value, onChange) {
  const rules = (Array.isArray(value) ? value : []).map((r) => ({ ...r }));
  const state = h('p.help', {}, 'Looking for windows…');
  const list = h('datalist', { id: 'app-rules-apps' });
  const body = h('div.rules');
  const changed = () => onChange(rules.map((r) => ({ ...r })));
  const pages = Object.values(S.deck.pages);
  const draw = () => body.replaceChildren(...rules.map((r, i) => h('div.row.rule', {},
    h('input.in', { value: r.app || '', placeholder: 'App or window title', list: 'app-rules-apps', 'aria-label': 'App', onInput: (e) => { r.app = e.target.value; changed(); } }),
    h('span.dim', {}, '→'),
    h('select.in', { value: r.page || '', 'aria-label': 'Layout', onChange: (e) => { r.page = e.target.value; changed(); } },
      h('option', { value: '' }, '— layout —'), pages.map((p) => h('option', { value: p.id }, p.name))),
    iconBtn('arrow-up', 'Move up', () => { if (!i) return; [rules[i - 1], rules[i]] = [rules[i], rules[i - 1]]; changed(); draw(); }),
    iconBtn('x', 'Remove', () => { rules.splice(i, 1); changed(); draw(); }))));
  draw();
  const pull = async () => {
    try {
      const r = await api('GET', f.from);
      state.textContent = r.error || (r.ok ? `Watching for the active window.${r.apps.length ? ` Seen: ${r.apps.slice(0, 6).join(', ')}` : ' Switch to an app to see its name here.'}` : 'Starting…');
      list.replaceChildren(...r.apps.map((a) => h('option', { value: a })));
    } catch { state.textContent = 'Turn this plugin on to use it.'; }
  };
  const timer = setInterval(() => { if (!state.isConnected) clearInterval(timer); else if (state.offsetParent) pull(); }, 2500); // only while it's unfolded
  return h('div.fld', {}, h('span.lbl', {}, f.label), body, btn('Add app', () => { rules.push({ app: '', page: '' }); changed(); draw(); }, { ic: 'plus', cls: 'sm' }), list, state, h('p.help', {}, f.help));
}

/** Start Phosphor at login (a systemd user service on the computer running it). */
export function autostartField() {
  const body = h('div', {}, h('p.dim', {}, 'Checking…'));
  const draw = (s) => body.replaceChildren(s.supported
    ? field({ key: 'autostart', label: 'Start Phosphor when you log in', type: 'toggle',
      help: (s.service ? 'Phosphor is running in the background now.' : s.enabled ? 'From the next login it runs in the background, and restarts if it crashes. The copy running now isn’t affected.' : 'Runs in the background without a terminal, and restarts if it crashes.')
        + (S.security.pinSet ? ` For the PIN, open http://localhost:${S.server.port} on the host computer, then Settings → Connect.` : '') },
    s.enabled, async (v) => { try { draw(await api('PUT', '/api/autostart', { enabled: v })); toast(v ? 'Phosphor will start when you log in' : 'Phosphor won’t start by itself', 'success'); } catch (err) { toast(err.message, 'error'); draw(s); } })
    : h('p.dim', {}, 'This needs Linux with systemd.'));
  api('GET', '/api/autostart').then(draw).catch((err) => body.replaceChildren(h('p.dim', {}, err.message)));
  return body;
}
function autostartBlock() {
  return block('The host computer', null, autostartField(),
    field({ key: 'restartPause', label: 'Pause when restarting', type: 'range', min: 0, max: 60, step: 1, unit: ' s', help: 'How long Phosphor sleeps between stopping and starting again, with the button below, the Restart Phosphor key or Ctrl+R in its terminal.' },
      S.deck.theme.restartPause ?? 10, (v) => theme((th) => { th.restartPause = v; }, 'rp')),
    h('div.fld', {}, btn('Restart Phosphor', async (e) => {
      const b = e.currentTarget; b.disabled = true;
      try { await saveNow(); await api('POST', '/api/restart', {}); open?.close(); } catch (err) { toast(err.message, 'error'); b.disabled = false; }
    }, { cls: 'sm', ic: 'repeat' })));
}

function pluginCard(p, busy) {
  const status = { active: 'running', disabled: 'off', error: 'failed', inactive: 'stopped' }[p.status] || p.status;
  const toggle = h('label.switch', { title: p.status === 'disabled' ? 'Turn on' : 'Turn off' },
    h('input', { type: 'checkbox', checked: p.status !== 'disabled', onChange: async (e) => {
      try { await api('POST', `/api/plugins/${p.id}/${e.target.checked ? 'enable' : 'disable'}`); } catch (err) { toast(err.message, 'error'); e.target.checked = !e.target.checked; }
    } }), h('i'));
  const reload = iconBtn('refresh', 'Reload');
  reload.onclick = busy(reload, async () => { await api('POST', `/api/plugins/${p.id}/reload`); toast(`Reloaded ${p.name}`, 'success'); });
  let upd = null;
  if (p.update) { upd = btn(`Update → ${p.update.version}`, null, { cls: 'primary sm' }); upd.onclick = busy(upd, async () => { await api('POST', `/api/plugins/${p.id}/update`); toast(`${p.name} updated`, 'success'); }); }
  const del = p.source === 'installed' ? iconBtn('trash', p.overridesBuiltin ? 'Remove update' : 'Uninstall', async () => {
    if (!await confirmDialog(`Remove ${p.name}?`, p.overridesBuiltin ? 'The built-in version comes back.' : 'Keys using it will stop working.', { ok: 'Remove' })) return;
    try { await api('DELETE', `/api/plugins/${p.id}`); toast(`Removed ${p.name}`, 'success'); } catch (err) { toast(err.message, 'error'); }
  }) : null;
  let settings = null;
  if (p.settingsSchema.length) {
    const draft = { ...p.settings };
    const save = btn('Save', null, { cls: 'primary sm' });
    save.onclick = busy(save, async () => { await api('PUT', `/api/plugins/${p.id}/settings`, { settings: draft }); toast('Saved', 'success'); });
    settings = h('details.p-set', {}, h('summary', {}, icon('settings', 13), 'Settings'),
      h('div', {}, p.settingsSchema.map((f) => settingField(f, draft[f.key], (v) => { draft[f.key] = v; }, draft)), save));
  }
  return h(`article.plugin.s-${p.status}`, {},
    h('div.p-head', {},
      h('div.p-title', {}, h('b', {}, p.name), h('span.mono.dim', {}, `v${p.version}`),
        h('span.tag', {}, p.source === 'installed' ? (p.overridesBuiltin ? 'updated' : 'installed') : 'built-in'),
        h(`span.status.mono`, {}, status)),
      h('div.row', {}, upd, reload, del, toggle)),
    p.description ? h('p.dim', {}, p.description) : null,
    p.error ? h('pre.err', {}, p.error) : null,
    p.updateError ? h('p.help', {}, `Update check failed: ${p.updateError}`) : null,
    h('p.help.mono', {}, `${p.id} · ${p.actionCount} actions${p.author ? ` · ${p.author}` : ''}`),
    settings);
}

function connectView() {
  const pin = h('p.dim');
  if (S.security.pinSet) {
    if (S.server.isLocal) api('GET', '/api/security/pin').then((r) => pin.replaceChildren('PIN ', h('b.pin.mono', {}, r.pin))).catch(() => {});
    else pin.textContent = 'You’ll need the PIN shown on the host computer.';
  } else pin.textContent = 'No PIN set: any device on your network can use the deck.';
  const copy = (t) => navigator.clipboard?.writeText(t).then(() => toast('Copied', 'success'), () => toast(t));
  return h('div', {},
    block('Open the deck on another device', 'Same Wi-Fi as the host computer, then open:',
      h('div.urls', {}, (S.server.addresses || []).map((u) => h('div.url', {}, h('code', {}, u), iconBtn('copy', 'Copy', () => copy(u))))), pin),
    secureBlock(copy),
    block('Tips', null, h('ul.tips', {},
      h('li', {}, 'Phone or tablet: use “Add to Home Screen” so it opens full screen like an app.'),
      h('li', {}, 'Hold the device sideways: decks are wider than tall.'),
      h('li', {}, `Can’t connect? Allow port ${S.server.port} in the firewall: `, h('code', {}, `sudo firewall-cmd --add-port=${S.server.port}/tcp --permanent && sudo firewall-cmd --reload`)))));
}

/** Settings → Connect → the secure address (HTTPS), and how a device comes to trust it. */
function secureBlock(copy) {
  const body = h('div', {}, h('p.dim', {}, 'Loading…'));
  const restart = () => h('div.fld', {}, btn('Restart Phosphor now', async (e) => {
    const b = e.currentTarget; b.disabled = true;
    try { await saveNow(); await api('POST', '/api/restart', {}); open?.close(); } catch (err) { toast(err.message, 'error'); b.disabled = false; }
  }, { cls: 'sm primary', ic: 'repeat' }));
  const draw = (st) => {
    const port = h('input.in.mono', { type: 'number', min: 1024, max: 65535, value: st.port, style: { width: '9em' } });
    const save = async (patch) => { try { draw(await api('PUT', '/api/https', patch)); } catch (err) { toast(err.message, 'error'); } };
    const lan = (S.server.addresses || [])[0] || `http://${location.hostname}:${S.server.port}`;
    const certUrl = `${lan}/phosphor-ca.crt`;
    body.replaceChildren(
      field({ key: 'https', label: 'Secure address (HTTPS)', type: 'toggle' }, st.on, (v) => save({ on: v })),
      st.on ? h('div.fld', {}, h('span.lbl', {}, 'Port'), h('div.row', {}, port, btn('Save', () => save({ port: Number(port.value) }), { cls: 'sm' })),
        h('p.help', {}, `Allow it in the firewall too: `, h('code', {}, `sudo firewall-cmd --add-port=${st.port}/tcp --permanent && sudo firewall-cmd --reload`))) : null,
      st.error ? h('p.err', {}, `It didn’t start: ${st.error}`) : null,
      st.restart ? h('p.warn', {}, st.newCertificate ? 'Restart Phosphor to make the new certificate, then install it on each device again (remove the old one first).'
        : st.on ? 'Restart Phosphor to start the secure address.' : 'Restart Phosphor to stop the secure address.') : null,
      st.restart ? restart() : null,
      st.urls?.length ? h('div.urls', {}, st.urls.map((u) => h('div.url', {}, h('code', {}, u), iconBtn('copy', 'Copy', () => copy(u))))) : null,
      st.on ? h('div', {},
        h('p.dim', {}, 'Each device trusts Phosphor once, by installing its certificate:'),
        h('ol.tips', {},
          h('li', {}, 'On the device, download ', h('a', { href: certUrl, download: 'phosphor-ca.crt' }, 'the certificate'), ' from ', h('code', {}, certUrl), '.'),
          h('li', {}, 'Android: Settings → Security → More security settings → Encryption and credentials → Install a certificate → CA certificate, then pick phosphor-ca.crt. Chrome and Edge trust it from then on. (Firefox for Android ignores it unless you turn on its own setting for third-party certificates.)'),
          h('li', {}, 'iPad or iPhone: open the link in Safari and allow the download. Then Settings → General → VPN and Device Management → install it, and Settings → General → About → Certificate Trust Settings → turn on “Phosphor on …” (installing alone isn’t enough: without this switch Safari still won’t trust it).'),
          h('li', {}, 'A computer: add it to the system’s or the browser’s trusted certificate authorities.'),
          h('li', {}, 'Open the secure address, enter the PIN once, and use “Add to Home Screen”.')),
        h('p.help', {}, 'The certificate can only vouch for addresses on a home network, never for a real website. ',
          st.fingerprint ? ['Its fingerprint (SHA-256) is ', h('code', { style: { wordBreak: 'break-all' } }, st.fingerprint), '.'] : null),
        st.oldCertificate && !st.newCertificate ? h('p.warn', {}, 'This certificate was made by an older Phosphor in a way iPads and iPhones can turn down, even once installed and trusted. If one won’t open the secure address, make a new certificate below.') : null,
        st.newCertificate ? null : h('div.fld', {}, btn('Make a new certificate', async (e) => {
          if (!await confirmDialog('Make a new certificate?', 'Every device that uses the secure address has to install the new one (and should remove the old one). The old one is kept in the tls folder, set aside.', { ok: 'Make a new one', danger: false })) return;
          try { draw(await api('POST', '/api/https/new-certificate', {})); } catch (err) { toast(err.message, 'error'); }
        }, { cls: 'sm', ic: 'refresh' }), h('p.help', {}, 'For when a device won’t trust the current one. It’s made when Phosphor restarts.'))) : null);
  };
  api('GET', '/api/https').then(draw).catch((err) => body.replaceChildren(h('p.dim', {}, err.message)));
  return block('Secure address', 'An https address for tablets and phones. With it, the deck can keep the screen on, and an app added to the home screen still opens while the host computer is off or starting up.', body);
}

function securityView(again) {
  const sec = S.security;
  const pin = h('input.in.mono', { inputmode: 'numeric', maxlength: 12, placeholder: '4–12 digits', autocomplete: 'off' });
  const now = h('p.dim');
  if (sec.pinSet && S.server.isLocal) api('GET', '/api/security/pin').then((r) => now.replaceChildren('PIN now: ', h('b.pin.mono', {}, r.pin))).catch(() => {});
  const save = async (body, msg) => {
    try { const r = await api('PUT', '/api/security', body); S.security = r.security; toast(msg, 'success'); again(); } catch (err) { toast(err.message, 'error'); }
  };
  return h('div', {},
    block('PIN', 'Anyone who can open the deck can run its actions on the host computer. Changing the PIN signs out every other device.',
      sec.pinSet && S.server.isLocal ? now : null,
      h('div.row', {}, pin, btn(sec.pinSet ? 'Change PIN' : 'Set PIN', () => save({ pin: pin.value.trim() }, 'PIN saved'), { cls: 'primary' })),
      sec.pinSet ? btn('Remove PIN', async () => {
        if (await confirmDialog('Remove the PIN?', 'Any device on your network will be able to use the deck.', { ok: 'Remove' })) save({ pin: '' }, 'PIN removed');
      }, { cls: 'ghost danger sm' }) : null),
    block('On the host computer', null, field({ key: 't', label: 'No PIN needed on the host computer', type: 'toggle' }, sec.trustLocal, (v) => save({ trustLocal: v }, 'Saved'))),
    !S.server.isLocal && sec.pinSet ? block('This device', null, btn('Sign out', async () => { await api('POST', '/api/logout'); location.reload(); }, { ic: 'logout' })) : null);
}

function backupView() {
  return h('div', {},
    block('Export', 'Download your whole deck: pages, keys and theme.', h('a.btn', { href: '/api/export', download: '' }, icon('download', 15), 'Download')),
    block('Import', 'Replace the deck with one from a file.', btn('Import file', async () => {
      const f = await pickFile('.json,application/json');
      if (!f) return;
      try {
        const data = JSON.parse(await f.text());
        if (!await confirmDialog('Replace your deck?', 'All pages and keys will be replaced.', { ok: 'Replace' })) return;
        await api('POST', '/api/import', data);
        toast('Imported', 'success');
      } catch (err) { toast(`Import failed: ${err.message}`, 'error'); }
    }, { ic: 'upload' })));
}

/** Battery saver and keeping the screen on, for a tablet or phone running on its battery. */
function batteryBlock(p, seg, opt, setP) {
  const plug = knowsBattery();
  const now = saving() ? (p.saver === 'unplugged' ? 'On now, because it’s unplugged.' : 'On now.')
    : p.saver === 'unplugged' ? (plug ? 'Off now, because it’s charging.' : 'This browser doesn’t say whether it’s charging, so this stays off.') : null;
  const canHold = 'wakeLock' in navigator;
  return block('Battery on this device', 'For a tablet or phone running on its battery. The screen itself uses the most power, so its brightness matters more than anything here.',
    seg('Battery saver', [opt('off', 'Off'), opt('on', 'On'), ...(plug || p.saver === 'unplugged' ? [opt('unplugged', 'When unplugged')] : [])], p.saver, setP('saver', true),
      [now, now ? ' ' : null, 'Visualizers run at 15 frames a second without smoothing. Long titles stop scrolling, blinking lights hold still, and song progress updates once a second. Glow, scanlines, flicker, spinning records and tapes, the background cover art and falling code are switched off, and the idle screen shows the clock instead of falling code.']),
    seg('Keep the screen on', [opt('always', 'Always'), ...(plug || p.keepOn === 'charging' ? [opt('charging', 'While charging')] : []), opt('never', 'No')], p.keepOn, setP('keepOn', true),
      canHold ? 'While the deck is open. No lets the device’s own screen timeout turn it off.'
        : 'This browser can’t keep the screen on for this page (that needs https or localhost), so the device’s own screen timeout applies either way.'),
    h('p.help.gap', {}, 'Also: the idle screen (below) pauses the deck behind it, and unless its style is Visualizer, the host computer stops sending visualizer frames to this device until it’s touched.'));
}

/** A key that does nothing but feel like one: the deck's own press handling, long press included. */
function feelKey() {
  const k = { id: 'feel-it', x: 0, y: 0, w: 1, h: 1, action: null, settings: {}, title: 'Feel it', icon: '', style: {}, hold: { action: 'none' } };
  const el = renderKey(k);
  el.tabIndex = 0;
  el.setAttribute('aria-label', 'Feel it: tap or hold');
  const down = livePointer({ send: () => true }, (kind) => buzz(kind, { always: true }));
  el.addEventListener('pointerdown', (e) => { if (e.button <= 0) down(e, k, null, el); });
  el.addEventListener('contextmenu', (e) => e.preventDefault()); // Android's own buzz would join in
  el.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); sampleVibration(); } });
  return h('div.feel', {}, el);
}

/** How this device vibrates on a press. A change is felt right away. */
let feel = 0;
function vibrationBlock(p, seg, opt, setP) {
  const can = canVibrate(); const on = p.vibrate !== 'off';
  const sample = (wait) => { clearTimeout(feel); feel = setTimeout(sampleVibration, wait); };
  return block('Vibration on this device', null,
    seg('Vibrate', [opt('on', 'On'), opt('off', 'Off')], on ? 'on' : 'off', setP('vibrate', true),
      !can ? 'This browser can’t vibrate. On Android, use Chrome. iPhones and iPads don’t allow it for web pages.'
        : S.deck.theme.haptics ? 'When you press a key and when an alert comes up.' : 'Off for the whole deck now: turn on Vibrate on press in Settings → Look.'),
    can && on ? [
      field({ key: 'vibrateMs', label: 'Length', type: 'range', min: 5, max: 150, step: 5, unit: ' ms', help: 'Of a tap. Long presses are a bit longer. Many phones can’t do very short ones.' },
        p.vibrateMs, (v) => { setDevicePref('vibrateMs', v); sample(200); }),
      seg('Style', vibrateStyles(), p.vibrateStyle, (v) => { setP('vibrateStyle', true)(v); sample(0); }, styleHelp(p.vibrateStyle)),
      h('div.fld', {}, h('span.lbl', {}, 'Try it'), feelKey(), h('p.help', {}, 'Tap it, or hold it for a long press. It works like a key on the deck.')),
      h('div.row.wrap', {}, btn('Nothing happens?', () => { const r = testVibration(); toast(r.text, r.ok ? 'info' : 'warn', { timeout: 18000 }); }, { cls: 'sm' })),
    ] : null);
}

/** This device: visualizer performance, the debug overlay, live numbers and the server log. */
function deviceView(again) {
  const p = storedPrefs();
  const opt = (value, label) => ({ value, label });
  const seg = (label, options, value, onChange, help) => h('div.fld', {}, h('span.lbl', {}, label), segmented(options, value, onChange), help ? h('p.help', {}, help) : null);
  const setP = (k, re) => (v) => { setDevicePref(k, v); if (re) again(); };

  // the visualizer rate this device asks for, refreshed while this pane is open
  const fpsNow = h('span.mono');
  const paint = () => {
    if (!fpsNow.isConnected && started) { clearInterval(timer); return; }
    started = true;
    fpsNow.textContent = `${wantedVizFps()}/s`;
  };
  let started = false;
  const timer = setInterval(paint, 1000);
  requestAnimationFrame(paint);

  return h('div', {},
    batteryBlock(p, seg, opt, setP),
    block('Screen on this device', null,
      seg('Key size', [opt('fill', 'Fill the screen'), opt('square', 'Square keys'), opt('look', 'As the look says')], p.fit, setP('fit', true),
        p.fit === 'square' ? 'Keys stay square, so there can be empty space beside or below them.'
          : p.fit === 'look' ? 'Goes by Settings → Look → Key shape.' : 'Keys stretch to use the whole screen, with no empty space around the deck.')),
    vibrationBlock(p, seg, opt, setP),
    block('Alerts on this device', 'Go-live, Twitch event, timer and warning alerts. Other devices keep their own setting.',
      seg('Show', [opt('all', 'Every look'), opt('small', 'Banners only'), opt('off', 'None')], p.alertsShow, setP('alertsShow', true),
        p.alertsShow === 'small' ? 'Full-screen looks come up as a banner here, so they never cover the deck. Cards and banners stay as they are.'
          : p.alertsShow === 'off' ? 'No alerts and no alert sounds on this device. They still come up on the others, and a Recent Alerts key still lists them.'
            : 'Each alert in the look it was set to.')),
    block('Visualizer on this device', 'These only change this device, so a slow phone and a fast desktop can each run at their best.',
      seg('Frames per second', [opt('auto', 'Auto'), opt(60, '60'), opt(30, '30'), opt(20, '20'), opt(15, '15')], p.vizFps, setP('vizFps', true),
        'Auto starts at 30 and lowers the rate if this device starts dropping frames, then tries higher again when it runs smoothly.'),
      h('p.help.gap', {}, 'Asking for now: ', fpsNow, '. The server never sends more than its analysis rate (Plugins → Audio Visualizer), and nothing at all while this tab is hidden.'),
      seg('Quality', [opt('sharp', 'Sharp'), opt('balanced', 'Balanced'), opt('fast', 'Fast')], p.vizQuality, setP('vizQuality', true),
        'How many pixels the bars are drawn with. Fast draws about a quarter as many as Sharp on a phone screen.'),
      field({ key: 'vizSmooth', label: 'Smooth motion', type: 'toggle', help: 'Glide between frames on every screen refresh, so low frame rates still look fluid.' },
        p.vizSmooth, setP('vizSmooth'))),
    block('Idle screen on this device', 'A moving clock after a while without a touch. It helps against burn-in on a screen that’s always on. Touch it to get the deck back.',
      seg('Show after', [opt(0, 'Never'), opt(1, '1 min'), opt(5, '5 min'), opt(15, '15 min'), opt(30, '30 min')], p.idleAfter, setP('idleAfter', true)),
      seg('Style', styles('idle'), p.idleStyle, setP('idleStyle', true), styleNamed('idle', p.idleStyle)?.help),
      field({ key: 'idleInfo', label: 'Weather and now playing', type: 'toggle' }, p.idleInfo, setP('idleInfo')),
      h('div.fld', {}, btn('Preview', () => previewIdle(), { cls: 'sm' }))),
    block('Layouts on this device', null,
      field({ key: 'autoPages', label: 'Follow the app in use', type: 'toggle', help: 'Switch layouts by the rules in Plugins → Auto Layouts. Turn off for a device that should stay put.' }, p.autoPages, setP('autoPages'))),
    autostartBlock());

}

/** Profiler reports saved on the computer (the panel's Save and Record), from any device. */
function savedProfiles() {
  const box = h('div.prof-list', {}, h('p.help', {}, 'Loading…'));
  const load = async () => {
    let r;
    try { r = await api('GET', '/api/profiles'); } catch (err) { box.replaceChildren(h('p.help', {}, `Couldn't list them: ${err.message}`)); return; }
    const when = (t) => (t ? new Date(t).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '?');
    const mins = (a, b) => (a && b ? Math.max(1, Math.round((new Date(b) - new Date(a)) / 60000)) : 0);
    const view = async (id) => {
      try {
        const { profile } = await api('GET', `/api/profiles/${id}`);
        modal({ title: profile.kind === 'recording' ? 'Profiler recording' : 'Profiler snapshot', size: 'wide',
          body: h('pre.dbg-stats.prof-view', {}, profileText(profile)),
          actions: [{ label: 'Close', primary: true, run: (c) => c() }] });
      } catch (err) { toast(err.message, 'error'); }
    };
    const download = async (id) => {
      try {
        const { profile } = await api('GET', `/api/profiles/${id}`);
        const a = h('a', { href: URL.createObjectURL(new Blob([JSON.stringify(profile, null, 2)], { type: 'application/json' })), download: `phosphor-profile-${id}.json` });
        document.body.append(a); a.click(); a.remove();
      } catch (err) { toast(err.message, 'error'); }
    };
    const del = async (id) => {
      if (!await confirmDialog('Delete this profile?', 'It is removed from the host computer.')) return;
      try { await api('DELETE', `/api/profiles/${id}`); load(); } catch (err) { toast(err.message, 'error'); }
    };
    box.replaceChildren(
      r.profiles.length ? h('ul.prof-saved', {}, r.profiles.map((p) => h('li', {},
        h('span.prof-what', {}, h('b', {}, p.kind === 'recording' ? `Recording · ${mins(p.at, p.until)} min` : 'Snapshot'), ` ${p.device || ''} · ${when(p.at)}`,
          p.recording ? h('span.help', {}, ' (still recording, or stopped without saving)') : null),
        h('span.row', {}, btn('View', () => view(p.id), { cls: 'sm' }), btn('Download', () => download(p.id), { cls: 'sm' }), iconBtn('trash', 'Delete', () => del(p.id))))))
        : h('p.help', {}, 'None yet. In the profiler panel, Save keeps what it shows now, and Record keeps a sample every 5 seconds until you stop it.'),
      h('p.help', {}, 'Kept on the host computer in ', h('code', {}, r.folder), ' (the newest 50).'),
      h('div.row', {}, btn('Refresh', load, { cls: 'sm' })));
  };
  load();
  return h('div.fld', {}, h('span.lbl', {}, 'Saved profiles'), box);
}

function aboutView() {
  return h('div', {}, block(`Phosphor ${S.version}`, 'A Stream Deck-style macro pad for any browser.',
    h('ul.tips', {},
      h('li', {}, `${S.server.hostname} · ${S.server.platform} · port ${S.server.port}`),
      h('li', {}, `${S.plugins.filter((p) => p.status === 'active').length} plugins running, ${S.actions.length} actions`),
      h('li', {}, 'Deck: E edit · F full screen · D debug overlay · P profiler · F1–F9 or ←/→ layouts. Studio: arrows move, Delete, Ctrl+C / Ctrl+V / Ctrl+D, Ctrl+Z.')),
    h('div.fld', {}, btn('Open the welcome guide', () => { open?.close(); emit('welcome'); }, { ic: 'info', cls: 'sm' }))));
}

// Sample alerts for the previews, one for each kind that comes up (ids decide the heading and picture spot).
const SAMPLES = [
  ['timer', 'Timer done', { id: 'timer:preview', level: 'done', title: 'Tea', detail: 'Time is up', value: '00:00' }],
  ['sys', 'System warning', { id: 'sys:preview', level: 'warn', title: 'CPU temperature', detail: 'Above your limit of 95°', value: '97°' }],
  ['live', 'Twitch: channel live', { id: 'twitch:live:preview', level: 'done', title: 'StreamerName', detail: 'is live: Just Chatting · Late night hangout', value: 'LIVE', buttons: [{ label: 'Open' }] }],
  ['raid', 'Twitch: raid', { id: 'twitch:preview:raid', level: 'done', title: 'Raider', detail: 'is raiding with 42 viewers', value: '42', buttons: [{ label: 'Shout out' }, { label: 'Open' }] }],
  ['calendar', 'Calendar reminder', { id: 'calendar:preview', level: 'done', title: 'Team meeting', detail: 'Starts in 5 minutes', value: '10:30', buttons: [{ label: 'Join' }] }],
  ['phone', 'Phone call', { id: 'kdeconnect:call:preview', level: 'warn', title: 'Alex', detail: 'Calling on your phone', value: 'CALL' }],
  ['todo', 'To-do reminder', { id: 'todo:preview', level: 'done', title: 'Drink water', detail: '3 of 8 today', value: '3' }],
  ['news', 'News headline', { id: 'news:preview', level: 'done', title: 'A headline that is a fair bit longer than the others', detail: 'Example News', value: 'NEWS', buttons: [{ label: 'Open' }] }],
  ['headset', 'Headset battery', { id: 'arctis:preview', level: 'warn', title: 'Battery low', detail: 'Headset', value: '12%' }],
];

/** Previews for everything that can come up on the deck, shown on this device only (alerts can also
 *  go to every screen). Nothing here runs an action or changes a setting. */
function previewsBlock() {
  let look = 'look'; let kind = 'live';
  const sample = (style = look, k = kind) => ({ ...SAMPLES.find((x) => x[0] === k)[2], style });
  const sel = (options, value, onChange) => h('select.in', { onChange: (e) => onChange(e.target.value) }, options.map(([v, l]) => h('option', { value: v, selected: v === value }, l)));
  let cycling = 0;
  const cycle = () => {
    clearInterval(cycling);
    const all = alertStyles().filter((x) => x.value !== 'look');
    let i = 0;
    const next = () => {
      if (i >= all.length || !document.querySelector('.settings')) { clearInterval(cycling); return; }
      const { value: v, label } = all[i++];
      previewAlert(sample(v));
      toast(`${i} of ${all.length}: ${label}`, 'info', { timeout: 3200 });
    };
    next();
    cycling = setInterval(next, 4500);
  };
  const stopCycle = () => { clearInterval(cycling); document.querySelector('.al-preview button:last-child')?.click(); };
  const reason = { why: 'silent' };
  return block('Previews', 'See every screen the deck can show, on this device. Alerts close after 10 seconds or when dismissed; the rest close with a tap.',
    h('div.fld', {}, h('span.lbl', {}, 'Alerts'),
      h('div.row.wrap.dbg-pick', {}, sel(alertStyles().map((x) => [x.value, x.label]), look, (v) => { look = v; }), sel(SAMPLES.map(([v, l]) => [v, l]), kind, (v) => { kind = v; })),
      h('div.row.wrap', {},
        btn('Preview', () => previewAlert(sample()), { cls: 'sm', ic: 'eye' }),
        btn('Every screen', () => previewEverywhere(sample()), { cls: 'sm', ic: 'monitor' }),
        btn('Three at once', () => previewAlerts(['live', 'sys', 'timer'].map((k, i) => ({ ...sample(look, k), id: `${sample(look, k).id}:${i}` }))), { cls: 'sm', ic: 'layers' }),
        btn('Every look in turn', cycle, { cls: 'sm', ic: 'play' }),
        btn('Stop', stopCycle, { cls: 'sm', ic: 'stop' }),
        btn('Recent alerts', () => showRecent(), { cls: 'sm', ic: 'history' })),
      h('p.help', {}, 'Every look works for every kind of alert. Every screen shows it on all connected decks for 10 seconds.')),
    h('div.fld', {}, h('span.lbl', {}, 'Notifications'),
      h('div.row.wrap', {}, [['info', 'Info'], ['success', 'Done'], ['warn', 'Warning'], ['error', 'Error']].map(([lvl, l]) =>
        btn(l, () => toast(`${l}: this is how a ${l.toLowerCase()} notification looks`, lvl), { cls: 'sm' })))),
    h('div.fld', {}, h('span.lbl', {}, 'Boot screens'),
      h('div.row.wrap', {}, styles('bootStyle').map(({ value: v, label: l }) => btn(l, () => startBoot(document.body, { preview: true, style: v }), { cls: 'sm' }))),
      h('p.help', {}, 'These play even with the boot sequence off. Tap to skip.')),
    h('div.fld', {}, h('span.lbl', {}, 'Disconnected screens'),
      h('div.row.wrap.dbg-pick', {}, sel(WORDS, reason.why, (v) => { reason.why = v; })),
      h('div.row.wrap', {}, [['alert', 'Red alert'], ['caution', 'Caution bars'], ['terminate', 'Termination'], ['standby', 'Standby']].map(([v, l]) =>
        btn(l, () => previewOffline(reason.why, v), { cls: 'sm' })))),
    h('div.fld', {}, h('span.lbl', {}, 'Idle screens'),
      h('div.row.wrap', {}, styles('idle').map(({ value: v, label: l }) => btn(l, () => previewIdle(v), { cls: 'sm' })))));
}

/** Settings → Debugging: previews of every alert, notification, boot, disconnect and idle screen, the
 *  numbers this device measures, and the server log. */
function debugView(again) {
  const p = storedPrefs();
  const setP = (k, re) => (v) => { setDevicePref(k, v); if (re) again(); };
  // live numbers, refreshed while this pane is open
  const stats = h('pre.dbg-stats');
  const stop = watch();
  const paint = () => {
    if (!stats.isConnected) { stop(); clearInterval(timer); return; }
    stats.textContent = lines().join('\n');
  };
  const timer = setInterval(paint, 1000);
  requestAnimationFrame(paint);

  // server log
  const logBox = h('pre.dbg-log');
  let after = 0; let verbose = false;
  const verboseField = h('div');
  const showVerbose = () => verboseField.replaceChildren(field({ key: 'verbose', label: 'Verbose server log', type: 'toggle',
    help: 'Logs every key press with its timing, each device connecting, plugin details. Resets when Phosphor restarts (or start it with --debug).' },
  verbose, async (v) => { try { verbose = (await api('PUT', '/api/debug', { verbose: v })).verbose; } catch (err) { toast(err.message, 'error'); } }));
  const pull = async () => {
    if (!logBox.isConnected) { clearInterval(logTimer); return; }
    try {
      const r = await api('GET', `/api/debug/log?after=${after}`);
      if (r.verbose !== verbose || !verboseField.firstChild) { verbose = r.verbose; showVerbose(); }
      if (!r.lines.length) return;
      const atEnd = logBox.scrollTop + logBox.clientHeight >= logBox.scrollHeight - 8;
      after = r.lines.at(-1)[0];
      logBox.append(r.lines.map(([, l]) => `${l}\n`).join(''));
      while (logBox.childNodes.length > 60) logBox.firstChild.remove();
      if (atEnd) logBox.scrollTop = logBox.scrollHeight;
    } catch { /* offline: try again */ }
  };
  const logTimer = setInterval(pull, 1500);
  requestAnimationFrame(pull); // once the pane is on screen

  const copy = async (text, what) => {
    try { await navigator.clipboard.writeText(text); toast(`${what} copied`, 'success'); } catch {
      modal({ title: what, body: h('textarea.in.mono', { rows: 12, readonly: true }, text), actions: [{ label: 'Close', primary: true, run: (c) => c() }] });
    }
  };

  return h('div', {},
    previewsBlock(),
    block('Debugging', null,
      field({ key: 'debug', label: 'Debug overlay on the deck', type: 'toggle', help: 'Shows these numbers over the deck. Press D on a keyboard to toggle it.' },
        p.debug, setP('debug')),
      field({ key: 'profiler', label: 'Profiler', type: 'toggle', help: 'A panel showing what this device spends its time on: messages from the host computer, redrawing keys (by action), fitting text, visualizers, slow frames and running animations. Turn it on here on the iPad, use the deck for a while, then Copy. Press P on a keyboard to toggle it.' },
        p.profiler, setP('profiler')),
      savedProfiles(),
      stats,
      h('ul.tips.dbg-legend', {},
        h('li', {}, 'rtt: time for a message to reach the host computer and come back. p95: 95% of round trips were faster. jitter: how much it varies.'),
        h('li', {}, 'press round trip: tap → action finished → the key flashes. "action" is the part spent running it on the host computer.'),
        h('li', {}, 'skipped: visualizer frames the server didn’t send because this device asked for fewer, or was still busy with the last one.')),
      h('div.row.wrap', {}, btn('Copy diagnostics', () => copy(JSON.stringify({ ...report(), version: S.version, at: new Date().toISOString() }, null, 2), 'Diagnostics'), { ic: 'clipboard' }))),
    lightsDebug(),
    block('Server log', 'The latest lines from the host computer.',
      verboseField, logBox,
      h('div.row.wrap', {}, btn('Copy log', () => copy(logBox.textContent, 'Log'), { ic: 'clipboard' }))));
}

const soundsView = () => h('div', {}, block('Your sounds', 'Sounds you uploaded, for alarms, timers, Twitch alerts and the soundboard. MP3, OGG, WAV, FLAC or M4A, up to 10 MB each.', soundsPage()));

const VIEWS = { look: lookView, tabs: tabsView, plugins: pluginsView, sounds: soundsView, device: deviceView, debug: debugView, connect: connectView, security: securityView, backup: backupView, about: aboutView };
