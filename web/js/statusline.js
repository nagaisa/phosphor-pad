// The status line at the bottom of the live deck: a little terminal.
//
// It shows any mix of these, side by side (│) or taking turns:
//   presses – what each key press does, typed out, with its result: PAUSE [OK 4MS]
//   media   – what's playing, with the time
//   notify  – the last desktop notification (Notifications plugin)
//   stats   – CPU, memory, temperature and uptime of the computer running Phosphor
//   date    – today's date
//   custom  – your own text
// Nothing picked: just the prompt. With "Show button presses too" on and presses not picked,
// a press shows over everything for a few seconds.
//
// The prompt is the page name ("MAIN>") unless you set your own, e.g. "user" or "user@deck:{page}$".
import { viewTheme } from './looks.js';
import { S, page, keyById } from './store.js';
import { h } from './ui.js';
import { api } from './api.js';
import { fmtTime, mediaPosition, liveFor } from './keys.js';
import { describePress } from './commands.js';
import { wxGlyph } from './weather.js';

export const SOURCES = [
  ['presses', 'Button presses'], ['media', 'Now playing'], ['notify', 'Last notification'],
  ['stats', 'Computer stats'], ['weather', 'Weather'], ['date', 'Date'], ['custom', 'Your own text'],
];
const VALID = new Set(SOURCES.map(([v]) => v));

const TYPE_MS = 14;       // per character while a press is typed out
const FADE_MS = 12000;    // a press readout dims after this long
const OVERLAY_MS = 5000;  // how long a press shows over other things
const POLL_MS = { stats: 3000, notify: 2000, weather: 120000 };
const POLL_URL = { stats: '/p/widgets/summary', notify: '/p/notify/last', weather: '/p/weather/now' };

const last = { id: null, text: '', result: '', cls: '', at: 0, typed: 0 };
let out = null;     // the readout element of the current status line
let clock = null;
let typer = 0;
let ticker = 0;
const polled = Object.fromEntries(Object.keys(POLL_URL).map((k) => [k, { data: null, at: 0, busy: false, failed: false }]));

const theme = () => viewTheme();

/** What the status line shows, in order. Older decks stored one value ('page' meant nothing). */
export function statusItems(t = theme()) {
  const v = t.statusShow ?? ['presses'];
  return (Array.isArray(v) ? v : [v]).filter((x) => VALID.has(x));
}

/** The prompt text: your own (with {page} filled in), or the page name. */
export function promptText(t = theme(), pg = page()) {
  const name = (pg?.name || 'MAIN');
  const custom = String(t.statusPrompt || '').trim();
  if (!custom) return `${name}>`;
  const text = custom.replace(/\{page\}/gi, name);
  return /[>$#%:»›]$/.test(text) ? text : `${text}>`; // add a > unless it already ends like a prompt
}

/** A key was pressed on this device: type out what it does. */
export function notePress(id, kind = 'tap') {
  const k = keyById(id);
  if (!k) return;
  const text = `${describePress(k, kind)}${kind === 'hold' ? ' --hold' : kind === 'double' ? ' --double' : ''}`;
  Object.assign(last, { id, text, result: '…', cls: 'busy', at: Date.now(), typed: 0 });
  if (statusItems().includes('presses') || overlayOn()) typeOut();
}

/** The server finished running a press. */
export function noteFeedback(m) {
  if (m.id !== last.id || last.cls !== 'busy') return;
  const k = keyById(m.id);
  let result = m.ok ? `OK${m.ms != null ? ` ${Math.round(m.ms)}MS` : ''}` : 'FAILED';
  if (m.ok && k?.toggle) result += S.states[m.id]?.on ? ' · ON' : ' · OFF';
  Object.assign(last, { result, cls: m.ok ? 'ok' : 'err', at: Date.now() });
  paint();
}

function typeOut() {
  clearTimeout(typer);
  const step = () => {
    last.typed = Math.min(last.text.length, last.typed + 1);
    paint();
    if (last.typed < last.text.length) typer = setTimeout(step, TYPE_MS);
  };
  step();
}

const overlayOn = () => !statusItems().includes('presses') && theme().statusPresses !== false;
/** A press that just happened (still typing, running, or within a few seconds). */
const pressRecent = () => !!last.text && (last.cls === 'busy' || last.typed < last.text.length || Date.now() - last.at < OVERLAY_MS);

const ago = (ms) => {
  const s = Math.max(0, Math.round((Date.now() + (S.clockSkew || 0) - ms) / 1000));
  return s < 60 ? 'NOW' : s < 3600 ? `${Math.floor(s / 60)}M AGO` : s < 86400 ? `${Math.floor(s / 3600)}H AGO` : `${Math.floor(s / 86400)}D AGO`;
};

/** One part of the line, or null when it has nothing to show. */
function segment(which) {
  const seg = (cls, ...kids) => h(`span.st-seg${cls}`, { dataset: { seg: which } }, ...kids);
  if (which === 'presses') {
    if (!last.text) return null;
    const done = last.typed >= last.text.length;
    const stale = done && last.cls !== 'busy' && Date.now() - last.at > FADE_MS;
    return seg(stale ? '.stale' : '', h('span.st-cmd', {}, last.text.slice(0, last.typed)),
      done ? h(`span.st-res.${last.cls}`, {}, ` [${last.result}]`) : null);
  }
  if (which === 'media') {
    const media = nowPlaying();
    if (!media) return seg('.dim', 'NOTHING PLAYING');
    const time = liveFor(media) != null ? `LIVE ${fmtTime(liveFor(media))}` : media.length > 0 ? `${media.live ? 'LIVE ' : ''}${fmtTime(mediaPosition(media))}/${fmtTime(media.length)}` : media.live ? 'LIVE' : '';
    return seg('', h('span.st-cmd', {}, `${media.playing ? '▶' : '❚❚'} ${[media.title, media.artist].filter(Boolean).join(' — ')}`),
      time ? h('span.st-res', {}, ` ${time}`) : null);
  }
  if (which === 'stats') {
    const p = polled.stats; const st = p.data;
    if (!st) return seg('.dim', p.failed ? 'STATS NEED THE WIDGETS PLUGIN' : 'READING…');
    const pct = (v) => (v == null ? '–' : `${Math.round(v)}%`);
    const up = st.uptime == null ? null : (() => { const d = Math.floor(st.uptime / 86400); const hh = Math.floor((st.uptime % 86400) / 3600); return d ? `${d}D ${hh}H` : `${hh}H ${Math.floor((st.uptime % 3600) / 60)}M`; })();
    return seg('', h('span.st-cmd', {}, [`CPU ${pct(st.cpu)}`, `RAM ${pct(st.memory)}`,
      st.temp != null ? `${Math.round(st.temp)}°C` : null, up ? `UP ${up}` : null].filter(Boolean).join(' · ')));
  }
  if (which === 'notify') {
    const p = polled.notify; const n = p.data?.last;
    if (!p.data) return seg('.dim', p.failed ? 'TURN ON THE NOTIFICATIONS PLUGIN' : 'LISTENING…');
    if (!n) return p.data.error ? seg('.dim', p.data.error) : null; // nothing new (or it timed out): hide this part
    const fresh = Date.now() + (S.clockSkew || 0) - n.at < 10000;
    return seg(fresh ? '.fresh' : '', h('span.st-cmd', {}, `✉ ${n.app ? `${n.app}: ` : ''}${n.summary}${n.body ? ` — ${n.body}` : ''}`),
      h('span.st-res', {}, ` ${ago(n.at)}`));
  }
  if (which === 'weather') {
    const p = polled.weather; const w = p.data;
    if (!w) return seg('.dim', p.failed ? 'TURN ON THE WEATHER PLUGIN' : 'WEATHER…');
    if (w.error) return seg('.dim', /^set a location/i.test(w.error) ? 'SET A WEATHER LOCATION' : /couldn't find/i.test(w.error) ? 'WEATHER: PLACE NOT FOUND' : 'WEATHER OFFLINE');
    const n = w.now || {}; const t = w.today || {};
    return seg('', h('span.st-cmd', {}, `${wxGlyph(n.icon)} ${n.temp ?? '–'}°${w.place ? ` ${w.place}` : ''}`),
      h('span.st-res', {}, ` H ${t.hi ?? '–'}° L ${t.lo ?? '–'}°`));
  }
  if (which === 'date') {
    return seg('', h('span.st-cmd', {}, new Date().toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' })));
  }
  if (which === 'custom') {
    const text = theme().statusText || '';
    return text ? seg('', h('span.st-cmd', {}, text)) : null;
  }
  return null;
}

function paint() {
  if (!out?.isConnected) return;
  const t = theme();
  const list = statusItems();
  let show = list;
  if (overlayOn() && pressRecent()) show = ['presses'];
  else if (t.statusMulti === 'cycle' && list.length > 1) {
    // taking turns: a fresh press jumps to the front, otherwise each gets a few seconds
    if (list.includes('presses') && pressRecent()) show = ['presses'];
    else {
      const turn = list.filter((x) => x !== 'presses' || last.text);
      const secs = Math.max(2, Number(t.statusCycle) || 6);
      show = turn.length ? [turn[Math.floor(Date.now() / (secs * 1000)) % turn.length]] : [];
    }
  }
  const segs = show.map(segment).filter(Boolean);
  out.replaceChildren(...segs.flatMap((s, i) => (i ? [h('span.st-sep', { 'aria-hidden': 'true' }, '│'), s] : [s])));
}

/** The media key state to show: something playing first, else anything paused. */
function nowPlaying() {
  let paused = null;
  for (const st of Object.values(S.states)) {
    const m = st.media;
    if (!m || m.empty || !m.title) continue;
    if (m.playing) return m;
    paused ||= m;
  }
  return paused;
}

async function poll(which) {
  const p = polled[which];
  if (p.busy || Date.now() - p.at < POLL_MS[which]) return;
  p.busy = true;
  try {
    p.data = await api('GET', POLL_URL[which]);
    p.failed = false;
  } catch { p.data = null; p.failed = true; }
  p.at = Date.now(); p.busy = false;
  paint();
}

function tick() {
  if (!out?.isConnected) { clearInterval(ticker); ticker = 0; return; }
  if (document.hidden || document.documentElement.dataset.idle) return; // nobody is looking
  if (clock) clock.textContent = new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const list = statusItems();
  for (const which of Object.keys(POLL_URL)) if (list.includes(which)) poll(which);
  paint();
}

/** Builds the status line (called whenever the live deck re-renders; the readout carries over). */
export function statusLine() {
  const t = theme();
  out = h('span.st-out');
  clock = t.statusClock === false ? null : h('span.st-clock');
  const el = h('footer.live-status', {},
    h('span.st-prompt', {}, promptText(t)),
    out, h('span.cursor'),
    h('span.grow'),
    h('span.st-link', {}, S.connected ? 'ONLINE' : 'OFFLINE'),
    clock);
  if (last.typed < last.text.length) typeOut();
  clearInterval(ticker);
  ticker = setInterval(tick, 1000);
  queueMicrotask(tick);
  return el;
}
