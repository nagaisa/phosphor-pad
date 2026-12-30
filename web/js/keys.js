// Renders one key. Used by the live deck and the editor.
import { prof, time } from './profiler.js';
import { viewTheme } from './looks.js';
import { S, box } from './store.js';
import { h } from './ui.js';
import { svg, iconKind } from './icons.js';
import { createViz, updateViz } from './viz.js';
import { fitText, watchKey } from './text.js';
import { dither, phosphorColors } from './dither.js';
import { weatherView } from './weather.js';
import { lyricsView, lyricsOff, lyricsToggle, lyricsSource, lyricsTiming } from './lyrics.js';
import { gameView, tickGame, gameSig } from './game.js';
import { drawReadouts, readoutTexts } from './readout.js';
import { define, known } from './packs.js';

const glyph = (name, cls = 'k-glyph') => h(`span.${cls}`, { html: svg(name, 24, 2) });

export function iconNode(value) {
  const kind = iconKind(value);
  if (kind === 'glyph') return glyph(value.slice(2));
  if (kind === 'text') return h('span.k-emoji', {}, value);
  return null;
}

export const fmtTime = (s) => {
  if (!Number.isFinite(s) || s < 0) s = 0;
  s = Math.floor(s);
  const hh = Math.floor(s / 3600); const mm = Math.floor((s % 3600) / 60); const ss = s % 60;
  return `${hh ? `${hh}:${String(mm).padStart(2, '0')}` : mm}:${String(ss).padStart(2, '0')}`;
};

/** How long a live stream has been on, in seconds (null when it isn't one). */
export const liveFor = (m) => (m && m.live && m.started ? Math.max(0, (Date.now() + S.clockSkew - m.started) / 1000) : null);

/** 58.5K, 1.2M */
const fmtCount = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(/\.0$/, '')}M` : n >= 1e5 ? `${Math.round(n / 1e3)}K`
  : n >= 1e3 ? `${(n / 1e3).toFixed(1).replace(/\.0$/, '')}K` : String(n));

export function mediaPosition(m) {
  if (!m || m.empty) return 0;
  const now = Date.now() + S.clockSkew;
  let pos = m.position + (m.playing ? ((now - m.at) / 1000) * (m.rate || 1) : 0);
  if (m.length > 0) pos = Math.min(pos, m.length);
  return pos;
}

const KEY_NAMES = { ctrl: 'Ctrl', shift: 'Shift', alt: 'Alt', super: 'Super', esc: 'Esc', up: '↑', down: '↓', left: '←', right: '→', kpplus: '+', kpminus: '−', kpmultiply: '×', kpdivide: '÷', kpdot: '.', kpenter: 'Enter',
  pageup: 'Page Up', pagedown: 'Page Down', capslock: 'Caps Lock', numlock: 'Num Lock', volumeup: 'Volume Up', volumedown: 'Volume Down', playpause: 'Play / Pause' };
/** What a Hotkey or Modifier Key without a title of its own says: "Ctrl + M", "7". */
function comboTitle(k) {
  if (k.action === 'system.modifier') return KEY_NAMES[k.settings?.mod || 'ctrl'];
  if (k.action !== 'system.hotkey' || !k.settings?.keys) return '';
  return String(k.settings.keys).trim().toLowerCase().replace(/\+$/, '+plus').split('+').map((p) => p.trim()).filter(Boolean)
    .map((p) => KEY_NAMES[p] || (/^kp\d$/.test(p) ? p[2] : p === 'plus' ? '+' : p[0].toUpperCase() + p.slice(1))).join(' + ');
}

function keyTitle(k, st) {
  if (st.title !== undefined) return st.title;
  if (k.title) return k.title;
  if ((k.action === 'core.folder' || k.action === 'core.page') && k.settings?.page) return S.deck.pages[k.settings.page]?.name || '';
  // VTube Studio keys: the hotkey, expression (without .exp3.json) or model they're for
  const vts = { 'vtubestudio.hotkey': 'hotkey', 'vtubestudio.expression': 'expression', 'vtubestudio.model': 'model' }[k.action];
  if (vts && k.settings?.[vts]) return String(k.settings[vts]).replace(/\.exp3\.json$/i, '');
  // a habit's name (its own line under the week's dots)
  if (k.action === 'todo.habit' && k.settings?.name) return k.settings.name;
  return comboTitle(k);
}

/** A key label that sizes itself to the key and rolls/shrinks/wraps when it is too long. */
function fitted(tag, text, k, { maxR = 0.15, lines = 2, mode, roll, minPx = 9 } = {}) {
  const style = k.style || {};
  return fitText(h(tag, {}, text), {
    mode: mode || style.titleFit || viewTheme().titleFit || 'shrink',
    maxR, lines, roll, minPx, size: style.titleSize || 0,
  });
}

/** Key geometry as shown: swapped when the live deck is transposed for portrait screens. */
export const geom = (k) => {
  const b = box(k); // half keys: half a cell tall
  return S.flip && S.mode !== 'studio' ? { x: b.y, y: b.x, w: b.h, h: b.w } : b;
};

/** Places an element on the deck grid, which has two tracks per cell so half keys fit. */
export function place(el, g) {
  el.style.gridColumn = `${g.x * 2 + 1} / span ${g.w * 2}`;
  el.style.gridRow = `${g.y * 2 + 1} / span ${g.h * 2}`;
}

const LED_COLORS = { green: '#33ff66', red: '#ff5050', amber: '#ffb000', blue: '#4da6ff', accent: 'var(--accent)' };

/** A toggle key that is on: highlighted, with its "on" title, icon and colours on top. */
function withToggle(k, st) {
  const t = k.toggle;
  if (!t || !st.on) return st;
  const on = { ...st, active: true };
  for (const f of ['title', 'icon', 'bg', 'fg']) if (t[f]) on[f] = t[f];
  return on;
}

/** How faders are drawn: a mixing-desk slider with a cap, an LED level meter, a smooth glowing fill, or the old stripes. */
define('faderStyle', [{ value: 'console', label: 'Console' }, { value: 'stripes', label: 'Stripes' }]);

export function renderKey(k, el = document.createElement('div')) {
  return prof.on ? time(`key ${k.action || 'no action'}`, () => drawKey(k, el)) : drawKey(k, el);
}
function drawKey(k, el) {
  const g = geom(k);
  const st = withToggle(k, S.states[k.id] || {});
  const a = k.action ? S.actionMap.get(k.action) : null;
  const style = k.style || {};
  const view = st.view || (a?.fader ? (style.dial ? 'dial' : 'fader') : 'icon');
  const title = style.hideTitle ? '' : keyTitle(k, st);
  const iconValue = st.icon || k.icon || a?.icon || '';
  // a picture icon (upload or icon pack) fills the key; a toggle's "on" picture replaces it
  const picture = iconKind(st.icon || '') === 'image' ? st.icon : iconKind(k.icon || '') === 'image' ? k.icon : '';
  const kind = picture ? 'image' : iconKind(iconValue);
  const bgImage = st.image || picture;
  const pos = style.titlePos || 'bottom';
  const vertical = g.h > g.w;

  el.className = ['key', `v-${view}`, `tp-${pos}`,
    st.active ? 'on' : '', st.alert ? 'alert' : '',
    // Hexagon key style: single-row keys are full hexagons; taller ones have cut corners, so their content fits
    g.h <= 1 && (['icon', 'text', 'meter'].includes(view) || (view === 'media' && g.w === 1)) ? 'hx' : 'hc',
    k.action && !a ? 'missing' : '',
    !k.action && !k.title && !k.icon ? 'blank' : '',
    vertical ? 'tall' : '', g.w >= g.h * 2 ? 'wide' : '', g.w === 1 && g.h === 1 ? 'unit' : '', k.half ? 'half' : '',
    view === 'fader' ? `fs-${known('faderStyle', style.faderStyle, known('faderStyle', viewTheme().faderStyle, 'console'))}` : '',
    el.classList.contains('down') ? 'down' : '',
    ...[...el.classList].filter((c) => c.startsWith('fx-')), // a press effect still playing
    S.mode === 'studio' && S.selected === k.id ? 'sel' : '',
  ].filter(Boolean).join(' ');
  el.dataset.id = k.id;
  place(el, g);
  el.style.setProperty('--kbg', st.bg || style.bg || 'var(--key)');
  el.style.setProperty('--kfg', st.fg || style.fg || 'var(--ktx, var(--tx))');
  el.setAttribute('role', a?.fader ? 'slider' : 'button');
  el.setAttribute('aria-label', title || a?.name || 'Empty key');
  el.tabIndex = S.mode === 'deck' && k.action ? 0 : -1;
  if (k.toggle) el.setAttribute('aria-pressed', st.on ? 'true' : 'false'); else el.removeAttribute('aria-pressed');

  // Bars (visualizers) update many times a second: if only the levels changed, repaint in place.
  if (view === 'bars') {
    const sig = [st.bars?.length, st.barStyle, st.barColor, st.barCustom, !!st.peaks, title, bgImage, st.badge,
      S.mode === 'studio' && S.selected === k.id].join('|');
    if (el.dataset.viz === sig && el.querySelector('.k-viz-canvas')) { paintBars(el, st); return el; }
    el.dataset.viz = sig;
  } else delete el.dataset.viz;

  // Media keys get a position update every couple of seconds: unless the track or look changed,
  // just move the progress bar (rebuilding would restart rolling titles).
  if (view === 'media') {
    const m = st.media || {};
    const ks = k.settings || {};
    const sig = [m.empty, m.title, m.artist, m.album, m.art, m.playing, m.player, !(m.length > 0), m.live, !m.started, g.w, g.h,
      ks.layout, ks.indicator, ks.time, ks.progress, ks.progressLayout, ks.textFit, ks.scrollSpeed, ks.scrollStyle, viewTheme().artStyle, viewTheme().accent, S.mode === 'studio' && S.selected === k.id].join('|');
    if (el.dataset.media === sig && el.querySelector('.m')) { tickKey(el, m); return el; }
    el.dataset.media = sig;
  } else delete el.dataset.media;

  // Lyrics scroll by themselves: only rebuild them for another song or size.
  if (view === 'lyrics') {
    const m = st.media || {};
    const sig = [st.lyrics?.id, st.lyrics?.status, m.title, m.artist, lyricsOff(k), st.lyrics?.source, m.art, g.w, g.h, JSON.stringify(k.settings), viewTheme().artStyle, viewTheme().accent, S.mode === 'studio' && S.selected === k.id].join('|');
    if (el.dataset.lyrics === sig && el.querySelector('.ly')) return el;
    el.dataset.lyrics = sig;
  } else delete el.dataset.lyrics;

  // Game dashboards tick every second: keep the picture and change the numbers.
  if (view === 'game') {
    const sig = [gameSig(st), g.w, g.h, viewTheme().artStyle, viewTheme().accent, S.mode === 'studio' && S.selected === k.id].join('|');
    if (el.dataset.game === sig && el.querySelector('.g')) { tickGame(el.querySelector('.g'), st); return el; }
    el.dataset.game = sig;
  } else delete el.dataset.game;

  const parts = [];
  if (bgImage && view !== 'media' && view !== 'avatar') {
    // Images from plugins (e.g. the playing cover) follow the album art style; your own key images stay as they are.
    parts.push(st.image ? artImage(bgImage, `k-bg${st.dim ? '.dim' : ''}`, Math.min(256, 112 * Math.max(g.w, g.h)))
      : h(`img.k-bg${st.dim ? '.dim' : ''}`, { src: bgImage, alt: '', draggable: 'false' }));
  }

  if (view === 'media') {
    parts.push(mediaView(st.media, g, k));
  } else if (view === 'weather' && st.wx) {
    parts.push(weatherView(st, g, title));
  } else if (view === 'lyrics') {
    if (st.media?.art) parts.push(artImage(st.media.art, 'm-blur', 96), h('div.m-scrim'));
    parts.push(lyricsView(k.id, k.settings || {}));
    if (k.settings?.toggle !== false) parts.push(lyricsToggle(k, () => renderKey(k, el)), ...(st.lyrics?.source && !lyricsOff(k) ? [lyricsSource(k.id)] : []), ...(st.lyrics?.status === 'synced' && !lyricsOff(k) ? [lyricsTiming(k.id)] : []));
  } else if (view === 'avatar') {
    parts.push(avatarView(st, k));
  } else if (view === 'list') {
    parts.push(listView(st, g));
  } else if (view === 'bars') {
    parts.push(barsView(st, title, k.id));
  } else if (view === 'text') {
    if (st.fill !== undefined) parts.push(h('div.k-drain', { style: { '--v': `${st.fill}%` } }));
    const cap = () => fitted('span.k-cap', title, k, { maxR: 0.1, lines: 1 });
    parts.push(h('div.k-stack', {},
      title && pos === 'top' ? cap() : null,
      fitText(h('span.k-big', {}, st.big ?? ''), { mode: 'shrink', roll: false, maxR: 0.3, minPx: 10, minR: 0 }),
      st.sub ? h('span.k-sub', {}, st.sub) : null,
      title && pos !== 'top' ? cap() : null));
  } else if (view === 'meter') {
    const v = Math.max(0, Math.min(100, st.value ?? 0));
    parts.push(h('div.k-stack', {}, h('span.k-sub', {}, title || st.sub || ''),
      fitText(h('span.k-big', {}, st.big ?? '–'), { mode: 'shrink', roll: false, maxR: 0.27, minPx: 10, minR: 0 })));
    if (st.history?.length > 1) parts.push(sparkline(st.history));
    parts.push(h('div.k-meter', {}, h('i', { style: { width: `${v}%` } })));
  } else if (view === 'game' && st.game) {
    parts.push(gameView(st, g, artImage, (e) => fitText(e, { mode: 'shrink', maxR: 0.13, lines: 1, minPx: 9 })));
  } else if (view === 'dial') {
    const v = Math.round(Number(el.dataset.drag ? el.dataset.value : st.value ?? el.dataset.value ?? 0)) || 0;
    el.dataset.value = v;
    el.style.setProperty('--n', v);
    if (el.dataset.drag) return el;
    const label = title || (iconValue ? '' : a?.name || '');
    parts.push(h('div.k-dial-wrap', {},
      h('div.k-dial', {}, h('div.k-dial-ring', { 'aria-hidden': 'true' }, h('i')), h('div.k-dial-knob', { 'aria-hidden': 'true' }, h('i')), h('span.k-val', {}, st.sub || `${v}%`)),
      label ? fitted('span.k-title', label, k, { maxR: 0.13, lines: 1 }) : iconNode(iconValue)));
  } else if (view === 'fader') {
    const v = Math.round(Number(el.dataset.drag ? el.dataset.value : st.value ?? el.dataset.value ?? 0)) || 0;
    el.dataset.value = v;
    el.style.setProperty('--v', `${v}%`);
    el.style.setProperty('--n', v);
    if (el.dataset.drag) return el;
    parts.push(h('div.k-track', {}, h('div.k-fill'), h('div.k-knob')), h('div.k-fader-info', {},
      iconNode(iconValue),
      title ? fitted('span.k-title', title, k, { maxR: 0.14, lines: 1 }) : null,
      h('span.k-val', {}, st.sub || `${v}%`)));
  } else {
    // a Hotkey with nothing else set shows its keys, large, like a key on a keyboard
    const plain = title && !k.title && !k.icon && !st.icon && comboTitle(k);
    const ic = plain || kind === 'image' || (k.action === 'steam.game' && st.image && !k.icon) ? null : iconNode(iconValue); // a game's cover says enough
    if (ic) parts.push(ic);
    const big = !ic && kind !== 'image'; // text-only key: the title is the main thing on it
    if (title) parts.push(fitted('span.k-title', title, k, big ? { maxR: 0.24, lines: 3 } : { maxR: 0.15, lines: 2 }));
    if (st.sub) parts.push(h('span.k-sub.k-corner', {}, st.sub));
    if (!ic && !title && !bgImage && k.action === null) parts.push(h('span.k-lcd'));
  }
  if (st.badge !== undefined && st.badge !== '') parts.push(h('span.k-badge', {}, st.badge));
  // A small blinking status light in the top-left corner: "green", "red", "amber", "accent" or any CSS colour.
  if (st.led) parts.push(h('span.k-led', { style: { '--led': LED_COLORS[st.led] || st.led }, 'aria-hidden': 'true' }));
  if (S.mode === 'studio' && (k.hold || k.double || k.toggle)) {
    parts.push(h('span.k-gest.mono', { title: [k.toggle && 'Toggle', k.hold && 'Long press', k.double && 'Double tap'].filter(Boolean).join(' · ') },
      [k.toggle && '⇄', k.hold && '⏱', k.double && '2×'].filter(Boolean).join(' ')));
  }
  if (k.action && !a) parts.push(h('span.k-warn', { title: 'Plugin missing or turned off' }, '!'));
  if (S.mode === 'studio' && S.selected === k.id) parts.push(h('span.k-resize', { title: 'Drag to resize' }));
  const ro = viewTheme().readout;
  const before = readoutTexts(el, ro); // the old numbers, so changed characters can flip
  el.replaceChildren(...parts);
  drawReadouts(el, ro, before);
  if (view === 'bars') paintBars(el, st);
  watchKey(el);
  return el;
}

/** A person's picture as the key (e.g. a streamer's): in the middle with the name under it, or
 *  filling the key. A red ring / LIVE tag while live; grey while not. */
/** A heading, a title and rows with bars (a poll's choices, a prediction's outcomes, the day's events).
 *  st: head, title, rows [{label, value, note, pct, win}], foot, state (idle, active, locked, done). */
function listView(st, g) {
  const rows = (st.rows || []).slice(0, Math.max(1, g.h * 3 - (g.h > 1 ? 1 : 0)));
  return h(`div.k-list.st-${st.state || 'idle'}${g.w === 1 && g.h === 1 ? '.tiny' : ''}`, {},
    st.head ? h('div.kl-head', {}, st.head) : null,
    st.title ? h('div.kl-title', {}, st.title) : null,
    h('div.kl-rows', {}, rows.map((r) => h(`div.kl-row${r.win ? '.win' : ''}`, { style: { '--p': `${Math.max(0, Math.min(100, r.pct || 0))}%` } },
      h('span.kl-label', {}, r.label ?? ''), r.note ? h('span.kl-note', {}, r.note) : null, h('b.kl-val', {}, r.value ?? '')))),
    st.sub || st.foot ? h(`div.kl-foot${st.sub ? '.say' : ''}`, {}, st.sub || st.foot) : null); // sub: a word after a press (PRESS AGAIN, ENDED)
}

function avatarView(st, k) {
  const off = !st.live;
  const pic = st.image ? artImage(st.image, `k-av-img${off ? '.av-off' : ''}`, 160) : h(`div.k-av-img.none${off ? '.av-off' : ''}`, {}, (st.name || '?')[0]);
  const live = st.live ? h('span.k-av-live', {}, h('i'), 'LIVE') : null;
  if (st.layout === 'picture') {
    return h(`div.k-av.full${off ? '.av-off' : ''}`, {}, pic, live,
      h('div.k-av-foot', {}, fitted('span.k-av-name', k.title || st.name || '', k, { maxR: 0.13, lines: 1 }), h('span.k-av-line', {}, st.line || '')));
  }
  return h(`div.k-av${off ? '.av-off' : ''}`, {},
    h('div.k-av-ring', {}, pic, live),
    fitted('span.k-av-name', k.title || st.name || '', k, { maxR: 0.12, lines: 1 }),
    h('span.k-av-line', {}, st.line || ''));
}

function barsView(st, title, keyId) {
  const canvas = createViz({ style: st.barStyle, color: st.barColor, custom: st.barCustom }, keyId);
  return h('div.k-viz-wrap', {}, canvas, title ? h('span.k-viz-title', {}, title) : null);
}

/** Levels sent as key state (external plugins). The built-in visualizer streams binary frames instead (viz.js). */
function paintBars(el, st) {
  const canvas = el.querySelector('.k-viz-canvas');
  if (canvas && Array.isArray(st.bars)) updateViz(canvas, st.bars, st.peaks);
}

function sparkline(values) {
  const max = 100; const n = values.length;
  const pts = values.map((v, i) => `${(i / (n - 1)) * 100},${100 - (v / max) * 100}`).join(' ');
  const s = h('div.k-spark');
  s.innerHTML = `<svg viewBox="0 0 100 100" preserveAspectRatio="none"><polyline points="${pts}" fill="none" stroke="currentColor" stroke-width="3" vector-effect="non-scaling-stroke"/><polygon points="0,100 ${pts} 100,100" fill="currentColor" opacity=".12"/></svg>`;
  return s;
}

// ── media ──

const hash = (str) => { let x = 0; for (const c of str || '') x = (x * 31 + c.charCodeAt(0)) | 0; return Math.abs(x); };

/** A cover for tracks without artwork: a gradient picked from the title, so each song keeps its colours. */
function genCover(m, cls = 'm-art') {
  const n = hash(`${m.title}|${m.artist}`);
  return h(`div.${cls}.gen`, { style: { '--g1': `${n % 360}`, '--g2': `${(n >> 9) % 360}` } }, glyph('music'));
}

/** Cover art drawn per Settings → Look → Album art: dithered phosphor pixels, tinted, or full colour. */
export function artImage(src, cls, size = 96) {
  const style = viewTheme().artStyle || 'dither';
  const pixels = style === 'dither' || style === 'mono'; // colour pixels / phosphor-only pixels
  const img = h(`img.${cls}.art-${pixels ? 'dither' : style}`, { alt: '', draggable: 'false' });
  if (!pixels) { img.src = src; return img; }
  const { fg, bg } = phosphorColors();
  img.classList.add('loading');
  // Colour dithering: 4 steps per channel (64 colours, like an old EGA card) with a touch of the phosphor tone.
  const opts = style === 'mono' ? { size, bg } : { size, bg, levels: 4, color: 0.75, colorLevels: 4 };
  dither(src, fg, opts).then((url) => { img.src = url; img.classList.remove('loading'); })
    .catch(() => { img.src = src; img.classList.replace('art-dither', 'art-tint'); img.classList.remove('loading'); });
  return img;
}

function cover(m, px = 96, cls = 'm-art') {
  return m.art ? artImage(m.art, cls, px) : genCover(m, cls);
}

function backdrop(m) {
  return m.art ? artImage(m.art, 'm-blur', 96) : genCover(m, 'm-blur');
}

function indicator(kind, playing) {
  if (kind === 'none') return null;
  if (kind === 'dot') return h(`span.m-ind.m-dot${playing ? '.on' : ''}`); // a blinking block cursor
  if (kind === 'icon') return h('span.m-ind.m-icon', { html: svg(playing ? 'play' : 'pause', 24, 2.4) });
  // wave: five bars that ripple while playing and settle into a pause symbol when paused
  return h(`span.m-ind.m-wave${playing ? '.on' : ''}`, {}, h('i'), h('i'), h('i'), h('i'), h('i'));
}

/** A small steady number from a string, so the same song always gets the same tilt or tuning. */
function hashStr(t) { let n = 0; for (const c of t) n = (n * 31 + c.codePointAt(0)) >>> 0; return n; }

function pickLayout(want, k) {
  const tiny = k.w === 1 && k.h === 1;
  if (want === 'terminal') return tiny ? 'art' : 'terminal';
  if (want === 'art' || want === 'text' || want === 'cover') return tiny && want !== 'art' ? 'art' : want;
  if (want === 'card') return k.h > k.w ? 'stack' : 'card';
  if (want === 'stack') return tiny ? 'art' : k.w > k.h * 1.5 ? 'card' : 'stack';
  if (['vinyl', 'cassette', 'hifi', 'ticker', 'polaroid', 'cd', 'radio'].includes(want)) return want;
  if (tiny) return 'art';
  if (k.w > k.h) return 'card';
  if (k.h > k.w) return 'stack';
  return 'cover';
}

const MEDIA_SIZES = { // title / artist size as a share of the key's shorter side
  cover: [0.12, 0.08], card: [0.22, 0.15], stack: [0.15, 0.11], text: [0.2, 0.13], terminal: [0.17, 0.12],
  vinyl: [0.2, 0.14], cassette: [0.15, 0.11], hifi: [0.15, 0.15], ticker: [0.36, 0.36],
  polaroid: [0.085, 0.065], cd: [0.2, 0.14], radio: [0.15, 0.1],
};

/** A record: the cover is the centre label, and it spins while playing (33⅓ rpm). */
const vinyl = (m, px) => h('div.m-vin', {}, h('div.m-disc', {}, cover(m, Math.min(256, px / 2), 'm-label'), h('i.m-hole')));

/** Two tape reels; the tape moves from the left reel to the right one as the song plays (--p, set in tickKey). */
/** A CD: the cover printed on the disc, a clear hub, a rainbow sheen that stays put while the disc turns. */
const cdDisc = (m, px) => h('div.m-cdw', {}, h('div.m-cdisc', {}, cover(m, Math.min(320, px), 'm-cdart'), h('i.m-cdhub')));

/** The tuner's scale: frequencies with ticks between, and a needle that crosses it as the song plays. */
const DIAL = ['88', '92', '96', '100', '104', '108'];
const dial = () => h('div.m-dial', {}, h('div.m-scale', {}, DIAL.map((f) => h('span', {}, f))), h('i.m-needle'));

const reels = () => h('div.m-window', {}, h('div.m-spool.l', {}, h('i.m-reel')), h('div.m-tapeline'), h('div.m-spool.r', {}, h('i.m-reel')));

function mediaView(m, k, key) {
  const ks = key.settings || {};
  if (!m || m.empty) {
    return h('div.m.m-none', {}, glyph('music'), k.w * k.h > 1 ? h('span', {}, m?.reason || 'Nothing playing') : null);
  }
  const layout = pickLayout(ks.layout || 'auto', k);
  const px = Math.min(384, 140 * Math.max(k.w, k.h)); // dithered cover resolution
  const ind = indicator(ks.indicator || 'wave', m.playing);
  const hasLen = m.length > 0;
  const showProg = ks.progress !== false && hasLen;
  const timeMode = ks.time || 'both';
  const prog = showProg ? h('div.m-prog', {}, h('i')) : null;
  const live = !!m.live;
  const radio = live && !m.started; // a station: the album is its name, and the time is the song's
  const times = (hasLen || live) && timeMode !== 'none' ? h(`div.m-times${live && !(radio && hasLen) ? '.m-livet' : ''}`, {}, h('span.m-t1'), h('span.m-t2')) : null;
  const root = h(`div.m.ml-${layout}${m.playing ? '' : '.paused'}${m.live ? '.is-live' : ''}`, { dataset: { time: timeMode, roll: ks.scrollStyle || 'loop' } });
  const rollSpeed = Number(ks.scrollSpeed);
  if (rollSpeed > 0 && rollSpeed !== 1) root.style.setProperty('--key-roll', String(rollSpeed));
  const tiny = k.w === 1 && k.h === 1;
  const across = k.w > k.h; // wider than tall

  if (layout === 'art') {
    root.append(cover(m, px), h('div.m-shade'), ...(ind ? [ind] : []), ...(prog ? [prog] : []));
  } else if (layout === 'ticker') {
    // One line, "Title · Artist", rolling by; made for half keys and long thin keys.
    const mode = (ks.textFit || 'scroll') === 'wrap' ? 'scroll' : ks.textFit || 'scroll';
    const line = [m.title, m.artist].filter(Boolean).join('  ·  ');
    root.append(backdrop(m), h('div.m-scrim'), h('div.m-tick', {}, ind,
      fitText(h('div.m-line', {}, line), { mode, maxR: MEDIA_SIZES.ticker[0], minPx: 9 })), ...(prog ? [prog] : []));
  } else if (layout === 'hifi') {
    // A CD player's display: a big glowing counter over faint "88:88" segments, the song rolling underneath.
    const mode = (ks.textFit || 'scroll') === 'wrap' ? 'shrink' : ks.textFit || 'scroll';
    const line = [m.title, m.artist].filter(Boolean).join(' — ');
    root.append(h('div.m-hifi', {},
      h('div.m-hhead', {}, h('span.m-mode', {}, m.live && m.playing ? '● LIVE' : m.playing ? '▶ PLAY' : '❚❚ PAUSE'), h('span.m-src', {}, m.player || '')),
      h('div.m-lcd', {}, h('span.m-ghost', {}, '88:88'), h('b', {}, '--:--')),
      fitText(h('div.m-line', {}, line), { mode, maxR: MEDIA_SIZES.hifi[0], minPx: 8 }),
      prog));
  } else {
    const [tR, aR] = (layout === 'vinyl' || layout === 'cd') && !across ? [0.1, 0.075] : MEDIA_SIZES[layout]; // record or disc above the text: keep the text small
    const mode = ks.textFit || 'scroll';
    const lines = layout === 'text' ? 3 : layout === 'polaroid' ? 1 : 2;
    const sub = m.artist || m.album || m.player || '';
    const meta = h('div.m-meta', {},
      fitText(h('div.m-title', {}, m.title), { mode, maxR: tR, lines, minPx: 9 }),
      sub ? fitText(h(`div.m-artist${m.artist ? '' : '.m-source'}`, {}, sub), { mode: mode === 'wrap' ? 'shrink' : mode, maxR: aR, minPx: 8 }) : null);
    // the bar can sit between the two times: 1:23 ▬▬▬▬ 3:45
    const between = ks.progressLayout === 'between' && prog && times;
    const info = h('div.m-info', {}, meta, ...(between ? [h('div.m-times.m-inline', {}, h('span.m-t1'), prog, h('span.m-t2'))] : [prog, times]));
    if (layout === 'cover') root.append(cover(m, px), h('div.m-shade'), info);
    else if (layout === 'card') root.append(backdrop(m), h('div.m-card', {}, cover(m, px), info));
    else if (layout === 'stack') root.append(backdrop(m), h('div.m-stack', {}, cover(m, px), info));
    else if (layout === 'vinyl') {
      if (tiny) root.append(backdrop(m), vinyl(m, px));
      else root.append(backdrop(m), h(`div.m-row${across ? '' : '.col'}`, {}, vinyl(m, px), info));
    } else if (layout === 'cassette') {
      root.append(backdrop(m), h(`div.m-cass${tiny ? '.tiny' : ''}`, {},
        h('div.m-shell', {}, tiny ? null : h('div.m-paper', {}, meta), reels()), tiny ? null : times));
    }
    else if (layout === 'polaroid') {
      // a photo print, a little crooked, the song written underneath
      const tilt = ((hashStr(m.title || '') % 7) - 3) * 0.6;
      root.append(backdrop(m), h(`div.m-pola${tiny ? '.tiny' : ''}${across ? '.across' : ''}`, { style: { '--tilt': `${tilt}deg` } },
        h('div.m-photo', {}, cover(m, px)), tiny ? null : h('div.m-caption', {}, meta, prog)));
    } else if (layout === 'cd') {
      if (tiny) root.append(backdrop(m), cdDisc(m, px));
      else root.append(backdrop(m), h(`div.m-row${across ? '' : '.col'}`, {}, cdDisc(m, px), info));
    } else if (layout === 'radio') {
      // an old tuner: the station (the player) and a lamp, the dial, then the song on the glass
      if (!hasLen) root.style.setProperty('--p', ((hashStr(m.title || m.player || '') % 80) / 100 + 0.1).toFixed(2));
      root.append(h(`div.m-radio${tiny ? '.tiny' : ''}`, {},
        h('div.m-rhead', {}, h('i.m-lamp'), h('span.m-station', {}, (radio && m.album) || m.player || 'Radio'), h('span.m-band', {}, m.playing ? 'FM ST' : 'FM')),
        dial(), tiny ? null : meta));
    }
    else if (layout === 'terminal') {
      root.append(h('div.m-term', {},
        h('div.m-head', {}, h('span', {}, m.playing ? '> PLAYING' : '> PAUSED'), h('span.m-src', {}, m.player || '')), info));
    } else root.append(backdrop(m), h('div.m-scrim'), info);
    if (ind) root.append(ind);
  }
  // a live stream: a red badge (the time it's been live goes where a song's times would)
  if (live && !(radio && !hasLen && root.querySelector('.m-t1')) && !['hifi', 'terminal', 'radio', 'ticker'].includes(layout)) root.append(h('span.m-live', {}, 'LIVE'));
  tickKey(root, m);
  return root;
}

/** Progress bar and times for one media key (or its fresh element). */
function tickKey(el, m) {
  if (!m || m.empty) return;
  const root = el.classList.contains('m') ? el : el.querySelector('.m');
  const mode = root?.dataset.time;
  const pos = mediaPosition(m);
  const lcd = el.querySelector('.m-lcd b');
  const up = liveFor(m) ?? (m.live && !(m.length > 0) ? pos : null); // on the radio, how long this song has been on, if its length isn't known
  if (lcd) { // hi-fi counter: elapsed, or time left; streams without a length just count up (a live one, from when it went live)
    const txt = up != null ? fmtTime(up) : mode === 'remaining' && m.length > 0 ? `-${fmtTime(m.length - pos)}` : fmtTime(pos);
    lcd.textContent = txt;
    el.querySelector('.m-ghost').textContent = txt.replace(/\d/g, '8').replace('-', ' ');
  }
  if (up != null) { // live: viewers, and how long it's been on
    const t1 = el.querySelector('.m-t1');
    if (t1) {
      t1.textContent = Number.isFinite(m.viewers) ? `● ${fmtCount(m.viewers)}` : '● LIVE';
      el.querySelector('.m-t2').textContent = fmtTime(up);
    }
    return;
  }
  if (!(m.length > 0)) return;
  root?.style.setProperty('--p', Math.max(0, Math.min(1, pos / m.length)).toFixed(3));
  const bar = el.querySelector('.m-prog i');
  if (bar) bar.style.setProperty('--pp', Math.max(0, Math.min(1, pos / m.length)).toFixed(4));
  const t1 = el.querySelector('.m-t1');
  if (!t1) return;
  t1.textContent = fmtTime(pos);
  el.querySelector('.m-t2').textContent = mode === 'remaining' ? `−${fmtTime(m.length - pos)}` : fmtTime(m.length);
}

/** Keep media progress moving between server updates. */
export function tickMedia(root) {
  for (const el of root.querySelectorAll('.key.v-media')) {
    const m = S.states[el.dataset.id]?.media;
    if (m && (m.playing || m.live)) tickKey(el, m);
  }
}
