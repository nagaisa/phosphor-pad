// Settings that belong to this device rather than the deck (Settings → Device): a phone and a
// desktop showing the same deck may want different visualizer rates. Kept in localStorage.

const KEY = 'phosphor.device';
const DEFAULTS = {
  vizFps: 'auto',          // 'auto' | 60 | 30 | 20 | 15
  vizQuality: 'balanced',  // 'sharp' | 'balanced' | 'fast': canvas resolution
  vizSmooth: true,         // ease between frames on every screen refresh
  autoPages: true,         // follow the app in front (Auto Layouts plugin)
  idleAfter: 0,            // minutes without a touch before the idle screen; 0 = never
  idleStyle: 'clock',      // 'clock' | 'viz' | a theme pack's
  idleInfo: true,          // weather and now playing on the idle screen
  fit: 'fill',             // 'fill' (keys stretch to use the whole screen) | 'square' | 'look' (as the look says)
  alertsShow: 'all',       // 'all' | 'small' (full-screen looks as banners) | 'off': alerts on this device
  vibrate: 'on',           // 'off', or anything else for on: when the deck vibrates on press
  vibrateMs: 20,           // how long a tap's buzz is
  vibrateStyle: 'single',  // see vibrate.js
  debug: false,            // debug overlay on the deck
  profiler: false,         // profiler panel (profiler.js)
  saver: 'off',            // 'off' | 'on' | 'unplugged': battery saver
  keepOn: 'always',        // 'always' | 'charging' | 'never': hold the screen on while the deck shows
};

// What battery saver changes. Settings shows the stored values; everything else gets these.
const SAVER = { vizFps: 15, vizSmooth: false, vizQuality: 'fast' };

let prefs = { ...DEFAULTS };
try { Object.assign(prefs, JSON.parse(localStorage.getItem(KEY) || '{}')); } catch { /* private mode */ }
const listeners = new Set();
queueMicrotask(() => applySaver());

/** The settings in effect: battery saver, when it's on, overrides a few. */
export const devicePrefs = () => (saving() ? saverPrefs() : prefs);
/** The settings as chosen, for Settings → Device. */
export const storedPrefs = () => prefs;
let cached = null;
function saverPrefs() {
  if (cached?.from !== prefs) {
    const fps = prefs.vizFps === 'auto' ? SAVER.vizFps : Math.min(Number(prefs.vizFps) || SAVER.vizFps, SAVER.vizFps);
    cached = { from: prefs, value: { ...prefs, ...SAVER, vizFps: fps } };
  }
  return cached.value;
}

// ── battery ──
// Only some browsers say whether the device is charging (Chrome and Edge, also on Android; not Firefox or Safari).
let battery = null;
export const knowsBattery = () => !!battery;
export const charging = () => (battery ? battery.charging : null);
navigator.getBattery?.().then((b) => {
  battery = b;
  const changed = () => { applySaver(); for (const fn of listeners) fn('charging', b.charging); };
  b.addEventListener('chargingchange', changed);
  changed();
}).catch(() => {});

/** Battery saver is on now: always, or because the device is unplugged. */
export function saving() {
  return prefs.saver === 'on' || (prefs.saver === 'unplugged' && battery != null && !battery.charging);
}

let wasSaving = null;
function applySaver() {
  const now = saving();
  document.documentElement.dataset.saver = now ? 'on' : 'off';
  if (wasSaving === null || now === wasSaving) { wasSaving = now; return; }
  wasSaving = now;
  for (const fn of listeners) for (const k of ['saving', 'vizFps', 'vizQuality', 'vizSmooth']) fn(k, devicePrefs()[k]);
}

export function setDevicePref(key, value) {
  if (prefs[key] === value) return;
  prefs = { ...prefs, [key]: value };
  try { localStorage.setItem(KEY, JSON.stringify(prefs)); } catch { /* ignore */ }
  for (const fn of listeners) fn(key, value);
  if (key === 'saver') applySaver();
}

export function onDevicePref(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

/** Canvas pixels per CSS pixel for the chosen visualizer quality. */
export function vizPixelRatio() {
  const dpr = window.devicePixelRatio || 1;
  return { sharp: Math.min(dpr, 2), fast: Math.min(dpr, 1) * 0.75 }[devicePrefs().vizQuality] ?? Math.min(dpr, 1.5);
}
