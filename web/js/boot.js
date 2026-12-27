// The startup sequence when the deck opens, or comes back after a long time away (Settings → Look → Behaviour).
//   terminal  a computer starting up: memory count, every plugin by name, a loading bar
//   quick     a few lines of text
//   auto      the one that suits the look (each theme pack says for which looks its own do)
// Theme packs add the rest. Tap or press a key to skip.
import { viewTheme } from './looks.js';
import { S } from './store.js';
import { h } from './ui.js';
import { reportProblem } from './api.js';
import { define, drawWith, drawer, matching, styles } from './packs.js';

/** Every boot screen to choose from, "Match the look" first. */
export const bootStyles = () => [{ value: 'auto', label: 'Match the look' }, ...styles('bootStyle')];

/** The boot for a look: its own pick, or one that fits how it looks. */
const bootFor = (t) => (drawer('bootStyle', t.bootStyle) ? t.bootStyle : matching('boot', t) || 'terminal');
const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
let showing = null;

function facts() {
  const on = (S.plugins || []).filter((p) => p.status === 'active');
  const pages = Object.values(S.deck.pages);
  return { version: S.version || '3', plugins: on.map((p) => p.name), bad: (S.plugins || []).filter((p) => p.status === 'error').map((p) => p.name),
    pages: pages.length, keys: pages.reduce((n, p) => n + p.keys.length, 0), host: S.server?.host || location.host };
}

/** Runs steps after each other: [ms to wait first, what to do]. Returns a way to stop. */
function play(steps, done) {
  let i = 0; let timer = 0;
  const next = () => { if (i >= steps.length) { done(); return; } const [ms, fn] = steps[i++]; timer = setTimeout(() => { fn(); next(); }, ms); };
  next();
  return () => clearTimeout(timer);
}

const dots = (label, n = 26) => `${label} ${'.'.repeat(Math.max(3, n - label.length))} `;

function quick(f) {
  const pre = h('pre');
  const lines = [`PHOSPHOR v${f.version}`, '', 'MEMORY TEST ........ 640K OK', `LOADING PLUGINS .... ${f.plugins.length} ACTIVE`, `READING DECK ....... ${f.pages} PAGES / ${f.keys} KEYS`, `LINK ............... ${f.host}`, '', 'READY.'];
  return { body: [pre, h('span.cursor')], steps: [...lines.map((l) => [110, () => { pre.textContent += `${l}\n`; }]), [450, () => {}]] };
}

const LOGO = ['█▀█ █ █ █▀█ █▀▀ █▀█ █ █ █▀█ █▀█', '█▀▀ █▀█ █ █ ▀▀█ █▀▀ █▀█ █ █ █▀▄', '▀   ▀ ▀ ▀▀▀ ▀▀▀ ▀   ▀ ▀ ▀▀▀ ▀ ▀'];

function terminal(f) {
  const logo = h('pre.bt-logo', {}, LOGO.join('\n'));
  const log = h('div.bt-log');
  const bar = h('span.bt-fill'); const pct = h('span');
  const foot = h('div.bt-foot', {}, h('span', {}, 'LOADING DECK'), h('div.bt-bar', {}, bar), pct);
  const say = (text, mark = '', cls = '') => { const m = h(`b${cls}`, {}, mark); log.append(h('div', {}, text, m)); while (log.children.length > 60) log.firstChild.remove(); log.scrollTop = log.scrollHeight; return m; };
  const steps = [[250, () => say(`PHOSPHOR BIOS v${f.version}`)], [120, () => say('')]];
  let mem;
  steps.push([120, () => { mem = say(dots('MEMORY TEST'), '0K'); }]);
  for (let k = 64; k <= 640; k += 64) steps.push([45, () => { mem.textContent = k < 640 ? `${k}K` : '640K OK'; }]);
  steps.push([140, () => say(dots('PHOSPHOR COATING'), 'OK')], [90, () => say(dots('ELECTRON GUN'), 'WARM')], [120, () => say(dots('LINK'), f.host)], [120, () => say('')]);
  const total = f.plugins.length + f.bad.length;
  const each = Math.min(75, 1100 / Math.max(1, total)); // the same length however many there are
  let n = 0;
  const load = (name, ok) => [each, () => { n++; say(dots(`  ${name}`.toUpperCase()), ok ? 'OK' : 'FAILED', ok ? '' : '.bad'); const p = Math.round((n / total) * 100); bar.style.width = `${p}%`; pct.textContent = `${p}%`; }];
  steps.push(...f.plugins.map((p) => load(p, true)), ...f.bad.map((p) => load(p, false)));
  steps.push([160, () => say('')], [60, () => say(`${f.pages} PAGES, ${f.keys} KEYS. READY.`)], [650, () => {}]);
  return { body: [logo, log, foot], steps };
}

define('bootStyle', [{ value: 'terminal', label: 'Terminal' }, { value: 'quick', label: 'Short text' }]);
drawWith('bootStyle', 'terminal', terminal);
drawWith('bootStyle', 'quick', quick);

/** For theme packs: the logo in blocks, and the plugins to list, each [name, whether it works]. */
export const bootParts = { LOGO, units: (f) => [...f.plugins.map((p) => [p, true]), ...f.bad.map((p) => [p, false])] };

/** Shows the sequence over `root`. Returns nothing; it removes itself. */
export function startBoot(root, { preview = false, style: want = null } = {}) {
  const t = S.deck ? viewTheme() : undefined;
  if (!t || showing || (!preview && (t.boot === false || calm()))) return;
  let style = want && drawer('bootStyle', want) ? want : bootFor(t);
  let made;
  try { made = drawer('bootStyle', style)(facts()); } catch (err) { reportProblem(`boot screen ${style}: ${err.message}`); style = 'terminal'; made = terminal(facts()); }
  const { body, steps } = made;
  let stop = () => {};
  const key = (e) => { if (preview || e.key === 'Escape' || e.key === ' ' || e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); done(); } };
  const done = () => {
    if (showing !== el) return;
    showing = null; stop(); document.removeEventListener('keydown', key, true);
    el.classList.add('out'); setTimeout(() => el.remove(), 350);
  };
  const el = h(`div.boot.boot-${style}${preview ? '.preview' : ''}`, { role: 'status', 'aria-label': 'Starting', onPointerdown: (e) => { e.stopPropagation(); e.preventDefault(); done(); }, onClick: (e) => e.stopPropagation() }, body);
  showing = el;
  document.addEventListener('keydown', key, true);
  root.append(el);
  stop = play(steps, done);
}
