// Key icon picker: built-in glyphs and emoji, plus imported icon packs
// (Stream Deck .streamDeckIconPack files, zips of images, or loose images).
import { api } from './api.js';
import { h, btn, iconBtn, toast, modal, confirmDialog, promptDialog, segmented } from './ui.js';
import { svg, PICKER } from './icons.js';

const EMOJI = '🎮 🎧 🎤 🎬 📷 💬 🔔 ⭐ ❤️ 🔥 ⚡ 💡 🚀 🎯 ✅ ❌ ☕ 🍕 🌙 ☀️ 🐱 🐶 👋 👍 😀 😂 😎 🤖 🎉 💰 📈 🧠 🛠️ 🗂️ 📌 🔒'.split(' ');
const PAGE = 300; // icons drawn at a time ("Show more" for the rest)
const ZIP = /\.(zip|streamdeckiconpack)$/i;
const IMAGE = /\.(png|jpe?g|gif|webp|svg)$/i;

let tab = 'glyphs';        // remembered while the page is open
let packFilter = '';       // '' = all packs
const details = new Map(); // pack id → {…, icons}

async function loadPacks() {
  return (await api('GET', '/api/iconpacks')).packs;
}
async function packIcons(id) {
  if (!details.has(id)) details.set(id, await api('GET', `/api/iconpacks/${encodeURIComponent(id)}`));
  return details.get(id);
}

/** Imports files: zips / icon packs become packs; loose images go into one new pack. Returns the last pack id. */
export async function importFiles(files, report = () => {}) {
  files = [...files];
  const zips = files.filter((f) => ZIP.test(f.name));
  const images = files.filter((f) => IMAGE.test(f.name));
  const skipped = files.length - zips.length - images.length;
  let last = null;
  for (const [i, f] of zips.entries()) {
    report(`Importing ${f.name}${zips.length > 1 ? ` (${i + 1}/${zips.length})` : ''}…`);
    const { pack } = await api('POST', `/api/iconpacks?name=${encodeURIComponent(f.name)}`, f, { raw: true, type: 'application/zip' });
    toast(`Imported “${pack.name}”: ${pack.count} icons`, 'success');
    details.delete(pack.id);
    last = pack.id;
  }
  if (images.length) {
    const name = await promptDialog('Name for these icons', { label: 'Pack name', value: 'My icons', ok: 'Import' });
    if (name !== null) {
      const { pack } = await api('POST', '/api/iconpacks', { name });
      let n = 0;
      for (const f of images) {
        report(`Adding images… ${++n}/${images.length}`);
        try { await api('POST', `/api/iconpacks/${encodeURIComponent(pack.id)}/icons?name=${encodeURIComponent(f.name)}`, f, { raw: true }); }
        catch (e) { toast(e.message, 'error'); }
      }
      toast(`Added ${images.length} icons to “${pack.name}”`, 'success');
      last = pack.id;
    }
  }
  if (skipped) toast(`${skipped} file(s) skipped: use .streamDeckIconPack, .zip or images`, 'warn');
  report('');
  return last;
}

function chooseFiles() {
  return new Promise((resolve) => {
    const input = h('input', { type: 'file', multiple: true, accept: '.streamDeckIconPack,.zip,application/zip,image/png,image/jpeg,image/gif,image/webp,image/svg+xml', style: { display: 'none' } });
    input.addEventListener('change', () => { resolve([...input.files]); input.remove(); });
    document.body.append(input);
    input.click();
  });
}

export function iconPicker(onPick) {
  let m;
  const pick = (v) => { onPick(v); m.close(); };
  const body = h('div.picker');
  const glyphView = () => h('div', {},
    h('h4.mono', {}, 'Glyphs'),
    h('div.glyphs', {}, PICKER.map((n) => h('button', { type: 'button', title: n, onClick: () => pick(`i:${n}`), html: svg(n, 22) }))),
    h('h4.mono', {}, 'Emoji'),
    h('div.glyphs.emoji', {}, EMOJI.map((e) => h('button', { type: 'button', onClick: () => pick(e) }, e))),
    h('div.row', {}, h('input.in', { placeholder: 'Or type any emoji or short text', maxlength: 6, onKeydown: (e) => { if (e.key === 'Enter' && e.target.value.trim()) pick(e.target.value.trim()); } })));

  const packsPane = h('div.packs');
  const tabs = h('div.picker-tabs');
  const show = () => {
    tabs.replaceChildren(segmented([{ value: 'glyphs', label: 'Glyphs & emoji', icon: 'grid' }, { value: 'packs', label: 'Icon packs', icon: 'image' }], tab,
      (v) => { tab = v; show(); }));
    body.replaceChildren(tabs, tab === 'glyphs' ? glyphView() : packsPane);
    if (tab === 'packs') renderPacks();
  };

  const status = h('span.pk-status.mono.dim');
  const busy = (text) => { status.textContent = text; };
  const doImport = async (files) => {
    if (!files.length) return;
    try {
      const id = await importFiles(files, busy);
      if (id) { packFilter = id; tab = 'packs'; show(); }
    } catch (e) { busy(''); toast(e.message, 'error'); }
  };
  const fromLink = async () => {
    const url = await promptDialog('Import from a link', { label: 'Link to a .streamDeckIconPack or .zip', value: '', ok: 'Import' });
    if (!url) return;
    busy('Downloading…');
    try {
      const { pack } = await api('POST', '/api/iconpacks', { url: url.trim() });
      toast(`Imported “${pack.name}”: ${pack.count} icons`, 'success');
      details.delete(pack.id);
      packFilter = pack.id;
      busy('');
      renderPacks();
    } catch (e) { busy(''); toast(e.message, 'error'); }
  };

  let query = '';
  let shown = PAGE;
  async function renderPacks() {
    let packs;
    try { packs = await loadPacks(); } catch (e) { packsPane.replaceChildren(h('p.warn', {}, e.message)); return; }
    if (packFilter && !packs.some((p) => p.id === packFilter)) packFilter = '';
    const importBar = h('div.row.pk-import', {},
      btn('Import pack or images', async () => doImport(await chooseFiles()), { ic: 'upload', cls: 'sm primary' }),
      btn('From link', fromLink, { ic: 'link', cls: 'sm' }), status);
    if (!packs.length) {
      packsPane.replaceChildren(importBar, h('div.pk-empty', {},
        h('p', {}, 'No icon packs yet. Import:'),
        h('ul', {},
          h('li', {}, h('b', {}, 'Stream Deck icon packs'), ' (', h('code', {}, '.streamDeckIconPack'), ' files, from the Elgato Marketplace or anywhere else)'),
          h('li', {}, 'any ', h('b', {}, '.zip of images'), ' (folders become search tags)'),
          h('li', {}, 'or ', h('b', {}, 'a bunch of images'), ' (PNG, JPEG, GIF, WebP, SVG)')),
        h('p.help', {}, 'You can also drop files on this window.')));
      return;
    }
    const pack = packs.find((p) => p.id === packFilter);
    const grid = h('div.pk-grid');
    const more = h('div.pk-more');
    const count = h('span.mono.dim.pk-count');
    const search = h('input.in.pk-search', { type: 'search', placeholder: 'Search icons', value: query,
      onInput: (e) => { query = e.target.value; shown = PAGE; draw(); } });
    const select = h('select.in.pk-select', { value: packFilter, onChange: (e) => { packFilter = e.target.value; shown = PAGE; renderPacks(); } },
      h('option', { value: '' }, `All packs (${packs.reduce((n, p) => n + p.count, 0)})`),
      packs.map((p) => h('option', { value: p.id }, `${p.name} (${p.count})`)));
    const tools = pack ? h('div.row.pk-tools', {},
      iconBtn('edit', 'Rename pack', async () => {
        const name = await promptDialog('Rename icon pack', { label: 'Name', value: pack.name });
        if (!name) return;
        await api('PUT', `/api/iconpacks/${encodeURIComponent(pack.id)}`, { name }).catch((e) => toast(e.message, 'error'));
        details.delete(pack.id);
        renderPacks();
      }),
      iconBtn('trash', 'Delete pack', async () => {
        if (!await confirmDialog(`Delete “${pack.name}”?`, `Its ${pack.count} icons are removed. Keys using them will show no picture.`)) return;
        await api('DELETE', `/api/iconpacks/${encodeURIComponent(pack.id)}`).catch((e) => toast(e.message, 'error'));
        details.delete(pack.id);
        packFilter = '';
        renderPacks();
      })) : null;
    const about = pack && (pack.author || pack.version || pack.description)
      ? h('p.help.pk-about', {}, [pack.author && `by ${pack.author}`, pack.version && `v${pack.version}`, pack.description].filter(Boolean).join(' · ')) : null;
    packsPane.replaceChildren(importBar, h('div.row.pk-bar', {}, select, search, tools), about, count, grid, more);

    let all = [];
    try {
      const list = await Promise.all((pack ? [pack] : packs).map((p) => packIcons(p.id)));
      all = list.flatMap((p) => p.icons.map((i) => ({ ...i, pack: p.name })));
    } catch (e) { grid.replaceChildren(h('p.warn', {}, e.message)); return; }

    function draw() {
      const words = query.toLowerCase().split(/\s+/).filter(Boolean);
      const hits = words.length ? all.filter((i) => {
        const hay = `${i.name} ${(i.tags || []).join(' ')} ${i.pack}`.toLowerCase();
        return words.every((w) => hay.includes(w));
      }) : all;
      count.textContent = `${hits.length} icon${hits.length === 1 ? '' : 's'}`;
      grid.replaceChildren(...hits.slice(0, shown).map((i) => h('button', { type: 'button', title: `${i.name}${i.tags?.length ? ` · ${i.tags.join(', ')}` : ''}`, onClick: () => pick(i.url) },
        h('img', { src: i.url, alt: i.name, loading: 'lazy', decoding: 'async', draggable: 'false' }))));
      more.replaceChildren(hits.length > shown ? btn(`Show more (${hits.length - shown} left)`, () => { shown += PAGE * 2; draw(); }, { cls: 'sm' }) : '');
      if (!hits.length) grid.replaceChildren(h('p.dim', {}, 'No icons match.'));
    }
    draw();
  }

  m = modal({ title: 'Key icon', size: 'wide', cls: 'icon-picker', body });
  // drop packs or images anywhere on the window
  const dlg = m.root.querySelector('.dialog');
  dlg.addEventListener('dragover', (e) => { if ([...e.dataTransfer.types].includes('Files')) { e.preventDefault(); dlg.classList.add('drop'); } });
  dlg.addEventListener('dragleave', (e) => { if (e.target === dlg) dlg.classList.remove('drop'); });
  dlg.addEventListener('drop', (e) => { e.preventDefault(); dlg.classList.remove('drop'); tab = 'packs'; show(); doImport([...e.dataTransfer.files]); });
  show();
}
