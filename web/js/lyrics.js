// Lyrics for the playing song, scrolling in time: on a key, and full screen.
// The key's state says which song it is ({ id, status }); the lines are fetched once and kept.
import { S, keyById } from './store.js';
import { api } from './api.js';
import { h, crtGlass } from './ui.js';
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

/** A scrolling block of lyrics that follows a key's song. */
export function lyricsView(keyId, settings = {}) {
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
  const pos = mediaPosition(st.media) + v.offset;
  if (v.data.status === 'plain') { // no timings: roll through evenly
    const f = st.media.length > 0 ? Math.min(1, Math.max(0, pos / st.media.length)) : 0;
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
    const sig = `${m.title}|${m.artist}|${m.art}`;
    if (sig === song) return;
    song = sig;
    head.replaceChildren(h('b', {}, m.title || ''), h('span', {}, m.artist || ''));
    back.replaceChildren(...(m.art ? [artImage(m.art, 'm-blur', 256)] : []), h('div.m-scrim'));
  }, 500);
  const key = (e) => { e.preventDefault(); e.stopPropagation(); root._close(); };
  root._close = () => { clearInterval(tick); document.removeEventListener('keydown', key, true); root.remove(); };
  root.addEventListener('click', root._close);
  document.addEventListener('keydown', key, true);
  document.body.append(root);
}
