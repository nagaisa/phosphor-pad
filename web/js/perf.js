// Live performance numbers for this device (debug overlay and Settings → Device), and the
// visualizer frame rate this device asks the server for, including Auto.
//
// Auto watches how smoothly the screen updates while visualizers are moving: if frames start to
// drop it asks for fewer visualizer frames (30 → 20 → 15); after a while of smooth running it
// tries more again, up to what the server actually sends.

import { devicePrefs, onDevicePref } from './prefs.js';
import { vizStats, vizRefresh } from './viz.js';
import { h } from './ui.js';

let socket = null;
const rtts = [];            // last 30 round trips, ms
const presses = new Map();  // key id -> when the press was sent
const pressLog = [];        // last 10 { total, server }
let server = null;          // latest server stats (from pong)
let serverPrev = null;
let watchers = 0;           // overlay / settings showing numbers: ping and measure more often
let pingTimer = 0;
let stateMsgs = 0;

let rates = {};
let prevSnap = null;
let frames = 0; let slow = 0; let lastRaf = 0; let monitoring = false;

const STEPS = [15, 20, 30, 45, 60];
let autoFps = 30; let good = 0; let bad = 0; let needGood = 5; let refresh = 60;

export function attachSocket(s) { socket = s; }
export const countState = () => { stateMsgs++; };

/** Visualizer frames per second to ask for (0 while this tab is hidden). */
export function wantedVizFps() {
  if (document.hidden || document.documentElement.dataset.idle === 'still') return 0;
  const p = devicePrefs().vizFps;
  return p === 'auto' ? autoFps : Number(p) || 30;
}
// present: this deck is in front and not behind its idle screen. While no deck is, the computer
// slows down checks that only keep keys up to date (CPU meters, the mic, app volumes...).
export function sendPrefs() { socket?.send({ t: 'prefs', vizFps: wantedVizFps(), present: !document.hidden && !document.documentElement.dataset.idle }); }
export function connected() { sendPrefs(); ping(); }

function ping() {
  clearTimeout(pingTimer);
  socket?.send({ t: 'ping', c: performance.now(), stats: watchers > 0 });
  pingTimer = setTimeout(ping, watchers > 0 ? 2000 : 15000);
}

export function pong(m) {
  const rtt = performance.now() - m.c;
  if (Number.isFinite(rtt) && rtt >= 0) { rtts.push(rtt); if (rtts.length > 30) rtts.shift(); }
  if (m.stats) { serverPrev = server; server = { ...m.stats, at: performance.now() }; }
}

/** Every message this device sends (to time key presses). */
export function sent(msg) { if (msg.t === 'press' && msg.kind !== 'up') presses.set(msg.id, performance.now()); }
export function feedback(m) {
  const t0 = presses.get(m.id);
  if (t0 === undefined) return;
  presses.delete(m.id);
  pressLog.push({ total: performance.now() - t0, server: m.ms, ok: m.ok });
  if (pressLog.length > 10) pressLog.shift();
}

/** Something wants live numbers (a settings pane): returns a function to stop. */
export function watch() {
  watchers++; ping(); startMonitor();
  let done = false;
  return () => { if (!done) { done = true; watchers--; } };
}

// ── screen smoothness ──
const vizOnScreen = () => document.querySelectorAll('.k-viz-canvas').length;
const needMonitor = () => watchers > 0 || (devicePrefs().vizFps === 'auto' && vizOnScreen() > 0);
function onRaf(now) {
  if (lastRaf) { frames++; if (now - lastRaf > 50) slow++; }
  lastRaf = now;
  if (needMonitor() && !document.hidden) requestAnimationFrame(onRaf); else { monitoring = false; lastRaf = 0; }
}
function startMonitor() {
  if (monitoring || document.hidden || !needMonitor()) return;
  monitoring = true; lastRaf = 0; requestAnimationFrame(onRaf);
}

setInterval(() => {
  if (document.hidden && !prevSnap) return;
  const now = performance.now();
  const rx = socket?.rx || { text: 0, binary: 0, bytes: 0 };
  const snap = { t: now, text: rx.text, binary: rx.binary, bytes: rx.bytes, state: stateMsgs, vizIn: vizStats.frames, vizDraw: vizStats.draws, frames, slow };
  if (prevSnap) {
    const dt = (now - prevSnap.t) / 1000;
    rates = {};
    for (const k of Object.keys(snap)) if (k !== 't') rates[k] = (snap[k] - prevSnap[k]) / dt;
    rates.measured = monitoring && prevSnap.monitoring;
  }
  prevSnap = { ...snap, monitoring };
  startMonitor();
  autoTune();
}, 1000);

function autoTune() {
  if (devicePrefs().vizFps !== 'auto' || !rates.measured || document.hidden) return;
  const keys = vizOnScreen();
  if (!keys || rates.vizDraw < 1) return; // nothing moving: nothing to judge
  const fps = rates.frames;
  refresh = Math.max(refresh * 0.995, fps); // the display's refresh rate (60, 90, 120…), roughly
  const struggling = fps < refresh * 0.8 || rates.slow > 2;
  const smooth = fps >= refresh * 0.92 && rates.slow < 0.5;
  let i = STEPS.indexOf(autoFps);
  if (struggling) {
    good = 0;
    if (++bad >= 2 && i > 0) { autoFps = STEPS[i - 1]; bad = 0; needGood = 10; sendPrefs(); }
  } else if (smooth) {
    bad = 0;
    // only ask for more if the server is actually keeping up with what we ask now
    const perKey = rates.vizIn / keys;
    if (++good >= needGood && i < STEPS.length - 1 && perKey >= autoFps * 0.85) { autoFps = STEPS[i + 1]; good = 0; needGood = 5; sendPrefs(); }
  } else { good = 0; bad = 0; }
}

// ── reporting ──
const mean = (a) => (a.length ? a.reduce((x, y) => x + y, 0) / a.length : null);

export function report() {
  const sorted = [...rtts].sort((a, b) => a - b);
  let jitter = null;
  if (rtts.length > 1) jitter = mean(rtts.slice(1).map((v, i) => Math.abs(v - rtts[i])));
  let cpu = null;
  if (server && serverPrev && server.cpuMs != null && serverPrev.cpuMs != null && server.at > serverPrev.at) {
    cpu = ((server.cpuMs - serverPrev.cpuMs) / (server.at - serverPrev.at)) * 100;
  }
  const p = devicePrefs();
  return {
    rtt: { last: rtts.at(-1) ?? null, avg: mean(rtts), p95: sorted.length ? sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))] : null, jitter, samples: rtts.length },
    press: pressLog.at(-1) || null,
    pressAvg: mean(pressLog.map((x) => x.total)),
    rates,
    viz: { setting: p.vizFps, fps: wantedVizFps(), quality: p.vizQuality, smooth: p.vizSmooth, keys: vizOnScreen() },
    server, cpu,
    reconnects: Math.max(0, (socket?.connects || 1) - 1),
    device: { screen: `${innerWidth}×${innerHeight} @${(window.devicePixelRatio || 1).toFixed(2)}x`, refresh: Math.round(refresh), agent: navigator.userAgent },
  };
}

const ms = (v) => (v == null ? '–' : `${Math.round(v)} ms`);
const num = (v, d = 0) => (v == null || !Number.isFinite(v) ? '–' : v.toFixed(d));
const dur = (s) => { s = Math.floor(s || 0); const hh = Math.floor(s / 3600); const mm = Math.floor((s % 3600) / 60); return hh ? `${hh}h${String(mm).padStart(2, '0')}m` : `${mm}m${String(s % 60).padStart(2, '0')}s`; };

/** The numbers as terminal lines. */
export function lines() {
  const r = report();
  const R = r.rates;
  const s = r.server;
  return [
    `LINK   rtt ${ms(r.rtt.last)} · avg ${ms(r.rtt.avg)} · p95 ${ms(r.rtt.p95)} · jitter ${ms(r.rtt.jitter)}`,
    `PRESS  ${r.press ? `${ms(r.press.total)} round trip (avg ${ms(r.pressAvg)}) · action ${r.press.server ?? '–'} ms on server` : 'press a key to measure'}`,
    `RX     ${num(R.text)} msg/s · ${num(R.binary)} frames/s · ${num((R.bytes || 0) / 1024, 1)} KB/s · ${num(R.state)} key updates/s`,
    `VIZ    ${r.viz.keys} on screen · in ${num(R.vizIn)}/s · drawn ${num(R.vizDraw)}/s · asking ${r.viz.setting === 'auto' ? `AUTO ${r.viz.fps}` : r.viz.fps}/s · ${r.viz.quality}${r.viz.smooth ? ' · smooth' : ''}`,
    `SCREEN ${R.measured ? `${num(R.frames)} fps · slow frames ${num(R.slow)}/s` : 'not measured'} · ${r.device.screen}`,
    `SERVER ${s ? `cpu ${num(r.cpu, 1)}% · mem ${num(s.rssMb, 1)} MB · up ${dur(s.uptime)} · decks ${s.clients} · live keys ${s.liveKeys}${s.pausedKeys ? ` (${s.pausedKeys} paused)` : ""}${s.plugins?.error ? ` · ${s.plugins.error} plugin error(s)` : ''}` : 'waiting…'}`,
    `THIS   ${s ? `${s.me.address} · got ${s.me.text} msg + ${s.me.binary} frames · skipped ${s.me.skipped} · queued ${s.me.queued} · ` : ''}reconnects ${r.reconnects}`,
  ];
}

// ── overlay on the deck ──
let host = null;
let overlay = null;
let overlayTimer = 0;
let stopWatch = null;

/** The live deck's root (null when the deck isn't showing). */
export function setOverlayHost(el) { host = el; syncOverlay(); }

function syncOverlay() {
  const on = devicePrefs().debug && host?.isConnected;
  if (on && !overlay) {
    overlay = h('pre.dbg', { 'aria-hidden': 'true' });
    host.append(overlay);
    stopWatch = watch();
    overlayTimer = setInterval(() => { if (overlay) overlay.textContent = lines().join('\n'); }, 500);
    overlay.textContent = lines().join('\n');
  } else if (!on && overlay) {
    overlay.remove(); overlay = null; clearInterval(overlayTimer); stopWatch?.(); stopWatch = null;
  } else if (on && overlay.parentNode !== host) host.append(overlay);
}

onDevicePref((k) => {
  if (k === 'debug') syncOverlay();
  if (k === 'vizFps') { autoFps = 30; good = bad = 0; sendPrefs(); }
  if (k === 'vizQuality' || k === 'vizSmooth') vizRefresh();
});
document.addEventListener('visibilitychange', () => { sendPrefs(); startMonitor(); });
document.addEventListener('phosphor:idle', () => sendPrefs());
