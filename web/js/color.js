// Colour helpers shared by the look (theme.js) and the backgrounds that follow it (effects.js).

/** A #rrggbb colour, or '' for anything else. */
export const hexColor = (v) => (typeof v === 'string' && /^#[0-9a-f]{6}$/i.test(v) ? v : '');

/** A CSS filter that redraws an image in shades of the phosphor colour (Album art → Tinted). */
export function tintFilter(hex) {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex || '');
  const n = m ? parseInt(m[1], 16) : 0x33ff66;
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255);
  const sat = Math.max(r, g, b) - Math.min(r, g, b);
  if (sat < 0.15) return 'grayscale(1) brightness(1.05)'; // white / grey phosphor
  return `grayscale(1) sepia(1) hue-rotate(${Math.round(hue(hex) - 38)}deg) saturate(${(1 + sat * 1.6).toFixed(2)})`; // sepia() starts out orange
}
/** A colour's hue in degrees. */
export function hue(hex) {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex || '');
  if (!m) return 130;
  const n = parseInt(m[1], 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255);
  const mx = Math.max(r, g, b); const d = mx - Math.min(r, g, b);
  if (!d) return 38;
  const hh = mx === r ? ((g - b) / d) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return (hh * 60 + 360) % 360;
}
/** How light a colour is, 0 (black) to 1 (white). */
export function lum(hex) {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex || '');
  if (!m) return 0;
  const n = parseInt(m[1], 16);
  return (0.2126 * ((n >> 16) & 255) + 0.7152 * ((n >> 8) & 255) + 0.0722 * (n & 255)) / 255;
}
