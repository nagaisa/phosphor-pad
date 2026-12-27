// Canvas renderer for visualizer keys ("bars" view).
//
// Levels arrive as small binary frames, at the rate this device asked for (Settings → Device).
// Between frames the bars ease toward the latest levels on every screen refresh, so 20 frames a
// second from the server still moves smoothly at 60. Drawing only happens while something is
// actually moving, and a canvas is drawn at a resolution chosen per device (Sharp/Balanced/Fast).

import { prof, time } from './profiler.js';
import { devicePrefs, vizPixelRatio } from './prefs.js';

export const vizStats = { frames: 0, draws: 0 };

const byKey = new Map(); // key id -> canvas currently showing it
const last = new Map();  // key id -> latest { levels, peaks } (a rebuilt key starts from these)
const active = new Set(); // canvases still moving
let raf = 0;
let lastT = 0;

const sizeObserver = typeof ResizeObserver === 'function'
  ? new ResizeObserver((entries) => {
    for (const e of entries) {
      const v = e.target._viz;
      if (!v) continue;
      v.cssW = e.contentRect.width;
      v.cssH = e.contentRect.height;
      v.cache = null; // geometry and gradients depend on size
      v.redraw = true;
      active.add(e.target);
    }
    schedule();
  })
  : null;

function schedule() {
  if (!raf) raf = requestAnimationFrame(tick);
}

function tick(now) {
  raf = 0;
  const dt = lastT ? Math.min(100, now - lastT) : 16;
  lastT = now;
  // Ease toward the target: quick on the way up (beats feel punchy), a little softer down.
  const smooth = devicePrefs().vizSmooth;
  const up = smooth ? 1 - Math.exp(-dt / 22) : 1;
  const down = smooth ? 1 - Math.exp(-dt / 45) : 1;
  for (const c of active) {
    const v = c._viz;
    if (!c.isConnected || !v) { active.delete(c); continue; }
    let moving = false;
    if (v.target) {
      moving = ease(v.shown, v.target, up, down) | (v.peaks ? ease(v.shownPeaks, v.peaks, up, up) : 0);
    }
    if (moving || v.redraw) { if (prof.on) time('viz draw', () => draw(c)); else draw(c); vizStats.draws++; v.redraw = false; }
    if (!moving) active.delete(c);
  }
  if (active.size) schedule(); else lastT = 0;
}

function ease(shown, target, up, down) {
  let moving = false;
  for (let i = 0; i < shown.length; i++) {
    const d = target[i] - shown[i];
    if (d > 0.002 || d < -0.002) { shown[i] += d * (d > 0 ? up : down); moving = true; } else shown[i] = target[i];
  }
  return moving;
}

/** Create the canvas for a bars key. `look` = { style, color, custom }. */
export function createViz(look, keyId) {
  const canvas = document.createElement('canvas');
  canvas.className = 'k-viz-canvas';
  canvas._viz = { look, cssW: 0, cssH: 0, cache: null, target: null, shown: null, peaks: null, shownPeaks: null, redraw: true };
  sizeObserver?.observe(canvas);
  if (keyId) {
    byKey.set(keyId, canvas);
    const f = last.get(keyId);
    if (f) setTarget(canvas, f.levels, f.peaks, true);
  }
  return canvas;
}

function setTarget(canvas, levels, peaks, jump = false) {
  const v = canvas._viz;
  const n = levels.length;
  if (!v.shown || v.shown.length !== n || jump) { v.shown = Float32Array.from(levels); v.cache = null; v.redraw = true; }
  v.target = levels;
  if (peaks) {
    if (!v.shownPeaks || v.shownPeaks.length !== n || jump) v.shownPeaks = Float32Array.from(peaks);
    v.peaks = peaks;
  } else { v.peaks = null; v.shownPeaks = null; }
  if (!devicePrefs().vizSmooth) { v.shown.set(levels); if (peaks) v.shownPeaks.set(peaks); v.redraw = true; }
  active.add(canvas);
  schedule();
}

const toUnit = (arr, scale) => { const f = new Float32Array(arr.length); for (let i = 0; i < arr.length; i++) f[i] = Math.min(1, Math.max(0, arr[i] / scale)); return f; };

/** A binary frame from the server: levels and peaks as bytes 0–255. */
export function vizFrame(keyId, levels, peaks) {
  vizStats.frames++;
  const f = { levels: toUnit(levels, 255), peaks: peaks ? toUnit(peaks, 255) : null };
  last.set(keyId, f);
  const c = byKey.get(keyId);
  if (c?.isConnected) setTarget(c, f.levels, f.peaks);
  if (mirror?.keyId === keyId && mirror.canvas.isConnected) setTarget(mirror.canvas, f.levels, f.peaks);
}

/** A second, bigger view of a visualizer key (the idle screen). Goes away with its element. */
let mirror = null;
export function mirrorViz(look, keyId) {
  const canvas = createViz(look, null);
  mirror = { canvas, keyId };
  return canvas;
}

/** Levels from key state (plugins that send `bars` / `peaks` arrays 0–100). */
export function updateViz(canvas, bars, peaks) {
  if (!canvas._viz || !Array.isArray(bars) || !bars.length) return;
  setTarget(canvas, toUnit(bars, 100), Array.isArray(peaks) ? toUnit(peaks, 100) : null);
}

/** Quality changed (Settings → Device): redraw every visualizer at the new resolution. */
export function vizRefresh() {
  for (const c of byKey.values()) {
    if (!c.isConnected || !c._viz) continue;
    c._viz.cache = null; c._viz.redraw = true; active.add(c);
  }
  schedule();
}

// ── drawing ──

/** Resolve any CSS colour to [r, g, b] using a 1×1 canvas. */
let probe;
function rgb(color) {
  probe = probe || document.createElement('canvas').getContext('2d');
  probe.fillStyle = '#000';
  probe.fillStyle = color;
  const s = probe.fillStyle; // "#rrggbb" or "rgba(...)"
  if (s[0] === '#') return [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16));
  const m = s.match(/[\d.]+/g) || [0, 0, 0];
  return m.slice(0, 3).map(Number);
}
const css = ([r, g, b], k = 1) => `rgb(${Math.round(r * k)},${Math.round(g * k)},${Math.round(b * k)})`;

function stops(look, canvas, mirror) {
  if (look.color === 'heat') {
    return mirror
      ? [[0, '#ff4d5e'], [0.22, '#ffb020'], [0.5, '#22c55e'], [0.78, '#ffb020'], [1, '#ff4d5e']]
      : [[0, '#22c55e'], [0.35, '#a3e635'], [0.65, '#ffb020'], [0.92, '#ff4d5e']];
  }
  const base = rgb(look.color === 'custom' ? (look.custom || '#4cc9f0')
    : getComputedStyle(canvas).getPropertyValue('--accent').trim() || '#33ff66');
  return mirror ? [[0, css(base)], [0.5, css(base, 0.45)], [1, css(base)]] : [[0, css(base, 0.5)], [1, css(base)]];
}

function gradient(ctx, x0, y0, x1, y1, list) {
  const g = ctx.createLinearGradient(x0, y0, x1, y1);
  for (const [at, c] of list) g.addColorStop(at, c);
  return g;
}

/** Line width for the curve styles, from the key's size. */
const lw = (cache, dpr) => cache.lw || (cache.lw = Math.max(1.5 * dpr, cache.L * 0.022));

/** Rainbow along the bars (for curves, which are drawn in one stroke), made once per size. */
function across(v, ctx, W, H, tall, n) {
  if (v.cache.across) return v.cache.across;
  const g = tall ? ctx.createLinearGradient(0, 0, 0, H) : ctx.createLinearGradient(0, 0, W, 0);
  for (let i = 0; i < n; i++) g.addColorStop(i / Math.max(1, n - 1), `hsl(${Math.round((i / Math.max(1, n - 1)) * 280)} 95% 62%)`);
  v.cache.across = g;
  return g;
}

/** One VU meter: a cream face, an arc scale with a red end, and a needle at `lv` (0–1). */
function vuFace(ctx, x, y, w, h, lv, dpr, label) {
  const pad = Math.min(w, h) * 0.06;
  x += pad; y += pad; w -= pad * 2; h -= pad * 2;
  const r = Math.min(w, h) * 0.08;
  ctx.fillStyle = '#efe3c2'; ctx.beginPath(); ctx.roundRect(x, y, w, h, r); ctx.fill();
  const cx = x + w / 2; const cy = y + h * 1.05; const R = Math.min(h * 0.86, w * 0.62);
  const from = -Math.PI / 2 - 0.85; const to = -Math.PI / 2 + 0.85; const red = from + (to - from) * 0.72;
  ctx.lineWidth = Math.max(dpr, h * 0.025);
  ctx.strokeStyle = '#2a241a'; ctx.beginPath(); ctx.arc(cx, cy, R, from, red); ctx.stroke();
  ctx.strokeStyle = '#c8281e'; ctx.lineWidth = Math.max(2 * dpr, h * 0.05); ctx.beginPath(); ctx.arc(cx, cy, R, red, to); ctx.stroke();
  ctx.lineWidth = Math.max(dpr, h * 0.015);
  for (let i = 0; i <= 10; i++) {
    const a = from + ((to - from) * i) / 10; const l = i % 5 ? 0.06 : 0.11;
    ctx.strokeStyle = a > red ? '#c8281e' : '#2a241a';
    ctx.beginPath(); ctx.moveTo(cx + Math.cos(a) * R, cy + Math.sin(a) * R); ctx.lineTo(cx + Math.cos(a) * R * (1 - l), cy + Math.sin(a) * R * (1 - l)); ctx.stroke();
  }
  ctx.fillStyle = '#2a241a'; ctx.font = `700 ${Math.max(8 * dpr, h * 0.14)}px sans-serif`; ctx.textAlign = 'center';
  ctx.fillText(label, cx, y + h * 0.78);
  const a = from + (to - from) * Math.max(0, Math.min(1, lv));
  ctx.strokeStyle = '#111'; ctx.lineWidth = Math.max(dpr, h * 0.018); ctx.lineCap = 'round';
  ctx.beginPath(); ctx.moveTo(cx, cy); ctx.lineTo(cx + Math.cos(a) * R * 1.04, cy + Math.sin(a) * R * 1.04); ctx.stroke();
}

function draw(canvas) {
  const v = canvas._viz;
  const bars = v.shown;
  if (!bars || !v.cssW || !v.cssH) return;
  const n = bars.length;
  if (!n) return;
  const dpr = vizPixelRatio();
  const W = Math.max(1, Math.round(v.cssW * dpr));
  const H = Math.max(1, Math.round(v.cssH * dpr));
  if (canvas.width !== W || canvas.height !== H) { canvas.width = W; canvas.height = H; v.cache = null; }
  const ctx = canvas.getContext('2d');
  const style = v.look.style || 'bars';
  const mirror = style === 'mirror';

  if (!v.cache) {
    // Per-size work: slot geometry and gradients. Gradient runs along the bar axis.
    const tall = !!canvas.closest('.tall'); // key stood on end: bars grow left → right
    const along = tall ? [0, 0, W, 0] : [0, H, 0, 0];
    const L = tall ? W : H; const T = tall ? H : W;
    const fills = [];
    if (v.look.color === 'spectrum') {
      for (let i = 0; i < n; i++) {
        const hue = Math.round((i / Math.max(1, n - 1)) * 280);
        fills.push(gradient(ctx, ...along, mirror
          ? [[0, `hsl(${hue} 95% 66%)`], [0.5, `hsl(${hue} 85% 38%)`], [1, `hsl(${hue} 95% 66%)`]]
          : [[0, `hsl(${hue} 85% 42%)`], [1, `hsl(${hue} 95% 66%)`]]));
      }
    } else {
      const g = gradient(ctx, ...along, stops(v.look, canvas, mirror));
      for (let i = 0; i < n; i++) fills.push(g);
    }
    const keyMin = Math.min(W, H);
    const gap = Math.max(dpr, Math.min(keyMin * 0.014, (T / n) * 0.3));
    const slot = (T + gap) / n;
    v.cache = {
      tall, L, fills, gap, slot, thick: Math.max(1, slot - gap),
      seg: Math.max(2 * dpr, keyMin * 0.034), sgap: Math.max(dpr, keyMin * 0.013), pk: Math.max(2 * dpr, keyMin * 0.016),
      mask: null, dots: null, single: v.look.color !== 'spectrum',
    };
  }
  const { tall, L, fills, slot, thick, seg, sgap, pk, single } = v.cache;

  ctx.clearRect(0, 0, W, H);
  // rect along the bar: `from`/`len` measured from the bar's base (bottom, or left when tall)
  const rect = (i, from, len) => {
    const a = Math.round(i * slot);
    if (tall) ctx.fillRect(from, a, len, thick);
    else ctx.fillRect(a, H - from - len, thick, len);
  };
  if (single) ctx.fillStyle = fills[0]; // one fill for all bars: set it once

  if (style === 'vu') {
    // Needle meters on cream faces: one per half of the spectrum (low, high) when there's room, else one.
    const two = W > H * 1.5;
    const halves = two ? [bars.slice(0, Math.ceil(n / 2)), bars.slice(Math.ceil(n / 2))] : [bars];
    const fw = W / halves.length;
    halves.forEach((part, m) => {
      const lv = Math.min(1, (part.reduce((t, x) => t + x, 0) / Math.max(1, part.length)) * 1.6);
      vuFace(ctx, m * fw, 0, fw, H, lv, dpr, two ? (m ? 'HIGH' : 'LOW') : 'VU');
    });
  } else if (style === 'scope') {
    // An oscilloscope: a graticule and a trace built from the levels, drifting along.
    const acc = getComputedStyle(canvas).getPropertyValue('--accent').trim() || '#33ff66';
    ctx.strokeStyle = acc; ctx.globalAlpha = 0.16; ctx.lineWidth = dpr;
    ctx.beginPath();
    for (let i = 1; i < 10; i++) { const x = Math.round((W * i) / 10) + 0.5; ctx.moveTo(x, 0); ctx.lineTo(x, H); }
    for (let i = 1; i < 6; i++) { const y = Math.round((H * i) / 6) + 0.5; ctx.moveTo(0, y); ctx.lineTo(W, y); }
    ctx.stroke();
    ctx.globalAlpha = 0.32; ctx.beginPath(); ctx.moveTo(0, H / 2 + 0.5); ctx.lineTo(W, H / 2 + 0.5); ctx.stroke();
    ctx.globalAlpha = 1;
    const t = performance.now() / 1000; const harm = Math.min(n, 12);
    let total = 0; for (let i = 0; i < harm; i++) total += bars[i] || 0;
    const amp = (H * 0.42) * Math.min(1, total / Math.max(1, harm) * 2.2);
    ctx.beginPath();
    for (let x = 0; x <= W; x += Math.max(1, dpr)) {
      let y = 0;
      for (let i = 0; i < harm; i++) y += (bars[i] || 0) * Math.sin((x / W) * Math.PI * 2 * (i + 1) * 1.5 + t * (2 + i * 0.7) + i);
      y = (y / Math.max(0.001, total || 1)) * amp;
      if (x === 0) ctx.moveTo(x, H / 2 - y); else ctx.lineTo(x, H / 2 - y);
    }
    ctx.lineWidth = Math.max(1.5 * dpr, Math.min(W, H) * 0.014); ctx.lineJoin = 'round';
    ctx.shadowColor = acc; ctx.shadowBlur = 6 * dpr; ctx.strokeStyle = acc; ctx.stroke(); ctx.shadowBlur = 0;
  } else if (style === 'line' || style === 'mountain') {
    // A smooth curve through the tops of the bars: a glowing line, or a filled range of hills.
    const pts = [];
    for (let i = 0; i < n; i++) {
      const a = i * slot + thick / 2;
      const len = Math.max(0, bars[i]) * (L - lw(v.cache, dpr) * 2) + lw(v.cache, dpr);
      pts.push(tall ? [len, a] : [a, H - len]);
    }
    const start = tall ? [pts[0][0], 0] : [0, pts[0][1]];
    ctx.beginPath();
    if (style === 'mountain') { ctx.moveTo(0, tall ? 0 : H); ctx.lineTo(...start); } else ctx.moveTo(...start);
    for (let i = 0; i < n - 1; i++) {
      const [x0, y0] = pts[i]; const [x1, y1] = pts[i + 1];
      ctx.quadraticCurveTo(x0, y0, (x0 + x1) / 2, (y0 + y1) / 2);
    }
    const end = tall ? [pts[n - 1][0], H] : [W, pts[n - 1][1]];
    ctx.quadraticCurveTo(...pts[n - 1], ...end);
    const paint = single ? fills[0] : across(v, ctx, W, H, tall, n);
    if (style === 'mountain') {
      ctx.lineTo(...(tall ? [0, H] : [W, H]));
      ctx.closePath();
      ctx.globalAlpha = 0.55; ctx.fillStyle = paint; ctx.fill(); ctx.globalAlpha = 1;
    }
    ctx.lineWidth = lw(v.cache, dpr);
    ctx.lineJoin = 'round'; ctx.lineCap = 'round';
    ctx.strokeStyle = paint;
    ctx.stroke();
  } else if (style === 'circle') {
    // Spokes round a ring, mirrored left and right so the bass sits at the bottom.
    const cx = W / 2; const cy = H / 2;
    const R = Math.min(W, H) / 2;
    const r0 = R * 0.34; const room = R * 0.94 - r0;
    const spokes = n * 2;
    const width = Math.max(dpr, ((2 * Math.PI * r0) / spokes) * 0.62);
    ctx.lineWidth = width; ctx.lineCap = 'round';
    if (!v.cache.ring) {
      const g = ctx.createRadialGradient(cx, cy, r0, cx, cy, r0 + room);
      const st = v.look.color === 'spectrum' ? null : stops(v.look, canvas, false);
      if (st) for (const [at, c] of st) g.addColorStop(at, c);
      v.cache.ring = g;
    }
    const one = v.look.color !== 'spectrum';
    if (one) { ctx.strokeStyle = v.cache.ring; ctx.beginPath(); }
    for (let k = 0; k < spokes; k++) {
      const i = k < n ? k : spokes - 1 - k; // mirror
      const len = Math.max(0.03, bars[i]) * room;
      const ang = Math.PI / 2 + ((k + 0.5) / spokes) * Math.PI * 2;
      const c = Math.cos(ang); const sn = Math.sin(ang);
      if (!one) { ctx.strokeStyle = `hsl(${Math.round((i / Math.max(1, n - 1)) * 280)} 95% 62%)`; ctx.beginPath(); }
      ctx.moveTo(cx + c * r0, cy + sn * r0);
      ctx.lineTo(cx + c * (r0 + len), cy + sn * (r0 + len));
      if (!one) ctx.stroke();
    }
    if (one) ctx.stroke();
    ctx.globalAlpha = 0.35; ctx.lineWidth = Math.max(dpr, R * 0.02);
    ctx.strokeStyle = one ? v.cache.ring : 'rgba(255,255,255,.6)';
    ctx.beginPath(); ctx.arc(cx, cy, r0 * 0.86, 0, Math.PI * 2); ctx.stroke();
    ctx.globalAlpha = 1;
  } else if (style === 'outline') {
    // Hollow bars: a bright edge round a faint fill.
    const edge = Math.max(dpr, Math.min(thick * 0.14, 3 * dpr));
    for (let i = 0; i < n; i++) {
      const len = bars[i] * L;
      if (len < edge * 2) continue;
      if (!single) ctx.fillStyle = fills[i];
      ctx.globalAlpha = 0.18; rect(i, 0, len);
      ctx.globalAlpha = 1;
      const a = Math.round(i * slot);
      if (tall) { ctx.fillRect(0, a, len, edge); ctx.fillRect(0, a + thick - edge, len, edge); ctx.fillRect(len - edge, a, edge, thick); }
      else { ctx.fillRect(a, H - len, edge, len); ctx.fillRect(a + thick - edge, H - len, edge, len); ctx.fillRect(a, H - len, thick, edge); }
    }
  } else if (style === 'ascii') {
    // Character cells: each bar is a column of text rows filled with block glyphs, the top cell
    // only partly (in eighths), over a dim dot grid, like a terminal VU meter.
    const cell = Math.max(5 * dpr, Math.min(thick * 1.3, L / 4));
    const rows = Math.max(1, Math.floor(L / cell));
    const inner = cell * 0.82;
    if (!v.cache.dots) {
      const m = document.createElement('canvas');
      m.width = W; m.height = H;
      const mc = m.getContext('2d');
      mc.fillStyle = getComputedStyle(canvas).getPropertyValue('--accent').trim() || '#33ff66';
      const d = Math.max(dpr, thick * 0.16);
      for (let i = 0; i < n; i++) {
        const a = Math.round(i * slot) + thick / 2 - d / 2;
        for (let r = 0; r < rows; r++) {
          const c = r * cell + cell / 2 - d / 2;
          if (tall) mc.fillRect(c, a, d, d); else mc.fillRect(a, H - c - d, d, d);
        }
      }
      v.cache.dots = m;
    }
    ctx.globalAlpha = 0.22;
    ctx.drawImage(v.cache.dots, 0, 0);
    ctx.globalAlpha = 1;
    for (let i = 0; i < n; i++) {
      const eighths = Math.round(bars[i] * rows * 8);
      if (!eighths) continue;
      if (!single) ctx.fillStyle = fills[i];
      const full = eighths >> 3;
      for (let r = 0; r < full; r++) rect(i, r * cell, inner);
      const part = eighths & 7;
      if (part) rect(i, full * cell, (inner * part) / 8);
    }
  } else if (style === 'led' || style === 'dots') {
    // Every segment of every bar is in one cached mask, so a frame is: draw n solid bars, keep
    // only the parts inside segments (destination-in), then put the dim unlit grid behind them.
    const round = style === 'dots';
    const dot = Math.max(2 * dpr, Math.min(thick, Math.min(W, H) * 0.07)); // a dot as wide as its bar, up to a point
    const step = round ? dot * 1.3 : seg + sgap;
    const count = Math.max(1, Math.floor((L + (round ? dot * 0.3 : sgap)) / step));
    if (!v.cache.mask) {
      const m = document.createElement('canvas');
      m.width = W; m.height = H;
      const mc = m.getContext('2d');
      mc.fillStyle = '#fff';
      for (let i = 0; i < n; i++) {
        const a = Math.round(i * slot);
        for (let s = 0; s < count; s++) {
          if (round) { mc.beginPath(); const c = s * step + dot / 2; if (tall) mc.arc(c, a + thick / 2, dot / 2, 0, Math.PI * 2); else mc.arc(a + thick / 2, H - c, dot / 2, 0, Math.PI * 2); mc.fill(); }
          else if (tall) mc.fillRect(s * step, a, seg, thick); else mc.fillRect(a, H - s * step - seg, thick, seg);
        }
      }
      v.cache.mask = m;
    }
    for (let i = 0; i < n; i++) {
      const lit = Math.round(bars[i] * count);
      if (!lit) continue;
      if (!single) ctx.fillStyle = fills[i];
      rect(i, 0, lit * step);
    }
    ctx.globalCompositeOperation = 'destination-in';
    ctx.drawImage(v.cache.mask, 0, 0);
    ctx.globalCompositeOperation = 'destination-over';
    ctx.globalAlpha = 0.07;
    ctx.drawImage(v.cache.mask, 0, 0);
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = 'source-over';
  } else {
    for (let i = 0; i < n; i++) {
      const len = bars[i] * L;
      if (len < 0.5) continue;
      if (!single) ctx.fillStyle = fills[i];
      rect(i, mirror ? (L - len) / 2 : 0, len);
    }
  }

  const peaks = v.shownPeaks;
  if (peaks && !mirror && !['ascii', 'line', 'mountain', 'circle', 'vu', 'scope'].includes(style)) {
    ctx.fillStyle = 'rgba(255,255,255,0.85)';
    for (let i = 0; i < n; i++) {
      const p = peaks[i];
      if (p < 0.02) continue;
      rect(i, p * (L - pk), pk);
    }
  }
}
