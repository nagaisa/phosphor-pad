// The screen shown while the deck has lost Phosphor (Settings → Look → When disconnected).
//   alert   hazard bars, a wall of warning cells and a big readout
//   caution moving caution bars down both sides, with the dimmed deck still visible
//   simple  only the small "Reconnecting…" label
// When Phosphor said why it's going, the reason can have a screen of its own:
//   terminate  a closing log, then TERMINATED, while the wall of cells goes dark
//   standby    the picture collapses like a tube switching off, then a calm, slowly breathing screen
import { S } from './store.js';
import { h } from './ui.js';

const GRACE = 1200;   // a blip shorter than this doesn't raise the alarm
const KNOWN = 300;    // …unless Phosphor said it was going
const RESTORED = 1100; // how long "link restored" stays

let el = null;       // the screen on the deck
let downAt = 0;
let timer = 0;       // grace period
let tick = 0;
let bye = null;      // what Phosphor said before it went: { reason, until }
let probes = [];     // how the last tries failed: 'refused' (at once) or 'silent' (no answer)
let probing = false;
let at = {};         // where the screen goes: { root, socket }
let hidden = false;  // "Hide" was pressed: stay out of the way until the next outage

// reason → [short label, explanation, big title (or "Signal lost")]
const REASONS = {
  reboot: ['System reboot', 'The host computer is restarting', 'Rebooting'],
  shutdown: ['System shutdown', 'The host computer was turned off', 'Powered off'],
  sleep: ['System asleep', 'The host computer went to sleep', 'Standby'],
  logout: ['Logged out', 'The desktop session ended', 'Session ended'],
  closed: ['Program closed', 'Phosphor was closed with Ctrl+C', 'Terminated'],
  terminal: ['Terminal closed', 'Phosphor’s terminal window was closed', 'Terminated'],
  stopped: ['Program stopped', 'Phosphor was told to stop', 'Terminated'],
  restart: ['Program restart', 'Phosphor is restarting and will be right back', 'Restarting'],
  refused: ['Not running', 'The host computer is on, but Phosphor isn’t. It may have crashed', 'Program lost'],
  silent: ['No answer', 'Can’t reach the host computer. It may be off, asleep or on another network'],
  offline: ['No network', 'This device isn’t connected to a network'],
};

// Reasons that can have their own screen → [the look's setting, the screen it picks by itself]
const OWN = {
  closed: ['offlineClosed', 'terminate'], terminal: ['offlineClosed', 'terminate'], stopped: ['offlineClosed', 'terminate'],
  restart: ['offlineClosed', 'standby'],
  shutdown: ['offlinePower', 'standby'], reboot: ['offlinePower', 'standby'], logout: ['offlinePower', 'standby'],
  sleep: ['offlineSleep', 'standby'],
};

function reason() {
  if (navigator.onLine === false && !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) return 'offline';
  if (bye && Date.now() < bye.until) return bye.reason;
  // a computer that's off can also fail quickly now and then: only believe "refused" twice in a row
  if (probes.length < 2) return null;
  return probes.includes('silent') ? 'silent' : 'refused';
}

/** Without a goodbye, how it fails tells the two apart: a running computer refuses at once. */
async function probe() {
  if (probing || bye) return;
  probing = true;
  const t0 = performance.now();
  const quit = new AbortController();
  const t = setTimeout(() => quit.abort(), 4000);
  let how = null;
  try { await fetch('/api/status', { signal: quit.signal, cache: 'no-store' }); } catch { how = performance.now() - t0 < 1200 ? 'refused' : 'silent'; }
  clearTimeout(t);
  probing = false;
  if (how && downAt) probes = [...probes, how].slice(-2);
  paintReason();
}

function paintReason() {
  const r = REASONS[reason()];
  const pill = document.querySelector('.conn-t');
  if (pill) pill.textContent = r && downAt ? `Reconnecting… ${r[0]}` : 'Reconnecting…';
  if (!el) return;
  if (el.dataset.style !== styleOf(reason())) { show(at.root, at.socket); return; } // this reason has another screen
  label(el, reason());
}

/** What the screen says for a reason: [title, message, word], as written by Phosphor. */
export function wordsOf(why) {
  const r = REASONS[why];
  return [r?.[2] || 'Signal lost', r?.[1] || 'No connection to Phosphor', styleOf(why) === 'terminate' ? 'Halted' : 'No link'];
}

/** Settings → Look → Behaviour → Your own words: reason → its name there. The ones that look alike share theirs. */
export const WORDS = [['silent', 'Signal lost'], ['refused', 'Phosphor crashed'], ['closed', 'Phosphor closed'], ['restart', 'Phosphor restarting'], ['shutdown', 'Computer shut down'], ['reboot', 'Computer restarting'], ['logout', 'Logged out'], ['sleep', 'Computer asleep']];
const SHARED = { terminal: 'closed', stopped: 'closed', offline: 'silent' };
const own = (why) => S.deck?.theme.offlineText?.[why ? SHARED[why] || why : 'silent'] || {};

function label(root, why) {
  const mine = own(why); const [title, sub] = wordsOf(why);
  const t = root.querySelector('.off-title');
  root.querySelector('.off-why').textContent = REASONS[why]?.[0] || 'Code 503';
  root.querySelector('.off-sub').textContent = mine.text || sub;
  t.textContent = mine.title || title;
  fitTitle(root);
}

/** A long title gets smaller until it fits. */
function fitTitle(root) {
  const t = root.querySelector('.off-title');
  t.style.setProperty('--fit', 1);
  if (t.isConnected && t.scrollWidth > t.clientWidth) t.style.setProperty('--fit', (t.clientWidth / t.scrollWidth * 0.98).toFixed(3));
}

const plain = (s) => s.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

/** The screen for a reason. "Automatic" fits the reason, unless the look only wants the small label. */
export function styleOf(why) {
  const t = S.deck?.theme || {};
  const main = t.offlineStyle || 'alert';
  const own = OWN[why];
  if (!own) return main;
  const want = t[own[0]] || 'auto';
  return want !== 'auto' ? want : main === 'simple' ? 'simple' : own[1];
}
const two = (n) => String(n).padStart(2, '0');
function span(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${two(Math.floor(s / 60))}:${two(s % 60)}`;
}

/** A honeycomb that fills any screen shape; some cells pulse, spreading out from the middle. */
export function cells(text) {
  const W = 1200; const H = 900; const R = 62; const dx = R * 1.5; const dy = R * Math.sqrt(3);
  const pts = (cx, cy, r) => Array.from({ length: 6 }, (_, i) => `${(cx + r * Math.cos(i * Math.PI / 3)).toFixed(1)},${(cy + r * Math.sin(i * Math.PI / 3)).toFixed(1)}`).join(' ');
  let out = '';
  for (let c = 0; c * dx <= W + R; c++) {
    for (let r = 0; r * dy <= H + dy; r++) {
      const x = c * dx; const y = r * dy + (c % 2 ? dy / 2 : 0);
      const lit = (c * 7 + r * 5) % 4 !== 0;
      const far = Math.hypot(x - W / 2, y - H / 2) / 260;
      out += `<polygon points="${pts(x, y, R - 4)}"${lit ? ` class="lit" style="--far:${far.toFixed(2)}"` : ''}/>`;
      if (lit && (c + r) % 3 === 0) out += `<text x="${x.toFixed(1)}" y="${(y + 4).toFixed(1)}">${text}</text>`;
    }
  }
  return `<svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid slice">${out}</svg>`;
}

const LOG = { closed: '^C', terminal: 'Hangup', stopped: 'Stop' };
/** The closing log: its lines appear one after another. */
const closing = (why, word) => h('div.off-log', { 'aria-hidden': 'true' },
  [`> ${LOG[why] || 'Disconnect'}`, 'Closing plugins', 'Releasing keys', 'Stopping core'].map((t, i) => h('div', { style: { animationDelay: `${i * 0.28}s` } },
    h('span', {}, t), i ? h('i') : null, i ? h('b', {}, i === 3 ? word : 'Done') : null)));

function build(style, why, { onRetry, onHide }) {
  const bar = (side) => h(`div.off-bar.${side}`, { 'aria-hidden': 'true' }, h('i'));
  const word = own(why).word || wordsOf(why)[2];
  const out = { down: h('b', {}, '00:00'), tries: h('b', {}, '00'), next: h('b', {}, '--') };
  const root = h(`div.off.off-${style}`, { 'data-color': S.deck?.theme.offlineColor || 'warning', 'data-style': style },
    style === 'alert' || style === 'terminate' ? h('div.off-cells', { 'aria-hidden': 'true', html: cells(plain(word.toUpperCase())) }) : null,
    style === 'alert' ? [bar('top'), bar('bottom')] : style === 'caution' ? [bar('left'), bar('right')] : null,
    style === 'standby' ? h('div.off-tube', { 'aria-hidden': 'true' }) : null,
    h('div.off-panel', {},
      h('div.off-kick', {}, h('span', {}, { terminate: `Process ${word}`, standby: 'Notice' }[style] || 'Warning'), h('span.off-why', {}, 'Code 503')),
      style === 'terminate' ? closing(why, word) : null,
      h('div.off-title', { role: 'status' }, 'Signal lost'),
      h('div.off-sub', {}, 'No connection to Phosphor'),
      style === 'standby' && (why === 'reboot' || why === 'restart') ? h('div.off-wait', { 'aria-hidden': 'true' }, h('i')) : null,
      h('div.off-stats', { 'aria-hidden': 'true' },
        h('div', {}, h('span', {}, 'Down'), out.down), h('div', {}, h('span', {}, 'Attempt'), out.tries), h('div', {}, h('span', {}, 'Retry in'), out.next)),
      h('div.off-btns', {},
        h('button', { type: 'button', onClick: onRetry }, 'Retry now'),
        h('button', { type: 'button', onClick: onHide }, 'Hide'))));
  label(root, why);
  root.paint = (ms, tries, wait) => {
    out.down.textContent = span(ms);
    out.tries.textContent = two(tries);
    out.next.textContent = wait == null ? '--' : wait > 0 ? `${(wait / 1000).toFixed(1)}s` : 'NOW';
  };
  return root;
}

function remove() {
  clearInterval(tick);
  el?.remove();
  el = null;
}

function show(root, socket) {
  remove();
  const style = styleOf(reason());
  if (hidden || style === 'simple' || !root?.isConnected) return;
  el = build(style, reason(), { onRetry: () => socket.retry(), onHide: () => { hidden = true; remove(); } });
  const paint = () => el?.paint(Date.now() - downAt, socket.failed, socket.ws?.readyState === 1 ? null : socket.nextAt - Date.now());
  paint();
  tick = setInterval(paint, 100);
  root.append(el);
  fitTitle(el);
}

/** The link is down (called again after every failed attempt, and when the deck is redrawn). */
export function linkDown(root, socket) {
  if (!downAt) { downAt = Date.now(); hidden = false; probes = []; if (bye && Date.now() < bye.until) bye.until = Infinity; else bye = null; } // once we're down, the goodbye was true
  probe();
  paintReason();
  if (!root || el?.isConnected) return;
  at = { root, socket };
  clearTimeout(timer);
  timer = setTimeout(() => { if (downAt) show(root, socket); }, Math.max(0, downAt + (bye ? KNOWN : GRACE) - Date.now()));
}

/** Phosphor says it's about to go (or, with no reason, that it was called off or the computer woke up). */
export function noteBye(m, root, socket) {
  const slept = bye?.reason === 'sleep';
  bye = m.reason in REASONS ? { reason: m.reason, until: Date.now() + (m.ttl || 60000) } : null;
  if (bye?.reason === 'sleep') { bye.until = Infinity; linkDown(root, socket); } // a sleeping computer keeps the connection open
  else if (!bye && slept && socket.ws?.readyState === 1) linkUp();
  else paintReason();
}

/** Back again. Says how long it was gone, in ms. */
export function linkUp() {
  const gone = downAt ? Date.now() - downAt : 0;
  clearTimeout(timer);
  bye = null;
  downAt = 0;
  paintReason();
  if (!el) return gone;
  clearInterval(tick);
  const old = el;
  el = null;
  old.classList.add('restored');
  old.querySelector('.off-kick').replaceChildren(h('span', {}, 'All clear'), h('span', {}, 'Code 200'));
  old.querySelector('.off-title').textContent = 'Link restored';
  old.querySelector('.off-title').style.removeProperty('--fit');
  old.querySelector('.off-sub').textContent = 'Connected to Phosphor';
  setTimeout(() => old.classList.add('out'), RESTORED - 300);
  setTimeout(() => old.remove(), RESTORED);
  return gone;
}

/** Settings → Preview: the screen for a reason over everything, until it's tapped. */
export function previewOffline(why, look = null) {
  const style = look || styleOf(why);
  if (style === 'simple') return;
  const t0 = Date.now();
  const p = build(style, why, {});
  const paint = () => { const ms = Date.now() - t0; p.paint(ms, 1 + Math.floor(ms / 3000), 3000 - (ms % 3000)); };
  const key = (e) => { e.preventDefault(); e.stopPropagation(); close(); };
  const id = setInterval(paint, 100);
  const close = () => { clearInterval(id); document.removeEventListener('keydown', key, true); p.remove(); };
  p.classList.add('preview');
  p.querySelector('.off-btns').replaceChildren(h('span', {}, 'Preview: tap to close'));
  p.addEventListener('click', close);
  document.addEventListener('keydown', key, true);
  paint();
  document.body.append(p);
  fitTitle(p);
}
