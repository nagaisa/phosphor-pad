// Alerts over the deck: system warnings (hazard colours) and finished timers (the deck's colour).
// The server keeps the list; dismissing one on any device dismisses it everywhere.
import { viewTheme } from './looks.js';
import { S } from './store.js';
import { api, reportProblem } from './api.js';
import { h, toast, modal } from './ui.js';
import { wakeUp } from './idle.js';
import { cells } from './offline.js';
import { devicePrefs, onDevicePref } from './prefs.js';
import { define, defineMatch, drawWith, drawer, matching, onPacks, styleOf, styles } from './packs.js';

/** What kind of alert this is, from its id. An every-screen preview's id is
 *  `preview:<nonce>:<the real id>`, so it looks like the alert it previews. */
const kindOf = (a) => String(a?.id || '').replace(/^preview:[A-Za-z0-9]+:/, '');

/** Phosphor's own looks. `size` is where one goes: 1 a strip along the top, 2 a corner or the edges (the
 *  deck stays usable), 3 the whole screen. Theme packs add more, and any alert can use any of them.
 *  Must match LOOKS in crates/sdk/src/alerts.rs. */
define('alert', [
  { value: 'banner', label: 'Banner across the top', size: 1 },
  { value: 'ticker', label: 'Ticker: scrolls along the top', size: 1 },
  { value: 'notify', label: 'Notification: drops in from the top, like on a phone', size: 1 },
  { value: 'card', label: 'Pop-up card in the corner', size: 2 },
  { value: 'spotlight', label: 'Full screen: spotlight, with the picture', size: 3 },
  { value: 'full', label: 'Full screen: striped alarm', size: 3 },
  { value: 'terminal', label: 'Terminal: typed out on a cleared screen', size: 3 },
  { value: 'look', label: 'Match the look: a full-screen look that suits each screen', size: 3 },
]);
defineMatch({ alert: 'terminal', order: 130, when: [{ frame: 'terminal', keyStyle: ['box', 'double', 'bracket'] }] });

/** Every look an alert can have now, the smallest first and "Match the look" last. */
export const alertStyles = () => styles('alert').map((s, i) => [s, i])
  .sort(([a, i], [b, j]) => (a.value === 'look') - (b.value === 'look') || sizeOf(a.value) - sizeOf(b.value) || i - j).map(([s]) => s);
const sizeOf = (style) => styleOf('alert', style)?.size || 3;

let root = null;
let shown = ''; // what's on screen, to leave it alone when nothing changed
let known = new Set();

/** The picture's spot: the channel's or person's picture, or for a Twitch alert without one, their first
 *  letter. Timers and warnings have none. `cls` shapes and sizes it for each look. */
function pfp(a, cls) {
  const who = kindOf(a).startsWith('twitch:') && !/^twitch:(preview:)?(ad|hype|poll|prediction)(:|$)/.test(kindOf(a)); // a person, not a hype train
  if (!a.image && !who) return null;
  const letter = () => h('span', {}, (a.title || '?')[0]);
  if (!a.image) return h(`div.al-pfp.${cls}`, { 'aria-hidden': 'true' }, letter());
  const img = h('img', { src: a.image, alt: '', referrerpolicy: 'no-referrer' });
  img.addEventListener('error', () => img.replaceWith(letter()), { once: true });
  return h(`div.al-pfp.${cls}`, { 'aria-hidden': 'true' }, img);
}

const dismiss = (id) => api('POST', '/api/alerts/dismiss', { id }).catch((err) => toast(err.message, 'error'));
const press = (id, i) => api('POST', '/api/alerts/press', { id, button: i }).catch((err) => toast(err.message, 'error'));

/** An alert's own buttons (Open, Shout out), each running its action on the computer and dismissing
 *  the alert. `tag` styles them for the look. On a preview they only close it; an alert shown again
 *  from the recent list carries its own `_press`. */
function acts(a, onDismiss, tag = 'button') {
  return (a.buttons || []).map((b, i) => h(tag, { type: 'button', onClick: () => (a._press ? a._press(i) : onDismiss === dismiss ? press(a.id, i) : onDismiss(a.id)) }, b.label));
}

function full(list, onDismiss = dismiss, color = null) {
  const a = list[0];
  const bar = (side) => h(`div.off-bar.${side}`, { 'aria-hidden': 'true' }, h('i'));
  return h('div.off.off-caution.al-full', { 'data-color': color || (a.level === 'done' ? 'theme' : 'warning'), role: 'alertdialog', 'aria-label': a.title },
    bar('left'), bar('right'),
    h('div.off-panel', {},
      h('div.off-kick', {}, h('span', {}, kicker(a)), h('span', {}, list.length > 1 ? `1 of ${list.length}` : '')),
      pfp(a, 'pf-full'),
      h(`div.off-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
      a.value ? h('div.al-value', {}, a.value) : null,
      h('div.off-sub', {}, a.detail),
      h('div.off-btns', {}, ...acts(a, onDismiss), h('button', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
}

/** "Match the look": the full-screen alert that fits the look on screen. */
const resolve = (a) => (a.style === 'look' ? { ...a, style: matching('alert', S.deck ? viewTheme() : {}) || 'spotlight' } : a);

const dismissBtn = (a, onDismiss, tag, text = 'Dismiss') => h(tag, { type: 'button', onClick: () => onDismiss(a.id) }, text);

/** Terminal: the screen clears to a prompt and the alert types itself out line by line, cursor blinking. */
function terminalAlert(list, onDismiss = dismiss) {
  const a = list[0];
  const stamp = new Date().toTimeString().slice(0, 8);
  const line = (i, cls, ...kids) => h(`div.tm-line${cls}`, { style: { '--i': i } }, ...kids);
  return h('div.al-term', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
    h('div.tm-panel', {},
      line(0, '.dim', `[${stamp}] ${kicker(a).toLowerCase().replace(/\s+/g, '_')}: incoming${list.length > 1 ? ` (1 of ${list.length})` : ''}`),
      line(1, '', '> ', h('b', {}, a.title)),
      a.value ? line(2, '.tm-val', '> ', h('span', {}, a.value)) : null,
      a.detail ? line(3, '', '> ', a.detail) : null,
      line(4, '.tm-prompt', a.level === 'warn' ? '!! ' : '$ ', h('i.tm-cursor')),
      h('div.al-btns.tm-btns', {}, ...acts(a, onDismiss, 'button.tm-btn'), dismissBtn(a, onDismiss, 'button.tm-btn', '[ Dismiss ]'))));
}

/** Full screen, calm: the picture (a channel's), the name, a pulsing LIVE (or the value) and the details. */
function spotlight(list, onDismiss = dismiss) {
  const a = list[0];
  return h('div.al-spot', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
    h('div.sp-panel', {},
      h('div.sp-kick', {}, h('span', {}, kicker(a)), list.length > 1 ? h('span', {}, `1 of ${list.length}`) : null),
      a.image ? h('img.sp-img', { src: a.image, alt: '', referrerpolicy: 'no-referrer' }) : pfp(a, 'pf-spot'),
      h(`div.sp-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
      a.value ? h('div.sp-live', {}, h('i'), a.value) : null,
      a.detail ? h('div.sp-sub', {}, a.detail) : null,
      h('div.al-btns', {}, ...acts(a, onDismiss, 'button.sp-btn'), h('button.sp-btn.sp-dismiss', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
}

/** A strip along the top whose text scrolls by, like a news ticker. */
function ticker(a, onDismiss = dismiss) {
  const text = [a.title, a.detail].filter(Boolean).join(' ');
  const run = h('span.tk-run', {}, ...[0, 1].map(() => h('span', {}, `${text}   ◆   `)));
  return h('div.al-ticker', { role: 'alert', 'data-level': a.level || 'done' },
    h('b.tk-tag', {}, a.value || kicker(a)),
    pfp(a, 'pf-tick'),
    h('div.tk-win', {}, run),
    ...acts(a, onDismiss),
    h('button', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'));
}

/** A card in the bottom-right corner, with the picture. */
function card(a, onDismiss = dismiss) {
  return h('div.al-card', { role: 'alert', 'data-level': a.level || 'done' },
    a.image ? h('img.cd-img', { src: a.image, alt: '', referrerpolicy: 'no-referrer' }) : h('div.cd-img.none', {}, (a.title || '?')[0]),
    h('div.cd-text', {},
      h('div.cd-kick', {}, kicker(a)),
      h('div.cd-top', {}, a.value ? h('b.cd-tag', {}, a.value) : null, h('b.cd-name', {}, a.title)),
      a.detail ? h('div.cd-sub', {}, a.detail) : null,
      a.buttons?.length ? h('div.cd-acts', {}, acts(a, onDismiss, 'button.cd-act')) : null),
    h('button.cd-x', { type: 'button', title: 'Dismiss', 'aria-label': 'Dismiss', onClick: () => onDismiss(a.id) }, '×'));
}

/** Notification: a rounded card that drops in from the top, like a phone's. */
function notifyAlert(a, onDismiss = dismiss) {
  return h('div.al-notify', { role: 'alert', 'data-level': a.level || 'done' },
    pfp(a, 'pf-notify') || h('div.nt-icon', { 'aria-hidden': 'true' }, a.level === 'warn' ? '!' : kicker(a)[0]),
    h('div.nt-text', {},
      h('div.nt-head', {}, h('span', {}, kicker(a)), h('span', {}, 'now')),
      h('b.nt-title', {}, a.title, a.value ? h('span.nt-value', {}, a.value) : null),
      a.detail ? h('div.nt-sub', {}, a.detail) : null,
      h('div.nt-btns', {}, ...acts(a, onDismiss, 'button.nt-btn'), h('button.nt-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
}

const btnRow = (a, onDismiss, cls, label = 'Dismiss') => h(`div.al-btns.${cls}s`, {}, ...acts(a, onDismiss, `button.${cls}`), h(`button.${cls}.main`, { type: 'button', onClick: () => onDismiss(a.id) }, label));

const OWN = { full, spotlight, terminal: terminalAlert, ticker, notify: notifyAlert, card, banner: (a, onDismiss) => banner(a, onDismiss) };
for (const [k, fn] of Object.entries(OWN)) drawWith('alert', k, fn);

/** Draws an alert in its look. One that's unknown (its theme pack is off) or fails still shows, plainly. */
function draw(style, what, onDismiss, plain) {
  try {
    const fn = drawer('alert', style);
    if (fn) return fn(what, onDismiss);
  } catch (err) { reportProblem(`alert look ${style}: ${err.message}`); }
  return plain(what, onDismiss);
}

/** Everything in a list of alerts, each in its own look. */
function layer(list, cls, onDismiss = dismiss, editing = false) {
  list = list.map(resolve);
  const big = editing ? [] : list.filter((a) => sizeOf(a.style) === 3); // full screen: kept off the editor
  const rest = list.filter((a) => !big.includes(a));
  const edges = editing ? [] : rest.filter((a) => styleOf('alert', a.style)?.place === 'edges');
  const cards = rest.filter((a) => sizeOf(a.style) === 2 && styleOf('alert', a.style)?.place !== 'edges');
  const top = rest.filter((a) => !edges.includes(a) && !cards.includes(a)); // in the editor, full-screen ones become banners
  const strip = (a) => draw(sizeOf(a.style) === 1 ? a.style : styleOf('alert', a.style)?.small || 'banner', a, onDismiss, banner);
  return h(cls, {},
    big.length ? draw(big[0].style, big, onDismiss, full) : null,
    edges.length ? draw(edges[0].style, edges, onDismiss, (l) => banner(l[0], onDismiss)) : null,
    top.length ? h('div.al-stack', {}, top.map(strip)) : null,
    cards.length ? h('div.al-cards', {}, cards.map((a) => draw(a.style, a, onDismiss, card))) : null);
}

/** The small heading over an alert: where it came from, the same in every look. */
const SOURCES = [[/^twitch:live:/, 'Live now'], [/^twitch:/, 'Twitch'], [/^calendar:/, 'Calendar'], [/^timer:alarm:/, 'Alarm'], [/^timer:/, 'Timer'], [/^todo:/, 'To-do'],
  [/^(kdeconnect|phone):/, 'Phone'], [/^news:/, 'News'], [/^arctis:/, 'Headset'], [/^sys:/, 'System']];
const kicker = (a) => SOURCES.find(([re]) => re.test(kindOf(a)))?.[1] || (a.level === 'done' ? 'Alert' : 'Warning');
/** "1 of 3" when more are waiting behind this one. */
const countOf = (list) => (list.length > 1 ? `1 of ${list.length}` : '');
const banner = (a, onDismiss = dismiss, color = null) => h('div.al-banner', { 'data-color': color || (a.level === 'done' ? 'theme' : 'warning'), role: 'alert' }, h('i.al-tape', { 'aria-hidden': 'true' }),
  pfp(a, 'pf-small'), h('b', {}, a.title), a.value ? h('b.al-v', {}, a.value) : null, h('span', {}, a.detail), ...acts(a, onDismiss), h('button', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'));

/** For theme packs: the pieces alerts are made of. */
export const alertParts = { acts, pfp, kicker, countOf, kindOf, dismissBtn, btnRow, banner, full, cells };

// Sounds chosen for alerts (e.g. a channel going live), by alert id, so dismissing one stops its sound.
const playing = new Map();

// Safari on iPads and iPhones wants a tap for each player, not once for the page: one made when the alert comes
// up stays silent. So a few are loaded during a tap, kept, and used again.
const spare = []; const unlocked = new WeakSet();
const refused = new Set(); // over and over, but not allowed yet: played after the next tap

function unlock() {
  if (navigator.userActivation?.isActive === false) return; // a swipe, say
  while (spare.length < 4) { const p = new Audio(); p.load(); unlocked.add(p); spare.push(p); }
  for (const p of refused) {
    p.load(); unlocked.add(p);
    // not at once: this tap may be the one that dismisses it
    setTimeout(() => { if (refused.delete(p)) p.play().catch(() => {}); }, 400);
  }
}
for (const e of ['pointerup', 'touchend', 'click', 'keydown']) window.addEventListener(e, unlock, { capture: true, passive: true });

/** Plays an alert's own sound file. Browsers only allow it once the page has been tapped. */
function playAlertSound(a) {
  const audio = spare.pop() || new Audio();
  audio.src = a.sound;
  audio.volume = Math.max(0, Math.min(1, (a.volume ?? 80) / 100)); // (iPads and iPhones only go by their own volume)
  audio.loop = !!a.repeat; // over and over until the alert is dismissed
  audio.onended = () => { if (playing.get(a.id) === audio) playing.delete(a.id); stopSound(audio); };
  audio.play().catch((err) => { if (err.name === 'NotAllowedError' && a.repeat && audio.onended) refused.add(audio); /* or the file is gone */ });
  return audio;
}

function stopSound(audio) {
  if (!audio?.onended) return; // stopped before
  audio.onended = null; refused.delete(audio);
  audio.pause(); audio.removeAttribute('src');
  if (unlocked.has(audio)) spare.push(audio);
}

let latest = []; // the computer's list, for showing again when this device's setting changes

// Settings → Device → Alerts on this device: shown again at once in the new way
onDevicePref((k) => { if (k === 'alertsShow') { shown = ''; setAlerts(latest); } });

export function setAlerts(all = []) {
  all = all.filter((a) => !mine.has(a.id));
  latest = all;
  // this device can show every look (all), keep to banners and cards (small), or show none (off)
  const show = devicePrefs().alertsShow || 'all';
  const list = show === 'off' ? [] : all;
  const added = all.filter((a) => !known.has(a.id));
  known = new Set(all.map((a) => a.id));
  for (const [id, audio] of playing) if (!known.has(id) || show === 'off') { stopSound(audio); playing.delete(id); }
  if (show !== 'off' && added.length) {
    if (preview?.again) preview.close(); // one shown again from the recent list would cover the new one
    for (const a of added) if (a.sound) { stopSound(playing.get(a.id)); playing.set(a.id, playAlertSound(a)); }
    wakeUp();
    if (S.deck?.theme.haptics) navigator.vibrate?.([80, 60, 80]);
  }
  const editing = S.mode === 'studio' || show === 'small'; // never cover the editor (or a device set to small)
  const sig = JSON.stringify([editing, list]);
  if (sig === shown) return;
  // only a number moved (96° → 97°): change it in place, so the bars keep sliding smoothly
  const v = root?.querySelector('.al-full .al-value');
  const prev = shown ? JSON.parse(shown)[1] : [];
  shown = sig;
  if (v && !editing && list.length === 1 && prev.length === 1 && v.dataset.id === list[0].id && prev[0].style === list[0].style
    && JSON.stringify({ ...prev[0], value: 0 }) === JSON.stringify({ ...list[0], value: 0 })) { v.textContent = list[0].value; return; }
  root?.remove();
  root = null;
  if (!list.length) return;
  root = layer(list, 'div.al', dismiss, editing);
  const value = root.querySelector('.al-full .al-value');
  if (value) value.dataset.id = list.find((a) => (a.style ?? 'full') === 'full')?.id;
  document.body.append(root);
}

// the looks there are changed: shown again in the ones there are now
onPacks(() => { shown = ''; setAlerts(latest); });

let preview = null;

/** Shows an alert on this device only, as it would look: for trying out alert settings. It shows even
 *  over the editor, and goes away when dismissed or after 10 seconds. With `again` it's one from the
 *  recent list: no sound, it stays until dismissed, and its buttons work. */
// Previews this device sent to every screen: here they show through previewAlert (full size, even in
// the editor), so the copy coming back from the computer is skipped.
const mine = new Set();

/** Preview an alert on every connected deck at once (for ten seconds), sound and all. */
export async function previewEverywhere(a) {
  const nonce = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 10)}`;
  const orig = String(a.id || '').slice(0, 80).replace(/[^A-Za-z0-9:_.-]/g, '');
  mine.add(orig ? `preview:${nonce}:${orig}` : `preview:${nonce}`);
  previewAlert(a);
  try {
    await api('POST', '/api/alerts/preview', { ...a, nonce });
    toast('Showing on every screen for 10 seconds', 'info');
  } catch (err) { toast(err.message, 'error'); }
}

export function previewAlert(a, { again = false } = {}) {
  preview?.close();
  const audio = a.sound && !again ? playAlertSound(a) : null;
  const close = () => { clearTimeout(timer); stopSound(audio); el.remove(); if (preview?.el === el) preview = null; };
  const shownA = again ? { ...a, _press: (i) => { press(a.id, i); close(); } } : a;
  const el = layer([shownA], 'div.al.al-preview', close);
  const timer = again ? 0 : setTimeout(close, 10000);
  preview = { el, close, again };
  document.body.append(el);
}

/** Several alerts at once on this device (Settings → Debugging), as they'd stack up: closes on Dismiss
 *  of the last one or after 15 seconds. */
export function previewAlerts(list) {
  preview?.close();
  let left = list.slice();
  const holder = h('div.al-many');
  const close = () => { clearTimeout(timer); holder.remove(); if (preview?.el === holder) preview = null; };
  const draw = () => { holder.replaceChildren(layer(left, 'div.al.al-preview', (id) => { left = left.filter((x) => x.id !== id); if (left.length) draw(); else close(); })); };
  const timer = setTimeout(close, 15000);
  preview = { el: holder, close };
  draw();
  document.body.append(holder);
}

const ago = (ms) => {
  const m = Math.round((Date.now() - ms) / 60000);
  return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : m < 1440 ? `${Math.round(m / 60)} h ago` : `${Math.round(m / 1440)} d ago`;
};

/** The alerts that came up lately (a Recent Alerts key was pressed on this device). Tap one to see it again. */
export async function showRecent() {
  let list = [];
  try { list = (await api('GET', '/api/alerts/recent')).alerts || []; } catch (err) { toast(err.message, 'error'); return; }
  const body = (close) => (list.length
    ? h('div.rc-list', {}, list.map((a) => h('button.rc-item', { type: 'button', onClick: () => { close(); previewAlert(a, { again: true }); } },
      pfp(a, 'pf-small') || h('div.al-pfp.pf-small.rc-none', { 'aria-hidden': 'true' }, h('span', {}, '!')),
      h('div.rc-text', {}, h('b', {}, a.title), a.detail ? h('span', {}, a.detail) : null),
      h('span.rc-when', {}, ago(a.at)))))
    : h('p.help', {}, 'Nothing has come up yet. Alerts are kept here until Phosphor restarts.'));
  const { root: box } = modal({ title: 'Recent alerts', body, cls: 'rc-dialog' });
  // The key opens this while the finger is still down: letting go mustn't pick the alert that came up under it.
  // Only a tap that starts in here counts (or the keyboard: detail 0).
  let began = false;
  box.addEventListener('pointerdown', () => { began = true; }, true);
  box.addEventListener('click', (e) => { if (!began && e.detail) { e.stopPropagation(); e.preventDefault(); } }, true);
}
