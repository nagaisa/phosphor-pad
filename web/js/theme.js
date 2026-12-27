// Putting the look on screen: the theme of the layout on screen (looks.js decides which) becomes CSS
// variables and data attributes on <html>, plus the variables theme packs work out from the theme.

import { viewTheme, viewLookId, isNight } from './looks.js';
import { S } from './store.js';
import { syncFontFaces, fontStack } from './fonts.js';
import { time } from './profiler.js';
import { hexColor, lum, tintFilter } from './color.js';
import { lookChanged, artTintKey } from './effects.js';
import { known, packVars } from './packs.js';

const pct = (v, dflt = 0) => Math.max(0, Math.min(100, Number(v ?? dflt) || 0)) / 100;

let extraVars = []; // the packs' variables that are set now
let afterApply = null;
/** fn() runs each time the look has been put on (main.js tells the computer what's on screen). */
export function onThemeApplied(fn) { afterApply = fn; }

/** Put the look on screen: colours, fonts, and the settings the CSS reads from <html>. */
export function applyTheme() { time('apply look', applyThemeNow); }
function applyThemeNow() {
  const t = viewTheme();
  const r = document.documentElement.style;
  r.setProperty('--accent', t.accent);
  r.setProperty('--bg', t.background);
  r.setProperty('--key', t.keyColor);
  r.setProperty('--on-accent', lum(t.accent) > 0.55 ? '#000' : '#fff');
  r.setProperty('--scan', `${Math.max(0, Math.min(100, Number(t.scanlines ?? 35))) / 100}`);
  r.setProperty('--tint', tintFilter(t.accent));
  r.setProperty('--glow', `${Math.max(0, Math.min(100, Number(t.glow ?? 55))) / 100}`);
  r.setProperty('--margin', `${Math.max(0, Number(t.margin ?? 16))}px`);
  r.setProperty('--text-scale', `${(Number(t.textScale) || 100) / 100}`);
  r.setProperty('--icon-scale', `${(Number(t.iconScale) || 100) / 100}`);
  r.setProperty('--roll-speed', String({ slow: 0.6, fast: 1.7 }[t.scrollSpeed] || 1));
  syncFontFaces(t);
  r.setProperty('--kfont', fontStack(t.titleFont, t));
  r.setProperty('--nfont', !t.numberFont || t.numberFont === 'same' ? 'var(--kfont)' : fontStack(t.numberFont, t));
  r.setProperty('--sfont', fontStack(t.statusFont || 'mono', t));
  const extra = packVars(t);
  for (const k of extraVars) if (!(k in extra)) r.removeProperty(k);
  for (const [k, v] of Object.entries(extra)) r.setProperty(k, v);
  extraVars = Object.keys(extra);
  // a second colour for lit keys, the frame and highlights; and an optional text colour
  r.setProperty('--accent2', hexColor(t.accent2) || t.accent);
  if (hexColor(t.textColor)) r.setProperty('--ktx', t.textColor); else r.removeProperty('--ktx'); // keys only: the settings keep theirs
  r.setProperty('--fringe', `${pct(t.fringe)}`);
  r.setProperty('--grain', `${pct(t.grain)}`);
  const d = document.documentElement.dataset;
  d.keys = known('keyStyle', t.keyStyle, 'box');
  d.press = t.press || 'invert';
  d.bg = known('bgStyle', t.bgStyle || 'grid', 'solid');
  d.font = t.titleFont || 'mono';
  d.art = t.artStyle || 'dither';
  d.caps = t.caps === false ? 'off' : 'on';
  d.curve = t.curvature === false ? 'off' : 'on';
  d.flicker = t.flicker ? 'on' : 'off';
  d.fringe = pct(t.fringe) > 0 ? 'on' : 'off';
  d.grain = pct(t.grain) > 0 ? 'on' : 'off';
  d.rollbar = t.rollbar ? 'on' : 'off';
  d.mask = ['grille', 'dots', 'lcd'].includes(t.mask) ? t.mask : 'none';
  d.bar = t.barPos === 'bottom' ? 'bottom' : 'top';
  d.align = t.deckAlign === 'top' ? 'top' : 'center';
  d.readout = known('readout', t.readout, 'plain');
  d.light = lum(t.background) > 0.5 ? 'on' : 'off'; // a paper-white screen: the UI turns dark-on-light
  d.night = isNight(t) && t.nightDim ? 'on' : 'off';
  d.beat = t.beatGlow ? 'on' : 'off';
  appliedFor = viewKey();
  lookChanged();
  afterApply?.();
  document.querySelector('meta[name=theme-color]')?.setAttribute('content', t.background);
}

// What the look on screen depends on besides the theme itself: the layout's look, the night hours, the cover.
let appliedFor = null;
const viewKey = () => `${viewLookId()}|${isNight()}|${S.deck?.theme.nightDim}|${artTintKey()}`;
/** Put the right look on screen after moving to another layout, or when the night starts or ends. */
export function syncView() {
  if (!S.deck || viewKey() === appliedFor) return false;
  applyTheme();
  return true;
}
