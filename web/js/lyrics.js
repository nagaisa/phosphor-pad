// Lyrics for the playing song, scrolling in time: on a key, and full screen.
// The key's state says which song it is ({ id, status }); the lines are fetched once and kept.
import { S, keyById } from './store.js';
import { api } from './api.js';
import { h, crtGlass, toast } from './ui.js';
import { icon } from './icons.js';
import { mediaPosition, artImage } from './keys.js';
import { livePicture, freezePicture, dancer } from './picture.js';

const songs = new Map(); // lyrics id → { status, lines } or a promise
const MESSAGE = { idle: 'Nothing playing', loading: 'Looking for lyrics…', none: 'No lyrics found', instrumental: '♪ Instrumental ♪', offline: 'Can’t reach the lyrics service' };

function load(id) {
  if (!songs.has(id)) {
    if (songs.size > 40) songs.delete(songs.keys().next().value);
    songs.set(id, api('GET', `/p/media/lyrics?id=${encodeURIComponent(id)}`).then((d) => { songs.set(id, d); return d; }, () => { songs.delete(id); return null; }));
  }
  return songs.get(id);
}

// Lyrics keys with the words turned off, on this device
const OFF = 'phosphor.lyricsOff';
let off = null;
const offKeys = () => { if (!off) { try { off = new Set(JSON.parse(localStorage.getItem(OFF)) || []); } catch { off = new Set(); } } return off; };
export const lyricsOff = (k) => k.settings?.toggle !== false && offKeys().has(k.id);

/** The small button on a Lyrics key that turns the words off and on. */
export function lyricsToggle(k, redraw) {
  const on = !lyricsOff(k);
  return h(`button.ly-tog${on ? '.on' : ''}`, { type: 'button', 'aria-pressed': String(on), 'aria-label': 'Live lyrics', title: on ? 'Turn live lyrics off' : 'Turn live lyrics on',
    onPointerdown: (e) => { if (S.mode !== 'studio') e.stopPropagation(); }, // not a press of the key
    onClick: (e) => {
      if (S.mode === 'studio') return;
      e.stopPropagation();
      const keys = offKeys();
      if (on) keys.add(k.id); else keys.delete(k.id);
      try { localStorage.setItem(OFF, JSON.stringify([...keys])); } catch { /* private mode: until the page closes */ }
      redraw();
    } }, icon('mic', 14));
}

// Moving the words for one song, on this device: by player, the song and how many seconds later they show.
const NUDGE = 'phosphor.lyricsNudge';
let nudges = {};
try { nudges = JSON.parse(sessionStorage.getItem(NUDGE)) || {}; } catch { /* private mode */ }
/** How much later the words show for what's playing. The next song starts from 0 again. */
function nudgeOf(m) {
  const n = m?.title && nudges[m.player || ''];
  if (!n) return 0;
  if (n.song !== m.title) { delete nudges[m.player || '']; return 0; }
  return n.by;
}
function setNudge(m, by) {
  if (!m?.title) return;
  nudges[m.player || ''] = { song: m.title, by: Math.max(-60, Math.min(60, Math.round(by * 2) / 2)) };
  try { sessionStorage.setItem(NUDGE, JSON.stringify(nudges)); } catch { /* until the page closes */ }
}

const media = (keyId) => S.states[keyId]?.media;
const quiet = (e) => { if (S.mode !== 'studio') e.stopPropagation(); }; // a button on the key: not a press of the key

/** − 0.5s +: the words earlier or later. `middle` is what a tap on the number does. */
function nudgeBar(keyId, { used = () => {}, middle, hint, ic } = {}) {
  const num = h('span', {});
  const val = h('button.ly-nv', { type: 'button' }, ic, num);
  const paint = () => {
    const by = nudgeOf(media(keyId)); const auto = media(keyId)?.delay;
    num.textContent = `${by > 0 ? '+' : by < 0 ? '−' : ''}${Math.abs(by).toFixed(1)}s`;
    val.title = `${auto ? `The radio is ${auto.measured ? '' : 'about '}${auto.seconds} s late; this comes on top. ` : ''}${hint}`;
  };
  const by = (d) => (e) => { e.stopPropagation(); const m = media(keyId); setNudge(m, d ? nudgeOf(m) + d : 0); paint(); used(); };
  val.onclick = middle ? (e) => { e.stopPropagation(); middle(); } : by(0);
  const bar = h('div.ly-nudge', { onPointerdown: quiet, onClick: (e) => e.stopPropagation() },
    h('button', { type: 'button', 'aria-label': 'Words earlier', title: 'Words earlier', onClick: by(-0.5) }, '−'), val,
    h('button', { type: 'button', 'aria-label': 'Words later', title: 'Words later', onClick: by(0.5) }, '+'));
  paint();
  return bar;
}

/** The clock button on a Lyrics key: − and + come up beside it; the clock again, or some seconds without a tap, closes them. */
export function lyricsTiming(keyId) {
  const root = h('div.ly-time');
  let timer = 0;
  const close = () => { clearTimeout(timer); root.replaceChildren(clock); };
  const stay = () => { clearTimeout(timer); timer = setTimeout(close, 6000); };
  const clock = h('button.ly-tog.on', { type: 'button', 'aria-label': 'Lyrics timing', title: 'Move the words earlier or later for this song', onPointerdown: quiet,
    onClick: (e) => { if (S.mode === 'studio') return; e.stopPropagation(); root.replaceChildren(nudgeBar(keyId, { used: stay, middle: close, hint: 'Tap to close', ic: icon('clock', 12) })); stay(); } }, icon('clock', 14));
  root.append(clock);
  return root;
}

/** On the radio, when the station has words of its own: the button that changes between those and the usual ones (LRCLIB).
 *  Null otherwise. The choice is the Media plugin's, so every Lyrics key and device follows. */
export function lyricsSource(keyId) {
  const from = S.states[keyId]?.lyrics?.source;
  if (!from) return null;
  const station = from === 'station';
  return h('button.ly-tog.ly-src.on', { type: 'button', 'aria-label': 'Lyrics source', title: station ? 'Words from the station. Change to LRCLIB' : 'Words from LRCLIB. Change to the station’s own',
    onPointerdown: (e) => { if (S.mode !== 'studio') e.stopPropagation(); },
    onClick: async (e) => {
      if (S.mode === 'studio') return;
      e.stopPropagation();
      const b = e.currentTarget; b.disabled = true;
      try {
        await api('PUT', '/api/plugins/media/settings', { settings: { radio_lyrics: station ? 'search' : 'station' } });
        toast(station ? 'Lyrics from LRCLIB' : 'Lyrics from the station');
      } catch (err) { toast(err.message, 'error'); }
      b.disabled = false;
    } }, icon(station ? 'radio' : 'globe', 14));
}

/** A scrolling block of lyrics that follows a key's song. */
export function lyricsView(keyId, settings = {}) {
  const k = settings.size === 'full' ? null : keyById(keyId);
  if (k && lyricsOff(k)) {
    const m = S.states[keyId]?.media || {};
    return h(`div.ly.ly-${settings.size || 'm'}.ly-song`, {}, h('p.now', {}, m.empty || !m.title ? MESSAGE.idle : m.title), m.artist && !m.empty ? h('p', {}, m.artist) : null);
  }
  const col = h('div.ly-col');
  const el = h(`div.ly.ly-${settings.size || 'm'}${settings.align === 'left' ? '.left' : ''}`, {}, col);
  el._ly = { keyId, col, settings, offset: Number(settings.offset) || 0, sig: null, data: null, at: -2, h: 0, fill: null };
  step(el);
  schedule();
  return el;
}

/** A song is loaded but paused (with nothing playing at all, a GIF keeps moving). */
const songPaused = (st) => !!st.media && !st.media.empty && !!st.media.title && !st.media.playing;

function step(el) {
  const v = el._ly;
  const st = S.states[v.keyId] || {};
  const ly = st.lyrics || { status: 'idle' };
  const sig = `${ly.id}|${ly.status}`;
  if (v.sig !== sig) {
    v.sig = sig; v.data = null; v.at = -2;
    const msg = MESSAGE[ly.status];
    v.col.classList.toggle('note', !!msg);
    v.col.style.transform = '';
    v.col.replaceChildren(h('p', {}, msg || '…'));
    // no words: a little dancer, or the key's own picture / GIF, with the message under it
    v.fill?.remove(); v.fill = null;
    const s = v.settings;
    if (msg && ly.status !== 'loading' && (s.empty === 'dancer' || (s.empty === 'gif' && s.gif))) {
      v.fill = h('div.ly-fill', {}, s.empty === 'gif' ? livePicture(s.gif, s.gif_style, 128, 'ly-gif') : dancer(s.dancer), h('p.ly-cap', {}, msg));
      el.append(v.fill);
      freezePicture(v.fill.querySelector('.pic-live'), songPaused(st));
    }
    el.classList.toggle('has-fill', !!v.fill);
    if (!msg) {
      Promise.resolve(load(ly.id)).then((d) => {
        if (!d || v.sig !== sig) { if (!d) v.sig = null; return; }
        v.data = d; v.at = -2;
        v.col.replaceChildren(...d.lines.map((l) => h('p', {}, (d.status === 'synced' ? l[1] : l) || '♪')));
      });
    }
  }
  // dancers dance while the music plays; GIFs stop only while a song is paused
  const playing = !!st.media?.playing;
  if (el.classList.contains('playing') !== playing) el.classList.toggle('playing', playing);
  const paused = songPaused(st);
  if (v.paused !== paused) { v.paused = paused; freezePicture(v.fill?.querySelector('.pic-live'), paused); }
  if (!v.data || !st.media) return;
  const H = el.clientHeight;
  const pos = mediaPosition(st.media) + v.offset - nudgeOf(st.media);
  if (v.data.status === 'plain') { // no timings: roll through evenly
    const len = st.media.length > 0 ? st.media.length : v.data.length; // live radio doesn't say: go by the song's usual length
    const f = len > 0 ? Math.min(1, Math.max(0, pos / len)) : 0;
    v.col.style.transform = `translateY(${(-f * Math.max(0, v.col.scrollHeight - H)).toFixed(1)}px)`;
    return;
  }
  let i = -1;
  const lines = v.data.lines;
  while (i + 1 < lines.length && lines[i + 1][0] <= pos + 0.15) i++;
  if (i === v.at && H === v.h) return;
  v.col.children[v.at]?.classList.remove('now');
  v.at = i; v.h = H;
  const p = v.col.children[Math.max(0, i)];
  if (i >= 0) p.classList.add('now');
  if (p) v.col.style.transform = `translateY(${(H / 2 - p.offsetTop - p.offsetHeight / 2).toFixed(1)}px)`;
}

let timer = 0;
function schedule() {
  if (timer) return;
  timer = setInterval(() => {
    const all = document.querySelectorAll('.ly');
    if (!all.length) { clearInterval(timer); timer = 0; return; }
    for (const el of all) if (el._ly) step(el);
  }, 150);
}

/** Full-screen lyrics for a Lyrics key. Tap or press a key to close. */
export function openLyrics(keyId) {
  document.querySelector('.ly-full')?._close();
  const k = keyById(keyId);
  if (!k) return;
  const head = h('div.ly-head');
  const back = h('div.ly-back');
  // its own CRT glass (scanlines, curve): it sits above the deck's
  const root = h('div.ly-full', { role: 'dialog', 'aria-label': 'Lyrics' }, back, lyricsView(keyId, { ...k.settings, size: 'full' }), head, crtGlass());
  let song = null;
  const tick = setInterval(() => {
    const m = S.states[keyId]?.media || {};
    const from = S.states[keyId]?.lyrics?.source;
    const sig = `${m.title}|${m.artist}|${m.art}|${from}`;
    if (sig === song) return;
    song = sig;
    head.replaceChildren(h('b', {}, m.title || ''), h('span', {}, m.artist || ''), nudgeBar(keyId, { hint: 'Tap for 0' }), ...(from ? [lyricsSource(keyId)] : []));
    back.replaceChildren(...(m.art ? [artImage(m.art, 'm-blur', 256)] : []), h('div.m-scrim'));
  }, 500);
  const key = (e) => { e.preventDefault(); e.stopPropagation(); root._close(); };
  root._close = () => { clearInterval(tick); document.removeEventListener('keydown', key, true); root.remove(); };
  root.addEventListener('click', root._close);
  document.addEventListener('keydown', key, true);
  document.body.append(root);
}
