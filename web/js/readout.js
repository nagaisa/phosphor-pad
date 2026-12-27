// Big numbers on keys (Settings → Look → Numbers drawn as). Most ways to draw them are CSS; theme packs can
// also draw them piece by piece, such as seven-segment digits.
import { define, drawer } from './packs.js';

define('readout', [{ value: 'plain', label: 'Plain' }]);

const SEL = '.k-big, .k-val, .g-big, .wx-temp';
/** The numbers on a key as they are, for a readout that shows what changed; null for the others. */
export function readoutTexts(el, kind) {
  return drawer('readout', kind)?.flips ? [...el.querySelectorAll(SEL)].map((e) => e._raw ?? e.textContent) : null;
}
/** Draws the numbers on a key, after the key itself. */
export function drawReadouts(el, kind, before) {
  const how = drawer('readout', kind);
  if (!how) return;
  el.querySelectorAll(SEL).forEach((e, i) => {
    const text = e.textContent;
    if (!text) return;
    e._raw = text;
    how.draw(e, text, before?.[i]);
  });
}
