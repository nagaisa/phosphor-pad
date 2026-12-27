// Ordered (Bayer) dithering: turns album art into two-tone phosphor pixels, like an old monochrome
// monitor. Results are cached per image, colour and size, so a cover is only processed once.
// The work happens in a worker where the browser allows it.

import { ditherPixels, fit } from './workers/dither-core.js';

const cache = new Map(); // key -> Promise<dataURL>
const MAX = 40;

export function rgbOf(color) {
  const c = document.createElement('canvas').getContext('2d');
  c.fillStyle = '#000';
  c.fillStyle = color;
  const s = c.fillStyle;
  if (s[0] === '#') return [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16));
  return (s.match(/[\d.]+/g) || [0, 0, 0]).slice(0, 3).map(Number);
}

function load(src) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('image failed'));
    img.src = src;
  });
}

/**
 * Dither `src` at `size` pixels on the long side. Resolves to a PNG data URL (draw it with
 * `image-rendering: pixelated` so the pixels stay crisp when scaled up).
 *   color 0   → two-tone: `fg` phosphor on `bg`
 *   color 0–1 → a retro colour palette (`colorLevels` steps per channel) blended with the phosphor tone
 */
export function dither(src, fg, { size = 96, bg = '#000000', levels = 2, color = 0, colorLevels = 4 } = {}) {
  const key = `${src}|${fg}|${bg}|${size}|${levels}|${color}|${colorLevels}`;
  if (cache.has(key)) return cache.get(key);
  const F = rgbOf(fg); const B = rgbOf(bg); const opts = { levels, color, colorLevels };
  const job = inWorker(src, size, F, B, opts).catch(() => onPage(src, size, F, B, opts));
  cache.set(key, job);
  job.catch(() => cache.delete(key));
  if (cache.size > MAX) cache.delete(cache.keys().next().value);
  return job;
}

// ── in a worker, so the deck keeps moving while a cover is worked on ──
let worker = null; let seq = 0;
const waiting = new Map();
function inWorker(src, size, F, B, opts) {
  if (worker === false || typeof OffscreenCanvas === 'undefined' || typeof Worker === 'undefined') return Promise.reject(new Error('no worker'));
  if (!worker) {
    try {
      worker = new Worker(new URL('./workers/dither.js', import.meta.url), { type: 'module' });
      worker.onmessage = ({ data }) => { const w = waiting.get(data.id); waiting.delete(data.id); if (w) (data.blob ? w.ok(data.blob) : w.fail(new Error(data.error))); };
      worker.onerror = () => { worker = false; for (const w of waiting.values()) w.fail(new Error('worker failed')); waiting.clear(); };
    } catch { worker = false; return Promise.reject(new Error('no worker')); }
  }
  const id = ++seq;
  const abs = new URL(src, location.href).href;
  return new Promise((ok, fail) => { waiting.set(id, { ok, fail }); worker.postMessage({ id, src: abs, size, F, B, opts }); })
    .then((blob) => new Promise((ok, fail) => { const r = new FileReader(); r.onload = () => ok(r.result); r.onerror = fail; r.readAsDataURL(blob); }));
}

// ── on the page: browsers without OffscreenCanvas in workers ──
async function onPage(src, size, F, B, opts) {
  const img = await load(src);
  const [w, hgt] = fit(img.naturalWidth, img.naturalHeight, size);
  const cv = document.createElement('canvas');
  cv.width = w; cv.height = hgt;
  const ctx = cv.getContext('2d', { willReadFrequently: true });
  ctx.drawImage(img, 0, 0, w, hgt);
  const data = ctx.getImageData(0, 0, w, hgt);
  ditherPixels(data.data, w, hgt, F, B, opts);
  ctx.putImageData(data, 0, 0);
  return cv.toDataURL('image/png');
}

/** Current phosphor colours from the page's CSS variables. */
export function phosphorColors() {
  const cs = getComputedStyle(document.documentElement);
  return { fg: cs.getPropertyValue('--accent').trim() || '#33ff66', bg: cs.getPropertyValue('--bg').trim() || '#000000' };
}

/** Two colours from a cover for the deck to glow in: the strongest hue, and a second one at least a little
 *  apart from it. Brightened for a dark screen, or darkened (`light`) for a paper one. Cached per cover. */
const tints = new Map();
export function artColors(src, light = false) {
  const key = `${src}|${light}`;
  if (!tints.has(key)) {
    const job = load(src).then((img) => {
      const N = 32;
      const cv = document.createElement('canvas'); cv.width = N; cv.height = N;
      const ctx = cv.getContext('2d', { willReadFrequently: true });
      ctx.drawImage(img, 0, 0, N, N);
      const px = ctx.getImageData(0, 0, N, N).data;
      const bins = Array.from({ length: 24 }, () => ({ w: 0, h: 0, s: 0 }));
      for (let i = 0; i < px.length; i += 4) {
        const [hh, ss, vv] = hsv(px[i], px[i + 1], px[i + 2]);
        if (vv < 0.15 || ss < 0.18) continue; // greys say nothing about the colour
        const w = ss * ss * vv; const b = bins[Math.floor(hh * 24) % 24];
        b.w += w; b.h += hh * w; b.s += ss * w;
      }
      const ranked = bins.map((b, i) => ({ ...b, i })).filter((b) => b.w > 0).sort((a, b) => b.w - a.w);
      if (!ranked.length) return null; // a black and white cover: keep the look's own colours
      const first = ranked[0];
      const apart = (b) => Math.min(Math.abs(b.i - first.i), 24 - Math.abs(b.i - first.i)) >= 3;
      const second = ranked.find((b) => apart(b) && b.w > first.w * 0.08) || { h: ((first.h / first.w) + 0.5) % 1, s: first.s, w: 1 };
      const pick = (b) => hex(b.h / b.w, Math.max(0.55, Math.min(1, b.s / b.w + 0.15)), light ? 0.42 : 1);
      return [pick(first), pick(second)];
    });
    tints.set(key, job);
    job.catch(() => tints.delete(key));
    if (tints.size > MAX) tints.delete(tints.keys().next().value);
  }
  return tints.get(key);
}
function hsv(r, g, b) {
  r /= 255; g /= 255; b /= 255;
  const mx = Math.max(r, g, b); const mn = Math.min(r, g, b); const d = mx - mn;
  let hh = 0;
  if (d) hh = mx === r ? ((g - b) / d + 6) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [hh / 6, mx ? d / mx : 0, mx];
}
function hex(hh, ss, vv) {
  const f = (n) => { const k = (n + hh * 6) % 6; return vv - vv * ss * Math.max(0, Math.min(k, 4 - k, 1)); };
  return `#${[f(5), f(3), f(1)].map((x) => Math.round(x * 255).toString(16).padStart(2, '0')).join('')}`;
}
