// Pictures that may move (an uploaded GIF), drawn in an album art style, and little dancing
// creatures: for the Lyrics key when a song has no words.
//
// A GIF's frames are decoded here (gif.js) and played into a canvas, filtered frame by frame in the
// pixel styles (dither / mono), tinted or left in colour otherwise.

import { viewTheme } from './looks.js';
import { S } from './store.js';
import { h } from './ui.js';
import { phosphorColors, rgbOf } from './dither.js';
import { ditherPixels, fit } from './workers/dither-core.js';
import { saving } from './prefs.js';
import { decodeGif, gifPlayer } from './gif.js';
import { reportProblem } from './api.js';
import { define, drawer } from './packs.js';

const live = new Set(); // pictures being redrawn
let timer = 0;

function tick() {
  const now = performance.now();
  for (const p of live) {
    if (!p.cv.isConnected) { live.delete(p); p.release(); continue; }
    p.tick(now);
  }
  if (!live.size) { clearInterval(timer); timer = 0; }
}

/** A picture (an upload, maybe an animated GIF) in a style: 'theme' (Look → Album art), 'dither',
 *  'mono', 'tint' or 'color'. `size` is the long side of the pixel styles, in picture pixels.
 *  A GIF's frames are decoded here (see gif.js) and played into a canvas in every style, so it
 *  moves the same on every browser and can pause with the music. */
export function livePicture(src, style = 'theme', size = 80, cls = 'pic') {
  const want = style === 'theme' || !style ? (viewTheme().artStyle || 'dither') : style;
  const pixels = want === 'dither' || want === 'mono';
  const cv = h(`canvas.${cls}.art-${pixels ? 'dither' : want}`);
  const wrap = h(`div.pic-live.${cls}-wrap${pixels ? '' : '.smooth'}`, {}, cv);
  const { fg, bg } = phosphorColors();
  const F = rgbOf(fg); const B = rgbOf(bg);
  const opts = want === 'mono' ? { levels: 2 } : { levels: 4, color: 0.75, colorLevels: 4 };
  const ctx = cv.getContext('2d', { willReadFrequently: pixels });
  let source = null; // an <img> (still) or a GIF player's canvas
  let player = null;
  // when drawing doesn't work here (iPads give up on canvases once too much canvas memory is in
  // use), the browser's own <img> takes over: still moving, just without pausing or pixel filters
  const fallback = (why) => {
    reportProblem(`picture ${src.split('/').pop()} (${want}): ${why}; showing it as a plain image`);
    live.delete(p); p.release();
    if (wrap.isConnected || cv.parentNode) cv.replaceWith(h(`img.${cls}.art-${pixels ? 'tint' : want}`, { src, alt: '', draggable: 'false' }));
  };
  const p = {
    cv,
    frozen: false,
    failed: false,
    /** Give the canvases' memory back now (Safari is slow to on its own). */
    release() {
      cv.width = 0; cv.height = 0;
      if (player) { player.canvas.width = 0; player.canvas.height = 0; player = null; }
    },
    draw() {
      if (!source || document.hidden) return;
      const sw = source.naturalWidth || source.width, sh = source.naturalHeight || source.height;
      if (!sw) return;
      // pixel styles: small and chunky; colour and tint: the GIF's own size (within reason)
      const [w, hgt] = fit(sw, sh, pixels ? size : Math.min(480, Math.max(sw, sh)));
      if (cv.width !== w || cv.height !== hgt) { cv.width = w; cv.height = hgt; }
      try {
        ctx.clearRect(0, 0, w, hgt);
        ctx.drawImage(source, 0, 0, w, hgt);
        if (!pixels) return;
        const d = ctx.getImageData(0, 0, w, hgt);
        ditherPixels(d.data, w, hgt, F, B, opts);
        ctx.putImageData(d, 0, 0);
      } catch (err) { if (!p.failed) { p.failed = true; fallback(`can't draw (${err.message})`); } }
    },
    tick(now) {
      if (player && !p.frozen && !document.hidden && player.step(now)) p.draw();
    },
  };
  wrap._pic = p;
  if (!ctx) { setTimeout(() => fallback('no canvas available'), 0); return wrap; }
  (async () => {
    try {
      const r = await fetch(src);
      if (!r.ok) throw new Error(`download failed (${r.status})`);
      const buf = await r.arrayBuffer();
      const gif = decodeGif(buf);
      if (gif && gif.frames.length > 1) {
        player = gifPlayer(gif);
        source = player.canvas;
        player.step(performance.now()); p.draw();
        if (p.failed) return;
        // nothing came out (a canvas the browser quietly refused): fall back
        if (!cv.width || !cv.height) { fallback(`canvas stayed empty (${gif.width}x${gif.height})`); return; }
        live.add(p);
        // fewer frames with battery saver on
        if (!timer) timer = setInterval(tick, saving() ? 80 : 30);
        return;
      }
    } catch (err) {
      if (!p.failed) reportProblem(`picture ${src.split('/').pop()}: ${err.message}`); // the browser's own decoding takes over below
    }
    if (p.failed) return;
    // a still picture: in colour or tint the browser can show it as it is
    if (!pixels) {
      cv.replaceWith(h(`img.${cls}.art-${want}`, { src, alt: '', draggable: 'false' }));
      return;
    }
    const img = new Image();
    img.onload = () => { source = img; p.draw(); };
    img.src = src;
  })();
  return wrap;
}

/** Stop (or restart) a live picture's frames, e.g. while the music is paused. */
export function freezePicture(el, frozen) {
  if (el?._pic) el._pic.frozen = frozen;
}

// ───────────────────────── dancers ─────────────────────────

// Two frames each, as rows of pixels ('#' filled, 'o' a second shade for eyes and details).
const DANCERS = {
  blob: {
    label: 'Blob',
    frames: [[
      '.....######.....',
      '...##########...',
      '..############..',
      '.###oo####oo###.',
      '.###oo####oo###.',
      '################',
      '#.############.#',
      '#.####oooo####.#',
      '..############..',
      '...##########...',
      '....##....##....',
      '...###....###...',
    ], [
      '................',
      '.....######.....',
      '...##########...',
      '#.###oo##oo###.#',
      '#.###oo##oo###.#',
      '.##############.',
      '..############..',
      '..####oooo####..',
      '..############..',
      '...##########...',
      '...###....##....',
      '..###.....###...',
    ]],
  },
  bot: {
    label: 'Robot',
    frames: [[
      '.......##.......',
      '.......oo.......',
      '...##########...',
      '...#oo####oo#...',
      '...#oo####oo#...',
      '...##########...',
      '...###oooo###...',
      '#....######....#',
      '##.##########.##',
      '.#############..',
      '...##########...',
      '....###..###....',
      '....##....##....',
    ], [
      '........##......',
      '........oo......',
      '...##########...',
      '...#oo####oo#...',
      '...#oo####oo#...',
      '...##########...',
      '...####oo####...',
      '.....######.....',
      '.###########....',
      '##############.#',
      '...##########.##',
      '...###....###...',
      '...##......##...',
    ]],
  },
  ghost: {
    label: 'Ghost',
    frames: [[
      '.....######.....',
      '...##########...',
      '..############..',
      '.##oo######oo##.',
      '.##oo######oo##.',
      '################',
      '#######oo#######',
      '################',
      '################',
      '################',
      '##.###.##.###.##',
      '#...#...#...#..#',
    ], [
      '.....######.....',
      '...##########...',
      '..############..',
      '.###oo####oo###.',
      '.###oo####oo###.',
      '################',
      '######oooo######',
      '################',
      '################',
      '################',
      '.###.##.###.##.#',
      '..#...#...#...#.',
    ]],
  },
};

define('dancer', Object.entries(DANCERS).map(([value, d]) => ({ value, label: d.label })));

const svgOf = (rows) => {
  const out = [];
  rows.forEach((r, y) => [...r].forEach((c, x) => { if (c !== '.') out.push(`<rect x="${x}" y="${y}" width="1.02" height="1.02" class="${c === 'o' ? 'dz-o' : 'dz-f'}"/>`); }));
  return out.join('');
};

/** A little creature that dances while music plays (and dozes while it doesn't). */
export function dancer(kind = 'blob') {
  const drawn = drawer('dancer', kind)?.();
  if (drawn) return drawn;
  const d = DANCERS[kind] || DANCERS.blob;
  const H = Math.max(...d.frames.map((f) => f.length));
  const el = h(`div.dancer.dz-${kind}`, { 'aria-hidden': 'true' });
  el.innerHTML = `<svg viewBox="0 -1 16 ${H + 2}" shape-rendering="crispEdges">${d.frames.map((f, i) => `<g class="dz-fr dz-fr${i}">${svgOf(f)}</g>`).join('')}</svg><i class="dz-z">z</i><i class="dz-z">z</i><i class="dz-floor"></i>`;
  return el;
}
