// Vibration, for presses and alerts: on for the deck in Settings → Look, its length and style per device in
// Settings → Device. Works in Chrome and most other browsers on Android; iPhones and iPads have none for web pages.
// Chrome sends it to Android as media vibration, and not at all while the phone's ringer is on silent. The buzz
// Android gives a long press by itself is separate, and still works then.
import { S } from './store.js';
import { devicePrefs } from './prefs.js';

/** How a press feels. pattern(ms): lengths of buzz, pause, buzz… */
const STYLES = {
  single: { label: 'Single', help: 'One buzz.', pattern: (ms) => [ms] },
  key: { label: 'Key', help: 'One when you press and a shorter one when you let go, like a real key.', pattern: (ms) => [ms], lift: (ms) => [ms * 0.6] },
  double: { label: 'Double', help: 'Two quick ones.', pattern: (ms) => [ms, 60, ms] },
  heartbeat: { label: 'Heartbeat', help: 'A short one, then a longer one.', pattern: (ms) => [ms, 90, ms * 2] },
  purr: { label: 'Purr', help: 'A row of tiny ones.', pattern: (ms) => [ms / 2, 25, ms / 2, 25, ms / 2, 25, ms / 2] },
};
export const vibrateStyles = () => Object.entries(STYLES).map(([value, s]) => ({ value, label: s.label }));
export const styleHelp = (v) => (STYLES[v] || STYLES.single).help;

/** How long each kind lasts, next to a tap. The others are always one buzz, so they feel different. */
const KINDS = { double: 1.3, hold: 1.8, fail: 2.5, tick: 0.6 };

export const canVibrate = () => typeof navigator.vibrate === 'function';
const wanted = () => canVibrate() && S.deck?.theme.haptics && devicePrefs().vibrate !== 'off';
const base = () => Math.max(5, Math.min(150, Number(devicePrefs().vibrateMs) || 20));
const style = () => STYLES[devicePrefs().vibrateStyle] || STYLES.single;
const send = (pattern) => navigator.vibrate(pattern.map((n) => Math.max(5, Math.round(n))));

let lift = 0; // the press waiting for its finger to lift ("Key")
/** Vibrates for "tap", "double", "hold", "fail" or "tick" (a step on a fader), if it's on (always: even if the deck has it off, to try it in the settings). */
export function buzz(kind = 'tap', { always = false } = {}) {
  if (always ? !canVibrate() : !wanted()) return;
  const pattern = kind === 'tap' ? style().pattern(base()) : [base() * (KINDS[kind] || 1)];
  if (kind !== 'tap') lift++; // a long press has its own
  // the page's first touch only counts once the finger lifts
  if (navigator.userActivation && !navigator.userActivation.hasBeenActive) {
    window.addEventListener('pointerup', () => setTimeout(() => send(pattern)), { once: true });
    return;
  }
  send(pattern);
  if (kind === 'tap' && style().lift) {
    const mine = ++lift; const at = performance.now(); const ms = base();
    window.addEventListener('pointerup', () => {
      // after a very quick tap, a moment later: a new one would cut off the first
      setTimeout(() => { if (mine === lift) send(style().lift?.(ms) || [ms]); }, Math.max(0, ms + 40 - (performance.now() - at)));
    }, { once: true });
  }
}

export function buzzAlert() {
  if (wanted()) navigator.vibrate([80, 60, 80]);
}

/** For the settings: a press as it feels now. */
export function sampleVibration() {
  if (!canVibrate()) return;
  const s = style(); const ms = base();
  send(s.lift ? [...s.pattern(ms), 130, ...s.lift(ms)] : s.pattern(ms));
}

/** For the settings: a long one that anyone would feel, and what to check when nothing is felt. */
export function testVibration() {
  if (!canVibrate()) return { ok: false, text: 'This browser can’t vibrate. On Android, use Chrome. iPhones and iPads don’t allow it for web pages.' };
  if (!navigator.vibrate(500)) return { ok: false, text: 'The browser refused to vibrate.' };
  return { ok: true, text: 'You should feel one long buzz. If you do but not on a press, make it longer. If you don’t, the phone is blocking it: turn off silent, night or Do Not Disturb mode and battery saver, and turn up Media vibration in Android’s vibration settings. A buzz on long presses alone is Android’s own.' };
}
