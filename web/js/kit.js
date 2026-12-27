// What a theme pack's pack.js can use (docs/THEMEPACKS.md). Packs get it as an argument and import nothing
// from Phosphor, so these names are the ones to keep working.
import { h } from './ui.js';
import { S } from './store.js';
import { viewTheme } from './looks.js';
import { hexColor, lum } from './color.js';
import { reportProblem } from './api.js';
import { bootParts } from './boot.js';
import { alertParts } from './alerts.js';
import { pressLayer } from './deck.js';
import { useKit } from './packs.js';

/** Things should hold still: the battery saver is on, or the device asks for less motion. */
const calm = () => document.documentElement.dataset.saver === 'on' || matchMedia('(prefers-reduced-motion: reduce)').matches;
const hhmm = () => { const d = new Date(); return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };

useKit({
  h, calm, hhmm, hexColor, lum,
  theme: viewTheme,          // the theme on this screen
  deck: () => S.deck,        // the whole deck: layouts, keys
  ...bootParts, ...alertParts, pressLayer,
}, reportProblem);
