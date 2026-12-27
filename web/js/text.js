// Auto-sizing and rolling text for key labels.
//
//   fitText(el, { mode, maxR, minPx, lines, size, roll })
//
// mode   'shrink' – largest size that fits on up to `lines` lines (never below minR × full size);
//                   a one-line label that still doesn't fit rolls, a multi-line one gets an ellipsis
//        'scroll' – one line; shrinks a little (to 75%) and rolls (marquee) if it still doesn't fit
//        'wrap'   – full size, wrapped onto up to `lines` lines, ellipsis after that
// maxR   largest font size as a fraction of the key's shorter side (so text scales with the key)
// minR   smallest size as a fraction of the largest (default 0.5), so text never becomes unreadable
// size   fixed font size in px (overrides maxR/minPx)
// roll   false to never roll (e.g. clocks): ellipsis instead
//
// Fitting needs the element on screen to measure it, so it's batched into the next animation frame,
// and redone when the key changes size. Unchanged text in an unchanged box is never measured twice.

import { time } from './profiler.js';

const queue = new Set();
let scheduled = false;
const reduceMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)');

const resize = typeof ResizeObserver === 'function'
  ? new ResizeObserver((entries) => {
    for (const e of entries) for (const t of e.target._fits || []) if (t.isConnected) queue.add(t);
    schedule();
  })
  : null;

function schedule() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(() => {
    scheduled = false;
    const items = [...queue];
    queue.clear();
    time('fit text', () => {
      textScale = null; // read once per batch: it costs a style lookup
      for (const el of items) if (el.isConnected) fit(el);
    });
  });
}

export function fitText(el, opts) {
  el._fitOpts = opts;
  el._text = el.textContent;
  el.dataset.fit = '';
  queue.add(el);
  schedule();
  return el;
}

/** Called after a key's element is (re)built so its fit targets follow its size. */
export function watchKey(keyEl) {
  const targets = keyEl.querySelectorAll('[data-fit]');
  keyEl._fits = new Set(targets);
  if (targets.length && resize && !keyEl._watched) { resize.observe(keyEl); keyEl._watched = true; }
}

// Exact (sub-pixel) width of the text. scrollWidth is rounded to whole pixels, so text that is
// 0.4px too wide would "fit" by scrollWidth yet still be cut off with an ellipsis.
const range = document.createRange();
function overflows(el) {
  range.selectNodeContents(el);
  const cs = getComputedStyle(el);
  const box = el.getBoundingClientRect().width - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
  return range.getBoundingClientRect().width > box - 0.5;
}

let textScale = null;
function scale() {
  if (textScale == null) {
    const v = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--text-scale'));
    textScale = Number.isFinite(v) && v > 0 ? v : 1;
  }
  return textScale;
}

// Sizes found before, by the text's shape: keys like CPU meters get new text every second ("23%" → "24%"),
// and a key's update rebuilds its labels, so without this each tick searched for the size all over again
// (about eight measurements, each making the browser lay out the page). Digits count as alike.
const known = new Map();
const shapeOf = (text) => text.replace(/[0-9]/g, '0');

function fit(el) {
  const o = el._fitOpts;
  const key = el.closest('.key') || el.parentElement;
  const base = Math.min(key.clientWidth, key.clientHeight);
  const text = el._text ?? '';
  const mode = o.mode || 'shrink';
  const sig = `${text}|${base}|${el.parentElement.clientWidth}|${mode}|${o.size || ''}|${scale()}`;
  if (el._fitSig === sig) return;
  el._fitSig = sig;

  // Back to plain text before measuring.
  el.classList.remove('rolling');
  if (el.firstElementChild?.classList.contains('roll')) el.textContent = text;
  if (!text || !base) return;

  const s = scale();
  const lines = o.lines || 1;
  const max = Math.max(6, o.size ? o.size : base * (o.maxR || 0.14) * s);
  const floorR = mode === 'scroll' ? 0.75 : (o.minR ?? 0.5);
  const min = o.size ? max : Math.min(max, Math.max((o.minPx || 9) * Math.min(1.15, s), max * floorR));
  const wrap = mode === 'wrap' || (mode === 'shrink' && lines > 1);
  el.classList.toggle('fit-wrap', wrap);
  el.classList.toggle('fit-line', !wrap);
  if (wrap) el.style.setProperty('--lines', lines);

  const fits = (px) => {
    el.style.fontSize = `${px}px`;
    if (!wrap) return !overflows(el);
    if (el.scrollWidth > el.clientWidth + 1) return false; // a single word wider than the box
    const lh = parseFloat(getComputedStyle(el).lineHeight) || px * 1.15;
    return el.scrollHeight <= lh * lines + 1;
  };

  const memo = `${shapeOf(text)}|${base}|${el.parentElement.clientWidth}|${mode}|${o.size || ''}|${s}|${lines}|${o.maxR || ''}|${o.minPx || ''}|${o.minR ?? ''}|${el.className}`;
  const seen = known.get(memo);
  // one measurement to confirm (digits aren't the same width in every font); otherwise search as usual
  if (seen != null && fits(seen)) { el.style.fontSize = `${seen}px`; return; }

  let size = max;
  if (mode !== 'wrap' && !fits(max)) {
    // Largest size that fits, by binary search (≈6 measurements).
    let lo = min; let hi = max;
    if (!fits(lo)) size = lo;
    else {
      while (hi - lo > 0.5) { const mid = (lo + hi) / 2; if (fits(mid)) lo = mid; else hi = mid; }
      size = lo;
    }
  }
  el.style.fontSize = `${Math.floor(size * 2) / 2}px`;
  const remember = () => { if (known.size > 600) known.clear(); known.set(memo, Math.floor(size * 2) / 2); };

  if (wrap || o.roll === false || reduceMotion?.matches) { remember(); return; } // ellipsis / clamp handles overflow
  if (!overflows(el)) { remember(); return; }

  const speed = Math.max(16, size * 1.3); // px per second at Normal, a bit faster for big text (Settings → Scroll speed scales it)
  if (el.closest('[data-roll]')?.dataset.roll === 'bounce') {
    // Back and forth: one copy slides until its end shows, waits, and slides back.
    el.textContent = '';
    const roll = document.createElement('span');
    roll.className = 'roll bounce';
    roll.textContent = text;
    el.append(roll);
    el.classList.add('rolling');
    const dist = Math.max(0, roll.offsetWidth - el.clientWidth);
    roll.style.setProperty('--d', `${-dist}px`);
    roll.style.setProperty('--t', `${(dist / speed / 0.7).toFixed(2)}s`); // 30% of each sweep is a pause
    return;
  }

  // Rolling text: two copies side by side, sliding left by one copy's width, then repeating.
  const gapPx = Math.round(size * 2);
  el.textContent = '';
  const a = document.createElement('span'); a.textContent = text;
  const b = document.createElement('span'); b.textContent = text; b.setAttribute('aria-hidden', 'true');
  const roll = document.createElement('span');
  roll.className = 'roll';
  roll.append(a, b);
  el.append(roll);
  el.classList.add('rolling');
  const dist = a.offsetWidth + gapPx;
  roll.style.setProperty('--rg', `${gapPx}px`);
  roll.style.setProperty('--d', `${-dist}px`);
  roll.style.setProperty('--t', `${(dist / speed / 0.8).toFixed(2)}s`); // 20% of the cycle is a pause
}
