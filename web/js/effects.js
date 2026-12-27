// What moves behind and around the live deck with the music and the look: the album cover as the
// background (and colours taken from it), the pulse with the beat, and the canvas backgrounds theme packs draw.
// main.js gives it the live deck's root (attachEffects) and is told when the cover's colours change the look.

import { viewTheme, setArtTint } from './looks.js';
import { S } from './store.js';
import { h } from './ui.js';
import { dither, artColors } from './dither.js';
import { saving } from './prefs.js';
import { time } from './profiler.js';
import { lum } from './color.js';
import { drawer } from './packs.js';
import { reportProblem } from './api.js';

let root = null;    // the live deck's root element; null while the editor is open
let tinted = null;  // called when colours from the cover start or stop changing the look
let tintKey = '';   // the cover colours in use ('' = none)

/** The live deck is on screen (its root), or gone (null). Starts each effect afresh. */
export function attachEffects(el) {
  root = el;
  ambientArt = null;
  moving = null;
  beatEl = null;
  stripsEl = null;
  syncBeat();
}

/** fn() runs when the cover's colours change the look (main.js puts the look on again and redraws). */
export function onArtTint(fn) { tinted = fn; }
/** Part of what decides the look on screen: the cover colours in use. */
export const artTintKey = () => tintKey;
/** Is the beat pulse on screen (so the deck asks the computer for its levels)? */
export const beatShown = () => !!beatEl || stripsMusic();
/** Is a cover showing behind the deck? */
export const hasAmbient = () => !!ambientArt;

/** The look changed: bring the effects in line with it. */
export function lookChanged() {
  const t = viewTheme();
  if (!tintKey && ambientArt && ['accent', 'both'].includes(t.artColor)) syncArtTint(ambientArt); // turned on with a cover already playing
  syncBeat();
  syncStrips();
  if (root) syncBackground();
}

// ── pulse with the music ──
// The computer sends three levels (bass, middle, treble) as frames for "__beat" while the look asks for it.
// They drive one layer's opacity and scale, so the deck itself isn't redrawn.
export const BEAT = '__beat';
let beatEl = null; let beatLast = 0;
const still = () => saving() || matchMedia('(prefers-reduced-motion: reduce)').matches;
export function syncBeat() {
  syncStrips();
  const want = !!root && viewTheme().beatGlow && !still();
  if (!want) { beatEl?.remove(); beatEl = null; return; }
  if (!beatEl || !beatEl.isConnected) { beatEl = h('div.beatfx', { 'aria-hidden': 'true' }); root.prepend(beatEl); }
}
export function onBeat(lv) {
  const bass = lv[0] / 255; const mid = lv[1] / 255; const high = lv[2] / 255;
  if (stripsMusic()) stripsBeat(bass, mid, high);
  if (!beatEl) return;
  const v = Math.min(1, bass * 0.75 + mid * 0.2 + high * 0.1);
  beatLast = performance.now();
  beatEl.style.opacity = (0.15 + v * 0.85).toFixed(3);
  beatEl.style.transform = `scale(${(1 + bass * 0.08).toFixed(3)})`;
}
setInterval(() => { // the music stopped
  if (performance.now() - beatLast < 1500) return;
  if (beatEl && beatEl.style.opacity !== '0') beatEl.style.opacity = '0';
  if (stripsEl?.classList.contains('beat')) { stripsEl.classList.remove('beat'); for (const b of stripsEl.children) b.style.removeProperty('--sl'); }
}, 1000);

// ── light strips ──
// Thin lines of light around the deck, in a few separate pieces like the lights on the back of some
// phones: two corner arcs, a bar down the right, a bar along the bottom and a dot. Dim when idle, they
// flash when a key is pressed and blink while an alert is up; with "music" they also follow the levels
// (bass on the arcs and the bottom bar, the middle on the right bar, treble on the dot).
// Still lit, but never moving, with the battery saver or reduced motion.
let stripsEl = null;
const STRIPS = ['tl', 'tr', 'r', 'b', 'dot'];
const stripsMode = () => (['press', 'music'].includes(viewTheme().strips) ? viewTheme().strips : 'off');
const stripsMusic = () => !!stripsEl && stripsMode() === 'music' && !still();
export function syncStrips() {
  const want = !!root && stripsMode() !== 'off';
  if (!want) { stripsEl?.remove(); stripsEl = null; return; }
  if (!stripsEl || !stripsEl.isConnected) {
    stripsEl = h('div.strips', { 'aria-hidden': 'true' }, STRIPS.map((k) => h(`i.st-${k}`)));
    root.append(stripsEl);
  }
  stripsEl.classList.toggle('still', still());
  stripsAlert();
}
function stripsBeat(bass, mid, high) {
  if (!stripsEl) return;
  beatLast = performance.now();
  stripsEl.classList.add('beat');
  const lv = { tl: bass, tr: bass * 0.7 + mid * 0.3, r: mid, b: bass, dot: high };
  for (const b of stripsEl.children) b.style.setProperty('--sl', Math.min(1, lv[b.className.slice(3)] * 1.3).toFixed(2));
}
/** A key was pressed: the strips flash once. */
export function stripsFlash() {
  if (!stripsEl || still()) return;
  stripsEl.classList.remove('flash'); void stripsEl.offsetWidth; stripsEl.classList.add('flash');
}
/** Blinks while an alert (or a preview of one) is on screen. */
function stripsAlert() {
  stripsEl?.classList.toggle('alert', !!document.querySelector('body > .al, body > .al-many'));
}
new MutationObserver(() => stripsAlert()).observe(document.body, { childList: true });

/** Ambient background: the cover of what's playing, blurred behind the deck. */
let ambientArt = null;
export function updateAmbient() { if (root) time('art background', updateAmbientNow); }
function updateAmbientNow() {
  let art = null;
  for (const st of Object.values(S.states)) {
    const m = st.media;
    if (m && !m.empty && m.art) { art = m.art; if (m.playing) break; }
  }
  if (art === ambientArt) return;
  ambientArt = art;
  syncArtTint(art);
  root.classList.toggle('has-ambient', !!art);
  if (!art) return;
  const t = viewTheme();
  const set = (src) => { if (root && ambientArt === art) root.style.setProperty('--ambient', `url("${src.replace(/"/g, '%22')}")`); };
  const style = t.artStyle || 'dither';
  if (style === 'dither' || style === 'mono') {
    dither(art, t.accent, style === 'mono' ? { size: 200, bg: t.background } : { size: 200, bg: t.background, levels: 4, color: 0.75 }).then(set).catch(() => set(art));
  } else set(art);
}

/** Colours from the album art, for looks that ask for them. */
function syncArtTint(art) {
  const want = ['accent', 'both'].includes(viewTheme().artColor) && art;
  if (!want) { if (tintKey) { tintKey = ''; setArtTint(null); tinted?.(); } return; }
  artColors(art, lum(viewTheme().background) > 0.5).then((c) => {
    if (ambientArt !== art || !c) return;
    tintKey = c.join(','); setArtTint(c); tinted?.();
  }).catch(() => {});
}

/** Moving backgrounds drawn on a canvas, from theme packs (docs/THEMEPACKS.md). */
let moving = null;
export function syncBackground() {
  const kind = viewTheme().bgStyle;
  const how = root && !still() ? drawer('bgStyle', kind) : null;
  if (moving && (moving.how !== how || !moving.canvas.isConnected)) { clearTimeout(moving.timer); moving.canvas.remove(); moving = null; }
  if (!how || moving) return;
  const canvas = h(`canvas.bg-canvas.${kind}`, { 'aria-hidden': 'true' });
  root.prepend(canvas);
  const me = { how, canvas, timer: 0, state: null };
  moving = me;
  const ctx = canvas.getContext('2d');
  // a timer rather than every screen refresh, so the device isn't woken more than it needs
  const tick = () => {
    if (moving !== me || !canvas.isConnected) { if (moving === me) moving = null; return; } // an older loop
    const hidden = document.hidden || document.documentElement.dataset.idle;
    me.timer = setTimeout(() => requestAnimationFrame(tick), hidden ? 1000 : how.every || 80);
    if (hidden) return;
    const W = canvas.clientWidth; const H = canvas.clientHeight;
    try {
      if (!me.state || canvas.width !== W || canvas.height !== H) { canvas.width = W; canvas.height = H; me.state = how.setup?.(ctx, W, H) || {}; }
      time(`${kind} background`, () => how.draw(ctx, W, H, viewTheme(), me.state));
    } catch (err) { clearTimeout(me.timer); reportProblem(`background ${kind}: ${err.message}`); }
  };
  tick();
}
