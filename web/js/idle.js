// The idle screen (Settings → Device): a clock that keeps moving, over nothing, the visualizer, or what
// a theme pack draws. Starts after some minutes without a touch on this device; the first touch only wakes it.
import { viewTheme } from './looks.js';
import { S } from './store.js';
import { api, reportProblem } from './api.js';
import { h } from './ui.js';
import { devicePrefs, saving } from './prefs.js';
import { define, drawer, styleOf } from './packs.js';
import { mirrorViz } from './viz.js';
import { wxGlyph } from './weather.js';

let el = null;
let touched = Date.now();
let timers = [];

export function wakeUp() {
  touched = Date.now();
  if (!el) return;
  timers.forEach(clearInterval);
  el.remove();
  el = null;
  idleMode(null);
}

// The deck stops drawing behind the idle screen, and visualizer frames stop unless the idle screen shows them.
function idleMode(mode) {
  if (mode) document.documentElement.dataset.idle = mode; else delete document.documentElement.dataset.idle;
  document.dispatchEvent(new CustomEvent('phosphor:idle'));
}

define('idle', [{ value: 'clock', label: 'Clock' },
  { value: 'viz', label: 'Visualizer', help: 'Uses a visualizer key from your deck. Without one, only the clock shows.' }]);

/** The first visualizer key on the deck: its levels already arrive here. */
export function vizKey() {
  for (const p of Object.values(S.deck.pages)) for (const k of p.keys) if (k.action === 'visualizer.spectrum') return k;
  return null;
}

function show(look = null) {
  wakeUp();
  const { idleInfo, idleStyle: chosen } = devicePrefs();
  const idleStyle = look || (saving() && styleOf('idle', chosen)?.moving ? 'clock' : chosen);
  const time = h('div.id-time'); const date = h('div.id-date'); const info = h('div.id-info');
  let drawn = null; // a theme pack's: { behind, above, start }
  try { drawn = drawer('idle', idleStyle)?.({ still: matchMedia('(prefers-reduced-motion: reduce)').matches }); } catch (err) { reportProblem(`idle screen ${idleStyle}: ${err.message}`); }
  const box = h('div.id-box', {}, drawn?.above, time, date, info);
  const k = idleStyle === 'viz' ? vizKey() : null;
  const st = k ? S.states[k.id] || {} : {};
  el = h('div.idle', { 'aria-label': 'Idle screen' }, drawn?.behind, k ? h('div.id-viz', {}, mirrorViz({ style: st.barStyle, color: st.barColor, custom: st.barCustom }, k.id)) : null, box);
  let wx = null;
  const weather = () => api('GET', '/p/weather/now').then((r) => { wx = r.error ? null : r; }).catch(() => { wx = null; });
  const paint = () => {
    const now = new Date();
    const tt = now.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
    if (time.textContent !== tt) { time.textContent = tt; date.textContent = now.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' }); }
    const m = idleInfo ? Object.values(S.states).map((s) => s.media).find((x) => x && !x.empty && x.playing) : null;
    const lines = [idleInfo && wx?.now ? `${wxGlyph(wx.now.icon)} ${wx.now.temp ?? '–'}° ${wx.now.text || ''}` : null, m ? `▶ ${[m.title, m.artist].filter(Boolean).join(' — ')}` : null].filter(Boolean);
    if (info.dataset.text !== lines.join('|')) { info.dataset.text = lines.join('|'); info.replaceChildren(...lines.map((t) => h('div', {}, t))); }
  };
  // a new spot every half minute, so no pixel stays lit
  const move = () => {
    const fx = Math.random(); const fy = Math.random();
    box.style.left = `${(fx * Math.max(0, el.clientWidth - box.offsetWidth)).toFixed(0)}px`;
    box.style.top = `${(fy * Math.max(0, el.clientHeight - box.offsetHeight)).toFixed(0)}px`;
  };
  document.body.append(el);
  idleMode(k ? 'viz' : 'still');
  paint(); move();
  if (idleInfo) weather().then(() => { if (el) paint(); });
  timers = [setInterval(paint, 2000), setInterval(move, 30000), setInterval(weather, 600000)];
  drawn?.start?.();
}

/** Any touch, key or mouse move wakes it; that first touch doesn't also press a key underneath. */
function activity(e) {
  if (el && !(e.type === 'pointermove' && Date.now() - touched < 600)) {
    wakeUp();
    if (e.type !== 'pointermove') {
      e.preventDefault(); e.stopPropagation();
      const eat = (c) => { c.preventDefault(); c.stopPropagation(); };
      document.addEventListener('click', eat, { capture: true, once: true });
      setTimeout(() => document.removeEventListener('click', eat, true), 400);
    }
  }
  if (!el) touched = Date.now();
}

/** ready(): the deck is on screen and connected. */
export function startIdle(ready) {
  for (const t of ['pointerdown', 'pointermove', 'keydown', 'wheel']) window.addEventListener(t, activity, { capture: true, passive: false });
  setInterval(() => {
    const min = Number(devicePrefs().idleAfter) || 0;
    if (el && !ready()) wakeUp(); // show the disconnected screen instead
    const busy = document.hidden || document.querySelector('.scrim, .al, .ly-full');
    if (!el && min > 0 && ready() && !busy && Date.now() - touched > min * 60000) show();
  }, 5000);
}

export function previewIdle(look = null) {
  touched = Date.now();
  show(look);
  touched = Date.now();
}
