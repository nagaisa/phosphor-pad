// Profiler (Settings → Debugging, or P on a keyboard): what this device spends its time on.
//
// While it's on, the deck times its own work: each kind of message from the computer, redrawing
// keys (by action), whole-page redraws, fitting text, visualizer drawing and the background art.
// It also watches the screen's frames (and which work landed in the slow ones), the browser's long
// tasks where it reports them (not Safari), and the CSS animations that are running, which keep the
// screen redrawing (and the battery draining) even when nothing else happens.
//
// Off, it costs one boolean check per timed call. Numbers are over the last few seconds.

import { devicePrefs, onDevicePref, setDevicePref } from './prefs.js';
import { h } from './ui.js';
import { api } from './api.js';
import { S, page, layoutRoot } from './store.js';

export const prof = { on: false };

const WINDOW = 5000;        // ms of history the table shows
const SLOW_FRAME = 34;      // a frame longer than this missed at least one refresh at 60 Hz
let buckets = new Map();    // label -> { n, ms, max } for the current second
let history = [];           // [{ t, buckets }] one per second
let frameWork = new Map();  // label -> ms within the frame being drawn
let culprits = new Map();   // label -> { frames, ms }: work done in slow frames, this second
let frames = 0; let slowFrames = 0; let worstFrame = 0; let lastRaf = 0; let raf = 0;
let longTasks = 0; let longMs = 0; let observer = null;
let anim = { total: 0, byName: [] };
let started = 0;

/** Time fn under a label (returns what fn returns). */
let depth = 0;
let topMs = 0; // timed work not inside other timed work, so "busy" doesn't count anything twice
export function time(label, fn) {
  if (!prof.on) return fn();
  const t0 = performance.now();
  depth++;
  try { return fn(); } finally {
    depth--;
    const ms = performance.now() - t0;
    add(label, ms);
    if (!depth) topMs += ms;
  }
}

/** Record work measured elsewhere (counts as top-level work). */
export function add(label, ms) {
  if (!prof.on) return;
  let b = buckets.get(label);
  if (!b) { b = { n: 0, ms: 0, max: 0 }; buckets.set(label, b); }
  b.n++; b.ms += ms; if (ms > b.max) b.max = ms;
  frameWork.set(label, (frameWork.get(label) || 0) + ms);
}

function onFrame(now) {
  raf = prof.on ? requestAnimationFrame(onFrame) : 0;
  if (lastRaf && !document.hidden) {
    const dt = now - lastRaf;
    frames++;
    if (dt > worstFrame) worstFrame = dt;
    if (dt > SLOW_FRAME) {
      slowFrames++;
      for (const [label, ms] of frameWork) {
        const c = culprits.get(label) || { frames: 0, ms: 0 };
        c.frames++; c.ms += ms; culprits.set(label, c);
      }
    }
  }
  frameWork = new Map();
  lastRaf = now;
}

function sampleAnimations() {
  if (!document.getAnimations) { anim = { total: null, byName: [] }; return; }
  const counts = new Map();
  let total = 0;
  for (const a of document.getAnimations()) {
    if (a.playState !== 'running') continue;
    const el = a.effect?.target;
    // hidden things don't draw: count only what's on screen
    if (el && (!el.isConnected || (el.checkVisibility && !el.checkVisibility({ checkVisibilityCSS: true })))) continue;
    total++;
    const name = a.animationName || a.transitionProperty || a.id || 'script';
    const where = el?.classList?.[0] ? `.${el.classList[0]}` : el?.tagName?.toLowerCase() || '';
    const k = `${name} ${where}`.trim();
    counts.set(k, (counts.get(k) || 0) + 1);
  }
  anim = { total, byName: [...counts].sort((a, b) => b[1] - a[1]).slice(0, 8) };
}

let secondTimer = 0;
function everySecond() {
  const now = performance.now();
  history.push({ t: now, buckets, culprits, frames, slowFrames, worstFrame, longTasks, longMs, topMs });
  history = history.filter((x) => now - x.t <= WINDOW);
  buckets = new Map(); culprits = new Map(); frames = 0; slowFrames = 0; worstFrame = 0; longTasks = 0; longMs = 0; topMs = 0;
  sampleAnimations();
  paint();
}

/** The last few seconds, per label: calls and ms per second, average and longest call. */
export function summary() {
  const secs = Math.max(1, history.length);
  const rows = new Map();
  let fr = 0; let slow = 0; let worst = 0; let lt = 0; let ltMs = 0; let busy = 0;
  for (const s of history) {
    busy += s.topMs; fr += s.frames; slow += s.slowFrames; worst = Math.max(worst, s.worstFrame); lt += s.longTasks; ltMs += s.longMs;
    for (const [label, b] of s.buckets) {
      const r = rows.get(label) || { label, n: 0, ms: 0, max: 0 };
      r.n += b.n; r.ms += b.ms; r.max = Math.max(r.max, b.max);
      rows.set(label, r);
    }
  }
  const list = [...rows.values()].map((r) => ({ label: r.label, perSec: r.n / secs, msPerSec: r.ms / secs, avg: r.ms / r.n, max: r.max }))
    .sort((a, b) => b.msPerSec - a.msPerSec);
  // over the same window as everything else (it used to add up since the profiler started)
  const slowMap = new Map();
  for (const s of history) for (const [label, c] of s.culprits || []) { const m = slowMap.get(label) || { frames: 0, ms: 0 }; m.frames += c.frames; m.ms += c.ms; slowMap.set(label, m); }
  const slowWork = [...slowMap].map(([label, c]) => ({ label, frames: c.frames, ms: c.ms })).sort((a, b) => b.ms - a.ms).slice(0, 6);
  return {
    seconds: secs, busyPct: busy / secs / 10, fps: fr / secs, slowPerSec: slow / secs, worstFrame: worst,
    longTasks: observer ? { perSec: lt / secs, msPerSec: ltMs / secs } : null,
    animations: anim, dom: document.getElementsByTagName('*').length,
    rows: list, slowFrameWork: slowWork, look: costlyLook(),
    since: started ? Math.round((performance.now() - started) / 1000) : 0,
  };
}

/** Look settings that cost drawing time on every frame or every change, while they're on. */
function costlyLook() {
  const d = document.documentElement.dataset;
  if (d.saver === 'on') return ['battery saver is on: most effects are off'];
  const out = [];
  if (d.fringe === 'on') out.push('colour fringe (filters the whole deck)');
  if (d.keys === 'glass') out.push('glass keys (background blur)');
  if (d.keys === 'holo') out.push('holo keys (moving shine)');
  if (d.bg === 'ambient' && d.art === 'color' && document.querySelector('.live.has-ambient')) out.push('colour art background (big blur)');
  if (d.grain === 'on') out.push('film grain');
  if (d.rollbar === 'on') out.push('rolling bar');
  if (d.flicker === 'on') out.push('flicker');
  if (d.beat === 'on') out.push('pulse with the music');
  const alerting = document.querySelectorAll('.live .key.alert').length;
  if (alerting && d.saver !== 'on') out.push(`${alerting} flashing alert key${alerting > 1 ? 's' : ''}`);
  if (d.mask && d.mask !== 'none') out.push(`${d.mask} mask`);
  if (['rain', 'stars', 'waves', 'aurora', 'horizon', 'radar'].includes(d.bg)) out.push(`moving ${d.bg} background`);
  return out;
}

// ── panel ──
let panel = null; let body = null; let paused = false;
const f1 = (v) => (v == null || !Number.isFinite(v) ? '–' : v < 10 ? v.toFixed(1) : v.toFixed(0));

function paint() {
  if (!panel || paused) return;
  const s = summary();
  const cut = (t, n) => (t.length > n ? `${t.slice(0, n - 1)}…` : t);
  const lines = [
    `PROFILER  busy ${f1(s.busyPct)}% of each second in timed work · ${f1(s.fps)} fps · slow frames ${f1(s.slowPerSec)}/s · worst ${f1(s.worstFrame)} ms`,
    s.longTasks ? `LONG TASKS ${f1(s.longTasks.perSec)}/s · ${f1(s.longTasks.msPerSec)} ms/s` : 'LONG TASKS not reported by this browser',
    `LOOK      ${costlyLook().join(' · ') || 'no costly effects on'}`,
    s.slowPerSec > 2 && s.busyPct < 15 ? '→ frames are slow but little script runs: the time goes to drawing. Try the LOOK effects off (or battery saver).' : '',
    `ANIMATING ${s.animations.total ?? '?'} on screen${s.animations.byName.length ? ` · ${s.animations.byName.map(([k, n]) => `${k}×${n}`).join(' · ')}` : ''} · ${s.dom} elements`,
    ' ', // a spacer
    `${'WHAT'.padEnd(30)} ${'CALLS/S'.padStart(8)} ${'MS/S'.padStart(7)} ${'AVG'.padStart(6)} ${'MAX'.padStart(6)}`,
    ...s.rows.slice(0, 14).map((r) => `${cut(r.label, 30).padEnd(30)} ${f1(r.perSec).padStart(8)} ${f1(r.msPerSec).padStart(7)} ${f1(r.avg).padStart(6)} ${f1(r.max).padStart(6)}`),
    s.rows.length ? '' : 'nothing timed yet: use the deck for a moment',
    s.slowFrameWork.length ? `IN SLOW FRAMES ${s.slowFrameWork.map((c) => `${c.label} ${f1(c.ms)} ms in ${c.frames}`).join(' · ')}` : '',
  ];
  body.textContent = lines.filter(Boolean).join('\n');
}

function copyReport() {
  const text = JSON.stringify({ ...summary(), screen: `${innerWidth}×${innerHeight} @${devicePixelRatio}x`, agent: navigator.userAgent, at: new Date().toISOString() }, null, 2);
  const show = () => {
    const ta = h('textarea.in.mono.prof-text', { readonly: true }, text);
    body.replaceWith(ta); ta.select();
    paused = true;
    setTimeout(() => { if (ta.isConnected) { ta.replaceWith(body); paused = false; paint(); } }, 15000);
  };
  if (navigator.clipboard?.writeText) navigator.clipboard.writeText(text).then(() => flashNote('copied'), show); else show();
}
/** A saved report as readable text (Settings → Debugging → View). */
export function profileText(p) {
  const when = (t) => (t ? new Date(t).toLocaleString() : '?');
  const head = [`${p.kind === 'recording' ? 'RECORDING' : 'SNAPSHOT'}  ${p.device || ''} · ${p.screen || ''} · Phosphor ${p.version || '?'}`,
    p.kind === 'recording' ? `${when(p.at)} → ${when(p.until)}${p.recording ? ' (was still recording when last saved)' : ''}` : when(p.at)];
  if (p.kind !== 'recording') {
    const s = p.report || {};
    return [...head,
      `on ${p.layout || '?'}${p.page ? ` › ${p.page}` : ''}${p.saver ? ' · battery saver' : ''}`,
      `busy ${f1(s.busyPct)}% · ${f1(s.fps)} fps · slow frames ${f1(s.slowPerSec)}/s · worst ${f1(s.worstFrame)} ms${s.longTasks ? ` · long tasks ${f1(s.longTasks.msPerSec)} ms/s` : ''}`,
      `look: ${(s.look || []).join(' · ') || 'no costly effects'}`,
      `animating ${s.animations?.total ?? '?'}: ${(s.animations?.byName || []).map(([k, n]) => `${k}×${n}`).join(' · ')} · ${s.dom} elements`, '',
      `${'WHAT'.padEnd(30)} ${'CALLS/S'.padStart(8)} ${'MS/S'.padStart(7)} ${'AVG'.padStart(6)} ${'MAX'.padStart(6)}`,
      ...(s.rows || []).map((r) => `${r.label.slice(0, 30).padEnd(30)} ${f1(r.perSec).padStart(8)} ${f1(r.msPerSec).padStart(7)} ${f1(r.avg).padStart(6)} ${f1(r.max).padStart(6)}`),
      (s.slowFrameWork || []).length ? `\nin slow frames: ${s.slowFrameWork.map((c) => `${c.label} ${f1(c.ms)} ms in ${c.frames}`).join(' · ')}` : '',
    ].join('\n');
  }
  const ss = (p.samples || []).filter((x) => !x.hidden);
  const avg = (k) => (ss.length ? ss.reduce((n, x) => n + (x[k] || 0), 0) / ss.length : null);
  // where the time went over the whole recording
  const total = new Map();
  for (const x of ss) for (const [label, , ms] of x.top || []) total.set(label, (total.get(label) || 0) + ms);
  const worst = [...ss].sort((a, b) => (b.slow || 0) - (a.slow || 0)).slice(0, 5);
  const byLayout = new Map();
  for (const x of ss) { const k = x.layout || '?'; const v = byLayout.get(k) || { n: 0, fps: 0, slow: 0 }; v.n++; v.fps += x.fps || 0; v.slow += x.slow || 0; byLayout.set(k, v); }
  const tm = (t) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  return [...head,
    `${(p.samples || []).length} samples, ${ss.length} with the deck visible · average ${f1(avg('fps'))} fps · slow frames ${f1(avg('slow'))}/s · busy ${f1(avg('busy'))}%`,
    '', 'BY LAYOUT', ...[...byLayout].map(([k, v]) => `  ${k.slice(0, 24).padEnd(24)} ${String(v.n).padStart(4)} samples · ${f1(v.fps / v.n)} fps · slow ${f1(v.slow / v.n)}/s`),
    '', 'MOST TIME (ms per second, summed over samples)', ...[...total].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([k, v]) => `  ${k.slice(0, 30).padEnd(30)} ${f1(v / Math.max(1, ss.length)).padStart(7)} avg`),
    '', 'WORST MOMENTS', ...worst.map((x) => `  ${tm(x.t)} ${(x.layout || '?').slice(0, 16).padEnd(16)} ${f1(x.fps)} fps · slow ${f1(x.slow)}/s · worst ${x.worst} ms · ${(x.top || [])[0]?.[0] || ''}${x.look?.length ? ` · look: ${x.look.join(', ')}` : ''}`),
    '', 'TIMELINE', ...(p.samples || []).map((x) => `  ${tm(x.t)} ${x.hidden ? 'hidden' : x.idle ? `idle (${x.idle})` : (x.layout || '?').slice(0, 16).padEnd(16)} ${x.hidden ? '' : `${f1(x.fps).padStart(4)} fps · slow ${f1(x.slow)} · busy ${f1(x.busy)}% · ${(x.top || []).slice(0, 2).map((r) => `${r[0]} ${r[2]}`).join(', ')}`}`),
  ].join('\n');
}

// ── saving to the computer (data/profiles, read later in Settings → Debugging) ──
const RECORD_EVERY = 5000;     // one sample per profiler window
const RECORD_SAVE = 60000;     // write the recording to the computer this often, so a sleeping iPad loses little
const RECORD_MAX = 1440;       // two hours of samples, then it stops by itself

/** A short name for this device, e.g. "iPad · Safari". */
export function deviceLabel() {
  const ua = navigator.userAgent;
  const dev = /iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android'
    : /Windows/.test(ua) ? 'Windows' : /Mac/.test(ua) ? 'Mac' : /Linux/.test(ua) ? 'Linux' : 'Device';
  const br = /Firefox\//.test(ua) ? 'Firefox' : /Edg\//.test(ua) ? 'Edge' : /Chrom(e|ium)\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'Browser';
  return `${dev} · ${br}`;
}

/** What the deck was doing: which layout and page, and whether it was hidden or idle. */
function where() {
  const p = S.deck ? page() : null;
  const root = p && S.deck ? layoutRoot(S.deck, p.id) : null;
  return { layout: root?.name || '', page: p && root && p.id !== root.id ? p.name || '' : '', mode: S.mode,
    hidden: document.hidden, idle: document.documentElement.dataset.idle || '', saver: document.documentElement.dataset.saver === 'on' };
}

const round = (v, d = 1) => (v == null || !Number.isFinite(v) ? null : Math.round(v * 10 ** d) / 10 ** d);
/** One compact sample for a recording. */
function sample() {
  const s = summary();
  return { t: new Date().toISOString(), ...where(), fps: round(s.fps), slow: round(s.slowPerSec), worst: round(s.worstFrame, 0), busy: round(s.busyPct),
    long: s.longTasks ? round(s.longTasks.msPerSec) : null, anim: s.animations.total, anims: s.animations.byName, dom: s.dom, look: s.look,
    top: s.rows.slice(0, 8).map((r) => [r.label, round(r.perSec), round(r.msPerSec, 2), round(r.max)]),
    slowWork: s.slowFrameWork.slice(0, 3).map((c) => [c.label, round(c.ms), c.frames]) };
}

const header = (kind) => ({ kind, device: deviceLabel(), agent: navigator.userAgent, screen: `${innerWidth}×${innerHeight} @${devicePixelRatio}x`, version: S.version || '' });

async function saveSnapshot() {
  try {
    await api('POST', '/api/profiles', { profile: { ...header('snapshot'), at: new Date().toISOString(), ...where(), report: summary() } });
    flashNote('saved on the host computer');
  } catch (err) { flashNote(`not saved: ${err.message}`); }
}

let rec = null; // { id, at, samples, timer, saveTimer, saving }
async function flushRecording(r = rec, final = false) {
  if (!r || r.saving) return;
  r.saving = true;
  try {
    const out = await api('POST', '/api/profiles', { id: r.id || undefined, profile: { ...header('recording'), at: r.at, until: new Date().toISOString(), recording: !final, samples: r.samples } });
    r.id = out.id;
  } catch (err) { flashNote(`recording not saved: ${err.message}`); }
  r.saving = false;
}
function startRecording() {
  if (rec) return;
  rec = { id: null, at: new Date().toISOString(), samples: [], saving: false };
  rec.timer = setInterval(() => {
    if (!rec) return;
    rec.samples.push(sample());
    if (rec.samples.length >= RECORD_MAX) stopRecording();
    syncRecordButton();
  }, RECORD_EVERY);
  rec.saveTimer = setInterval(() => flushRecording(rec), RECORD_SAVE);
  syncRecordButton();
  flashNote('recording: a sample every 5 s');
}
function stopRecording() {
  if (!rec) return;
  clearInterval(rec.timer); clearInterval(rec.saveTimer);
  const r = rec;
  rec = null;
  syncRecordButton();
  if (!r.samples.length) return;
  // an autosave may be on its way: wait for it, so the final save reuses its id
  const finish = () => (r.saving ? setTimeout(finish, 200) : flushRecording(r, true).then(() => flashNote(`recording saved (${r.samples.length} samples)`)));
  finish();
}
function syncRecordButton() {
  const b = panel?.querySelector('.prof-rec');
  if (!b) return;
  b.textContent = rec ? `■ Stop (${rec.samples.length})` : '● Record';
  b.classList.toggle('on', !!rec);
}
// the iPad going to sleep or switching apps: save what there is
document.addEventListener('visibilitychange', () => { if (document.hidden && rec?.samples.length) flushRecording(rec); });

function flashNote(t) { const n = panel?.querySelector('.prof-note'); if (n) { n.textContent = t; setTimeout(() => { n.textContent = ''; }, 1500); } }

function reset() { buckets = new Map(); history = []; topMs = 0; culprits = new Map(); started = performance.now(); paint(); }

function build() {
  body = h('pre.prof-body');
  const btn = (label, run) => h('button.prof-btn', { type: 'button', onClick: (e) => { e.stopPropagation(); run(e.currentTarget); } }, label);
  panel = h('div.prof', { 'aria-label': 'Profiler' },
    h('div.prof-bar', {},
      btn('Pause', (b) => { paused = !paused; b.textContent = paused ? 'Resume' : 'Pause'; if (!paused) paint(); }),
      btn('Reset', reset), btn('Copy', copyReport), btn('Save', saveSnapshot),
      h('button.prof-btn.prof-rec', { type: 'button', onClick: (e) => { e.stopPropagation(); if (rec) stopRecording(); else startRecording(); } }, '● Record'),
      btn('Move', () => panel.classList.toggle('top')),
      h('span.prof-note'),
      btn('✕', () => setDevicePref('profiler', false))),
    body);
  // the buttons need the tap; the deck under the rest of the panel should still work
  for (const b of panel.querySelectorAll('button')) b.addEventListener('pointerdown', (e) => e.stopPropagation());
  document.body.append(panel);
  syncRecordButton();
}

function start() {
  if (prof.on) return;
  prof.on = true;
  reset();
  raf = requestAnimationFrame(onFrame);
  secondTimer = setInterval(everySecond, 1000);
  if (!observer && typeof PerformanceObserver === 'function' && PerformanceObserver.supportedEntryTypes?.includes('longtask')) {
    observer = new PerformanceObserver((list) => { for (const e of list.getEntries()) { longTasks++; longMs += e.duration; } });
    observer.observe({ type: 'longtask' });
  }
  build();
  paint();
}

function stop() {
  if (!prof.on) return;
  stopRecording(); // saves what it has
  prof.on = false;
  cancelAnimationFrame(raf); raf = 0; lastRaf = 0;
  clearInterval(secondTimer);
  observer?.disconnect(); observer = null;
  panel?.remove(); panel = null;
  history = []; buckets = new Map(); culprits = new Map();
}

const sync = () => { if (devicePrefs().profiler) start(); else stop(); };
onDevicePref((k) => { if (k === 'profiler') sync(); });
queueMicrotask(sync);
