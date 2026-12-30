// Phosphor web app entry: login, live deck, realtime updates.
import { viewTheme } from './looks.js';
import { S, on, emit, setCatalog, page, keyById, saveNow } from './store.js';

// the version of the web files this page was loaded with (the start page says)
S.build = document.querySelector('meta[name="phosphor-build"]')?.content || null;
import { tabList, layoutOf } from './tabs.js';
import { createLayoutBar, tabOrder } from './layoutbar.js';
import { api, Socket } from './api.js';
import { h, iconBtn, toast, modal, promptDialog, crtGlass } from './ui.js';
import { icon } from './icons.js';
import { createDeck, livePointer, liveWheel, reloadPage } from './deck.js';
import { reportProblem } from './api.js';
// script errors on this device go to the server log, where they can be read from the computer
window.addEventListener('error', (e) => reportProblem(`${e.message} (${(e.filename || '').split('/').pop()}:${e.lineno})`));
window.addEventListener('unhandledrejection', (e) => reportProblem(`unhandled: ${e.reason?.message || e.reason}`));
import { startBoot } from './boot.js';
import { tickMedia } from './keys.js';
import { vizFrame } from './viz.js';
import * as perf from './perf.js';
import { prof, time } from './profiler.js';
import { devicePrefs, setDevicePref, onDevicePref, charging, saving } from './prefs.js';
import { mountStudio, unmountStudio, studioActive, studioUpdateKey, studioKey, studioGo, studioSelect, renderAll as redrawStudio } from './studio.js';
import { openSettings } from './settings.js';
import { offerWelcome, openWelcome } from './welcome.js';
import { statusLine, notePress, noteFeedback } from './statusline.js';
import { linkDown, linkUp, noteBye } from './offline.js';
import { setAlerts, showRecent } from './alerts.js';
import { openLyrics } from './lyrics.js';
import { buzz } from './vibrate.js';
import { openAlarm, openTimer } from './alarm.js';
import { startIdle, vizKey } from './idle.js';
import { onPacks, setPacks } from './packs.js';
import './kit.js';
import { applyTheme, syncView, onThemeApplied } from './theme.js';
import { attachEffects, onArtTint, updateAmbient, syncBackground, syncBeat, onBeat, beatShown, hasAmbient, BEAT } from './effects.js';

const app = document.getElementById('app');
let socket = null;
let live = null; // { root, bar, deck }
let wasOffline = false;

// ───────────────────────── boot ─────────────────────────

// Keys are sized with container query units and coloured with color-mix(): browsers older than
// iOS 16.2 / Chrome 111 / Firefox 113 draw them wrongly (e.g. visualizer bars invisible). Say so.
let warnedOld = false;
function checkBrowser() {
  if (warnedOld || !window.CSS?.supports) return;
  const ok = CSS.supports('container-type', 'size') && CSS.supports('color', 'color-mix(in srgb, red, blue)');
  if (!ok) {
    warnedOld = true;
    toast('This browser is too old to show Phosphor properly. Update it (iOS 16.2+, Chrome 111+, Firefox 113+).', 'warn', { timeout: 15000 });
  }
}

async function boot() {
  checkBrowser();
  try {
    const data = await api('GET', '/api/bootstrap');
    // the theme packs first, so the deck starts in its look; one that's stuck doesn't hold it up for long
    await Promise.race([setPacks(data.themepacks), new Promise((ok) => { setTimeout(ok, 4000); })]);
    load(data);
  } catch (err) {
    if (err.status === 401) showLogin();
    else {
      // The computer isn't answering (off, or still starting): keep trying by ourselves.
      showError(err.status ? err.message : 'Waiting for the host computer. This connects by itself once it’s up.');
      if (!err.status) { clearTimeout(retryBoot); retryBoot = setTimeout(() => { if (!S.deck) boot(); }, 3000); }
    }
  }
}
let retryBoot = 0;

function load(data) {
  Object.assign(S, { version: data.version, deck: data.deck, plugins: data.plugins, states: data.states || {}, server: data.server, security: data.security });
  setCatalog(data.actions);
  let saved = null;
  try { saved = localStorage.getItem('phosphor.page'); } catch { /* private mode */ }
  if (!S.pageId || !S.deck.pages[S.pageId]) S.pageId = S.deck.pages[saved] ? saved : S.deck.home;
  applyTheme();
  if (S.mode === 'studio') enterStudio(); else if (!reopenEditor()) showDeck();
  if (!socket) { socket = new Socket({ onMessage, onStatus, onBinary, onSend: (msg) => { perf.sent(msg); if (msg.t === 'press' && msg.kind !== 'up') notePress(msg.id, msg.kind); } }); perf.attachSocket(socket); socket.connect(); }
  if (S.mode === 'deck') offerWelcome(data.welcome);
}

function showError(msg) {
  app.replaceChildren(h('div.center', {}, h('div.mark', { html: logo(40) }), h('h1', {}, 'Can’t reach Phosphor'), h('p.dim', {}, msg),
    h('button.btn.primary', { type: 'button', onClick: boot }, 'Try again')));
}

// A tiny CRT with a prompt cursor.
const logo = (s = 20) => `<svg viewBox="0 0 24 24" width="${s}" height="${s}" fill="none" stroke="currentColor" stroke-width="2"><rect x="2.5" y="3.5" width="19" height="14" rx="1"/><path d="M8 21h8M12 17.5V21"/><path d="M6.5 8l3 2.5-3 2.5" stroke-linecap="square"/><path d="M11.5 13.5h5" stroke-width="2.4"/></svg>`;

function showLogin(note = '') {
  socket?.close(); socket = null;
  let pin = '';
  const dots = h('div.pin-dots');
  const err = h('p.pin-err', {}, note);
  const paint = () => dots.replaceChildren(...Array.from({ length: Math.max(6, pin.length) }, (_, i) => h(`i${i < pin.length ? '.on' : ''}`)));
  const submit = async () => {
    try { await api('POST', '/api/login', { pin }); document.removeEventListener('keydown', onKey); boot(); } catch (e) {
      pin = ''; paint(); err.textContent = e.message; card.classList.remove('shake'); void card.offsetWidth; card.classList.add('shake');
    }
  };
  const press = (k) => { err.textContent = ''; if (k === 'del') pin = pin.slice(0, -1); else if (k === 'ok') { submit(); return; } else if (pin.length < 12) pin += k; paint(); };
  const onKey = (e) => { if (/^\d$/.test(e.key)) press(e.key); else if (e.key === 'Backspace') press('del'); else if (e.key === 'Enter') press('ok'); };
  document.addEventListener('keydown', onKey);
  // where to find it: with Phosphor running in the background, no terminal shows it
  const where = h('p.help', { style: { marginTop: '14px' } });
  if (['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) where.append('To see it, run ', h('code', {}, './run.sh --pin'), ' in Phosphor’s folder (or ', h('code', {}, './target/release/phosphor --pin'), ' if you built it yourself).');
  else api('GET', '/api/status').then((s) => where.append('To see it there, open ', h('code', {}, `http://localhost:${s.port}`), ' and go to Settings → Connect.')).catch(() => {});
  const card = h('div.pin-card', {},
    h('div.mark', { html: logo(36) }), h('h1', {}, 'Phosphor'), h('p.dim', {}, 'Enter the PIN from the host computer.'),
    dots, err,
    h('div.pin-pad', {}, ['1', '2', '3', '4', '5', '6', '7', '8', '9', 'del', '0', 'ok'].map((k) => h(`button.pk${k === 'ok' ? '.ok' : ''}`, {
      type: 'button', onClick: () => press(k), 'aria-label': k === 'del' ? 'Delete' : k === 'ok' ? 'Unlock' : k,
    }, k === 'del' ? icon('chevron-left', 22) : k === 'ok' ? icon('check', 22) : k))), where);
  paint();
  app.replaceChildren(h('div.center', {}, card));
}

// the night hours start or end while nobody touches anything
setInterval(() => { if (syncView() && live) renderLive(); }, 30000);
onThemeApplied(() => { if (live) sendView(); });
// theme packs came or went: put the look on again with the styles there are now
onPacks(() => { if (!S.deck) return; applyTheme(); if (live) renderLive(); else if (studioActive()) redrawStudio();
  document.dispatchEvent(new CustomEvent('phosphor:themepacks')); });
onArtTint(() => { applyTheme(); if (live) renderLive(); });

/** The startup sequence, once per page load. It also plays after a long outage, such as the computer restarting. */
let booted = false;
const LONG_AWAY = 30000;


// ───────────────────────── live deck ─────────────────────────

function showDeck() {
  S.mode = 'deck';
  const deck = createDeck({ onPointerDown: (e, k, cell, el) => livePointer(socket, buzz)(e, k, cell, el) });
  liveWheel(deck.grid, () => socket);
  // the tabs keep their element, so the strip stays where it was; what's around them is redrawn
  const tabs = createLayoutBar((pid) => { if (pid !== S.pageId) { navigate(pid); buzz('tap'); } });
  const brand = h('div.lb-side'); const tools = h('div.lb-side');
  const bar = h('header.live-bar', {}, brand, tabs.nav, h('div.grow'), tools);
  const peek = h('button.peek', { type: 'button', 'aria-label': 'Show menu', onClick: () => root.classList.toggle('bar-open') });
  const conn = h('div.conn', { role: 'status' }, h('i.spin'), h('span.conn-t', {}, 'Reconnecting…'));
  const status = h('div.live-status-slot');
  const root = h('div.live', {}, h('div.bgfx', { 'aria-hidden': 'true' }), bar, deck.root, status, peek, conn, h('div.nightfx', { 'aria-hidden': 'true' }), crtGlass());
  live = { root, brand, tabs, tools, deck, status };
  attachEffects(root);
  app.replaceChildren(root);
  renderLive();
  updateAmbient();
  syncBackground();
  if (!booted) { booted = true; startBoot(root); }
  perf.setOverlayHost(root);
  if (wasOffline && !S.connected) linkDown(root, socket); // back from the editor while still disconnected
}

function renderLive() {
  if (!live) return;
  syncView();
  const p = page();
  const t = viewTheme();
  live.root.classList.toggle('no-bar', !t.showBar);
  live.root.classList.toggle('offline', !S.connected && !!socket);
  const crumbs = [];
  for (let cur = p; cur; cur = cur.parent ? S.deck.pages[cur.parent] : null) crumbs.unshift(cur);
  // with tabs the open layout is marked there, and leaving its name out here keeps them from shifting
  const tabbed = live.tabs.render();
  live.brand.replaceChildren(
    h('button.lb-brand', { type: 'button', title: 'All pages (M)', 'aria-label': 'All pages', onClick: pageMenu }, h('span.logo', { html: logo(16) }),
      tabbed ? null : h('span.lb-crumbs', {}, h('span.dim', {}, '~'), crumbs.map((c) => [h('span.sep', {}, '/'), h('span', {}, c.name)])), icon('chevron-down', 14)));
  live.tools.replaceChildren(
    p.parent && S.deck.pages[p.parent] ? h('button.lb-up', { type: 'button', title: `Back to ${S.deck.pages[p.parent].name}`, 'aria-label': `Back to ${S.deck.pages[p.parent].name}`, onClick: goUp },
      icon('chevron-left', 16), h('span', {}, p.name)) : '',
    iconBtn('edit', 'Edit (E)', () => enterStudio()),
    iconBtn(document.fullscreenElement ? 'shrink' : 'expand', 'Full screen (F)', fullscreen),
    iconBtn('settings', 'Settings', () => openSettings()));
  live.status.replaceChildren(t.showBar && t.statusLine !== false ? statusLine() : '');
  live.deck.render();
  sendView();
  syncMediaTick();
}

/** Tell the computer which keys are on screen, so it holds back updates for the others
 *  (what's playing still comes from every key). The editor shows any key, so it takes them all. */
let viewSent = null;
function sendView(force = false) {
  if (!socket || !S.connected) { viewSent = null; return; }
  let keys = null; let viz = true;
  if (live) {
    const idle = document.documentElement.dataset.idle;
    // behind the idle screen only its visualizer is on screen; the rest catch up on waking
    const shown = idle ? [] : page()?.keys || [];
    const ids = new Set(shown.map((k) => k.id));
    viz = shown.some((k) => k.action?.startsWith('visualizer.'));
    if (idle === 'viz') { const k = vizKey(); if (k) { ids.add(k.id); viz = true; } }
    if (beatShown() && !idle) { ids.add(BEAT); viz = true; }
    keys = [...ids].sort();
  }
  const text = JSON.stringify([keys, viz]);
  if (!force && text === viewSent) return;
  viewSent = text;
  socket.send({ t: 'view', keys, viz });
}
document.addEventListener('phosphor:idle', () => sendView());

/** Every page: the layouts in the order of their tabs, under their folders, with their own pages below them. */
function pageMenu() {
  if (live.root.querySelector('.menu')) { closeMenu(); return; }
  const d = S.deck;
  const row = (p, depth) => h(`button${p.id === S.pageId ? '.on' : ''}`, { type: 'button', style: { paddingLeft: `${12 + depth * 18}px` }, onClick: () => { closeMenu(); navigate(p.id); } },
    icon(p.id === d.home ? 'home' : p.parent ? 'corner' : 'grid', 14), h('span', {}, p.name));
  const withPages = (id, depth) => [row(d.pages[id], depth), ...Object.values(d.pages).filter((q) => q.parent === id).flatMap((q) => withPages(q.id, depth + 1))];
  const menu = h('div.menu', {}, tabList(d).map((e) => (!e.folder ? withPages(e, 0)
    : e.pages.length ? [h('div.menu-head', {}, icon('folder', 13), e.name), e.pages.map((id) => withPages(id, 1))] : null)));
  live.root.append(h('div.menu-scrim', { onPointerdown: closeMenu }), menu);
  menu.querySelector('.on')?.scrollIntoView({ block: 'nearest' });
}
const closeMenu = () => live?.root.querySelectorAll('.menu, .menu-scrim').forEach((e) => e.remove());

/** From a layout's own page to the one it belongs to. */
function goUp() {
  const up = page().parent;
  if (S.history.at(-1) === up) back(); else navigate(up, false);
}

function navigate(id, push = true) {
  if (!S.deck.pages[id] || id === S.pageId) return;
  if (push) { S.history.push(S.pageId); if (S.history.length > 50) S.history.shift(); }
  S.pageId = id;
  try { localStorage.setItem('phosphor.page', id); } catch { /* ignore */ }
  if (live) { renderLive(); live.deck.grid.classList.remove('flip'); void live.deck.grid.offsetWidth; live.deck.grid.classList.add('flip'); }
}

/** The app in front changed (Auto Layouts): open its layout, or with null go back to where we were. */
let autoFrom = null; // the page open before the deck switched by itself
let autoAt = null;   // the page it switched to
function autoPage(id) {
  if (!devicePrefs().autoPages || !live) return;
  if (id) {
    if (!S.deck.pages[id]) return;
    if (!autoAt) autoFrom = S.pageId;
    autoAt = id;
    navigate(id);
    return;
  }
  // only go back if the deck is still on that layout: otherwise someone chose another page meanwhile
  if (autoAt && layoutOf(S.deck, S.pageId) === layoutOf(S.deck, autoAt) && autoFrom) navigate(autoFrom);
  autoAt = null; autoFrom = null;
}

function back() {
  let prev = S.history.pop();
  while (prev && !S.deck.pages[prev]) prev = S.history.pop();
  navigate(prev || page().parent || S.deck.home, false);
}

/** Reloads into the computer's newer web files (after an update or a restart): a hard refresh. The
 *  offline copy goes first, so the reload can't bring back the old files; the editor (and the key
 *  open in it) comes back after the reload. */
async function loadNewVersion(build) {
  let tried = null;
  try { tried = sessionStorage.getItem('phosphor.reloadedFor'); } catch { /* private mode */ }
  if (tried === build) { // reloaded for this already and still old: don't loop
    if (!build.startsWith('run:')) {
      toast('Phosphor was updated, but this page is still the old version. Close it and open it again.', 'warn', { timeout: 15000 });
      S.build = build;
    }
    return;
  }
  try {
    sessionStorage.setItem('phosphor.reloadedFor', build);
    if (S.mode === 'studio') sessionStorage.setItem('phosphor.reopen', JSON.stringify({ page: S.pageId, key: S.selected }));
  } catch { /* private mode */ }
  if (S.mode === 'studio') await saveNow().catch(() => {});
  try { await caches?.delete('phosphor-shell-1'); } catch { /* not a secure page: no offline copy */ }
  location.reload();
}

/** A plugin asks the person who pressed a key to choose (e.g. a prediction's winner): the choice goes
 *  to the plugin's route as `value`, with the rest of `query`. */
function pick(m) {
  modal({ title: m.title || 'Choose', body: (close) => h('div', {},
    m.help ? h('p.help', {}, m.help) : null,
    h('div.pick-list', {}, (m.options || []).map((o) => h(`button${o.danger ? '.danger' : ''}`, { type: 'button', onClick: async () => {
      close();
      // a link to open right here (straight from the tap, so it isn't blocked as a pop-up)
      if (o.href) { if (!window.open(o.href, '_blank', 'noopener')) toast(h('a', { href: o.href, target: '_blank', rel: 'noopener' }, `Open ${o.href}`), 'info', { timeout: 8000 }); return; }
      // some choices need words first (add an item, reply to a message)
      let text = null;
      if (o.ask) {
        text = await promptDialog(o.ask, { ok: o.ok || 'OK' });
        if (!text) { if (m.keep) pick(m); return; }
      }
      try {
        const r = await api('GET', `${m.route}?${new URLSearchParams({ ...(m.query || {}), value: o.value, ...(text != null ? { text } : {}) })}`);
        if (r?.message) toast(r.message, r.ok === false ? 'error' : 'success');
        // the answer can be the next chooser (the list again, ticked; a message's own choices)
        if (r?.pick) pick(r.pick);
      } catch (err) { toast(err.message, 'error'); }
    } }, h('b', {}, o.label), o.note ? h('small', {}, o.note) : null)))) });
}

/** After an update's reload: back into the editor, where it was. */
function reopenEditor() {
  let r = null;
  try { r = JSON.parse(sessionStorage.getItem('phosphor.reopen') || 'null'); sessionStorage.removeItem('phosphor.reopen'); } catch { /* ignore */ }
  if (!r) return false;
  if (r.page && S.deck.pages[r.page]) S.pageId = r.page;
  enterStudio();
  if (r.key) studioSelect(r.key);
  return true;
}

function enterStudio() {
  live = null;
  attachEffects(null);
  sendView();
  perf.setOverlayHost(null);
  mountStudio(app, { onExit: () => { unmountStudio(); showDeck(); } });
}

function fullscreen() {
  if (document.fullscreenElement) document.exitFullscreen?.();
  else document.documentElement.requestFullscreen?.().catch(() => toast('Full screen isn’t available here. Try “Add to Home Screen”.', 'warn'));
}
document.addEventListener('fullscreenchange', () => renderLive());

// ───────────────────────── realtime ─────────────────────────

function flash(id, ok) {
  const el = document.querySelector(`.grid .key[data-id="${CSS.escape(id)}"]`);
  if (!el) return;
  el.classList.remove('ok', 'bad'); void el.offsetWidth; el.classList.add(ok ? 'ok' : 'bad');
  setTimeout(() => el.classList.remove('ok', 'bad'), 600);
  if (!ok) buzz('fail');
}

/** Messages from the computer, timed by type while the profiler is on. */
function onMessage(m) {
  if (!prof.on || m.t === 'batch') return handleMessage(m);
  return time(`msg ${m.t}`, () => handleMessage(m));
}

function handleMessage(m) {
  switch (m.t) {
    case 'hello':
      // Phosphor was updated while this page stayed open (e.g. a home-screen app), or this page came
      // from the offline copy and is older than the computer's: load the new version.
      if (m.build && S.build && m.build !== S.build) { loadNewVersion(m.build); return; }
      // Phosphor restarted since this page connected: load the page fresh, in case anything changed.
      if (m.run && S.run && m.run !== S.run) { loadNewVersion(`run:${m.run}`); return; }
      S.build = S.build || m.build;
      S.run = S.run || m.run;
      S.clientId = m.clientId; S.clockSkew = (m.now || Date.now()) - Date.now();
      break;
    case 'deck':
      if (m.from && m.from === S.clientId) return;
      S.deck = m.deck;
      if (!S.deck.pages[S.pageId]) S.pageId = S.deck.home;
      if (S.selected && !keyById(S.selected)) S.selected = null;
      applyTheme();
      emit('deck', { quiet: false });
      break;
    case 'batch': for (const x of m.m || []) onMessage(x); break;
    case 'state':
      perf.countState();
      // the same look again (e.g. sent again after a reconnect): nothing to redraw
      if (S.states[m.id] && JSON.stringify(S.states[m.id]) === JSON.stringify(m.state)) break;
      { const had = !!S.states[m.id]?.media; if (Object.keys(m.state || {}).length) S.states[m.id] = m.state; else delete S.states[m.id]; if (had || m.state?.media) syncMediaTick(); }
      if (live) { live.deck.update(m.id); if (m.state?.media || hasAmbient()) updateAmbient(); } else studioUpdateKey(m.id);
      break;
    case 'themepacks': setPacks(m.themepacks); break;
    case 'plugins':
      S.plugins = m.plugins; setCatalog(m.actions);
      document.dispatchEvent(new CustomEvent('phosphor:plugins'));
      emit('deck', { quiet: false });
      break;
    case 'toast': toast(m.message, m.level); break;
    case 'navigate': if (live) { if (m.back) back(); else navigate(m.page); } break;
    case 'recent-alerts': showRecent(); break;
    case 'reload': reloadPage(); break;
    case 'pick': pick(m); break;
    case 'bye': noteBye(m, live?.root, socket); break;
    case 'auto-page': autoPage(m.page); break;
    case 'alerts': setAlerts(m.alerts); break;
    case 'lyrics': if (live) openLyrics(m.id); break;
    case 'alarm': if (live) openAlarm(m); break;
    case 'timer': if (live) openTimer(m); break;
    case 'open-url': if (!window.open(m.url, '_blank', 'noopener')) toast(h('a', { href: m.url, target: '_blank', rel: 'noopener' }, `Open ${m.url}`), 'info', { timeout: 8000 }); break;
    case 'feedback': perf.feedback(m); flash(m.id, m.ok); noteFeedback(m); break;
    case 'pong': perf.pong(m); break;
    case 'security-changed': api('GET', '/api/status').then((s) => { if (!s.authed) showLogin('The PIN changed. Enter the new one.'); }).catch(() => {}); break;
    default: break;
  }
}

/** Binary messages: visualizer frames [1, flags, id length, id…, n, levels×n, peaks×n?]. */
const utf8 = new TextDecoder();
function onBinary(buf) {
  if (prof.on) { time('viz frames in', () => readFrame(buf)); return; }
  readFrame(buf);
}
function readFrame(buf) {
  const u = new Uint8Array(buf);
  if (u[0] !== 1 || u.length < 4) return;
  const idLen = u[2];
  const id = utf8.decode(u.subarray(3, 3 + idLen));
  const n = u[3 + idLen];
  const at = 4 + idLen;
  if (id === BEAT) { onBeat(u.subarray(at, at + n)); return; }
  vizFrame(id, u.subarray(at, at + n), u[1] & 1 ? u.subarray(at + n, at + 2 * n) : null);
}

async function onStatus(up) {
  S.connected = up;
  let away = 0;
  if (up) { perf.connected(); sendView(true); away = linkUp(); } else { linkDown(live?.root, socket); setAlerts([]); }
  if (up) api('GET', '/api/alerts').then((r) => setAlerts(r.alerts)).catch(() => {});
  live?.root.classList.toggle('offline', !up);
  const link = live?.status.querySelector('.st-link');
  if (link) link.textContent = up ? 'ONLINE' : 'OFFLINE';
  if (!up) {
    wasOffline = true;
    try { const s = await api('GET', '/api/status'); if (!s.authed) showLogin(); } catch { /* server down */ }
    return;
  }
  if (wasOffline) {
    wasOffline = false;
    try {
      const d = await api('GET', '/api/bootstrap');
      if (!S.saving) S.deck = d.deck;
      S.states = d.states || {}; S.plugins = d.plugins; setCatalog(d.actions);
      applyTheme();
      emit('deck', { quiet: false });
      if (away > LONG_AWAY && live) setTimeout(() => { if (live && S.connected) startBoot(live.root); }, 900); // once “link restored” has shown
    } catch { /* retry next time */ }
  }
}

on('deck', () => { applyTheme(); if (live) renderLive(); });
on('view', () => { syncView(); });
// From Settings → Tabs: open a layout, or edit its keys.
on('welcome', () => openWelcome());
on('open-page', (pid, edit) => {
  if (!S.deck.pages[pid]) return;
  if (studioActive()) studioGo(pid);
  else if (edit) { S.pageId = pid; try { localStorage.setItem('phosphor.page', pid); } catch { /* ignore */ } enterStudio(); } else navigate(pid);
});
on('save-error', (err) => toast(`Not saved: ${err.message}`, 'error'));

// Song progress on media keys: only while something plays and someone can see it.
let mediaTimer = 0; let mediaEvery = 0;
function syncMediaTick() {
  const every = saving() ? 1000 : 500;
  const want = !document.hidden && !document.documentElement.dataset.idle && Object.values(S.states).some((s) => s.media?.playing);
  if (mediaTimer && (!want || every !== mediaEvery)) { clearInterval(mediaTimer); mediaTimer = 0; }
  if (want && !mediaTimer) { mediaEvery = every; mediaTimer = setInterval(() => time('media progress', () => tickMedia(document)), every); tickMedia(document); }
}
document.addEventListener('visibilitychange', syncMediaTick);
document.addEventListener('phosphor:idle', syncMediaTick);
onDevicePref((k) => { if (k === 'saving') syncMediaTick(); });

document.addEventListener('keydown', (e) => {
  if (!S.deck || document.querySelector('.scrim')) return;
  if (e.target.closest?.('input, textarea, select, [contenteditable]')) return;
  if (studioActive()) { studioKey(e); return; }
  if (!live) return;
  if (e.key === 'e') enterStudio();
  else if (e.key === 'd') setDevicePref('debug', !devicePrefs().debug);
  else if (e.key === 'p') setDevicePref('profiler', !devicePrefs().profiler);
  else if (e.key === 'f') fullscreen();
  else if (e.key === 'm') pageMenu();
  else if (e.key === 'Escape' && live.root.querySelector('.menu')) closeMenu();
  else if (e.key === 'Escape' || e.key === 'Backspace') back();
  else if (/^F[1-9]$/.test(e.key) && S.deck.theme.layoutTabs !== false) {
    const pid = tabOrder(S.deck)[Number(e.key.slice(1)) - 1];
    if (pid) { e.preventDefault(); navigate(pid); }
  }
  else if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
    const ids = tabOrder(S.deck); // round from the last to the first
    navigate(ids[(ids.indexOf(layoutOf(S.deck, S.pageId)) + (e.key === 'ArrowRight' ? 1 : -1) + ids.length) % ids.length]);
  }
});

// Keep the screen on while the deck shows (Settings → Device → Battery). Without it the device's own
// screen timeout applies. Browsers drop the lock whenever the tab is hidden, so ask again on return.
let wake = null;
const wantAwake = () => {
  const k = devicePrefs().keepOn;
  return k === 'always' || (k === 'charging' && charging() !== false);
};
const keepAwake = async () => {
  if (!wantAwake()) { const w = wake; wake = null; w?.release().catch(() => {}); return; }
  if (document.visibilityState === 'visible' && 'wakeLock' in navigator && (!wake || wake.released)) {
    try { wake = await navigator.wakeLock.request('screen'); } catch { /* needs https */ }
    if (!wantAwake()) keepAwake(); // changed while asking
  }
};
document.addEventListener('visibilitychange', keepAwake);
onDevicePref((k) => { if (k === 'keepOn' || k === 'charging') keepAwake(); if (k === 'saving') { syncBackground(); syncBeat(); sendView(); } });
keepAwake();

startIdle(() => !!live && S.connected);

// A copy of the deck's files for when the computer is off (sw.js). Browsers only allow it on a secure address.
if ('serviceWorker' in navigator && window.isSecureContext) navigator.serviceWorker.register('/sw.js').catch(() => {});

boot();
