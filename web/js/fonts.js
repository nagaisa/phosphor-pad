// Fonts: built-in stacks (fonts already on the device, nothing downloaded), fonts you upload
// (served by Phosphor, so they work on every phone and tablet too) and fonts installed on a device.
//
// A font value is one of:
//   'mono' | 'typewriter' | … – a built-in stack
//   'custom:<id>'             – an uploaded font from theme.fonts
//   'local:<family>'          – a font installed on the device showing the deck (only works there)

export const BUILTIN = [
  ['mono', 'Terminal', 'var(--mono)'],
  ['typewriter', 'Typewriter', '"Courier Prime", "Courier New", Courier, "Nimbus Mono PS", "Liberation Mono", monospace'],
  ['narrow', 'Narrow', '"Iosevka Term", "Iosevka", "Ubuntu Mono", "PT Mono", "Liberation Mono", monospace'],
  ['sans', 'Display', '"Share Tech Mono", "Eurostile", "Bank Gothic", ui-sans-serif, system-ui, sans-serif'],
  ['rounded', 'Rounded', '"Comfortaa", "Varela Round", "Nunito", ui-rounded, "SF Pro Rounded", system-ui, sans-serif'],
  ['condensed', 'Condensed', '"Roboto Condensed", "Noto Sans Condensed", "Liberation Sans Narrow", "Arial Narrow", "Nimbus Sans Narrow", sans-serif'],
  ['serif', 'Serif', 'Georgia, "Noto Serif", "Liberation Serif", "Times New Roman", serif'],
  ['system', 'System', 'system-ui, -apple-system, "Segoe UI", Roboto, "Noto Sans", sans-serif'],
];
const STACKS = Object.fromEntries(BUILTIN.map(([v, , s]) => [v, s]));

const SAFE_URL = /^\/uploads\/[0-9a-f]{8,40}\.(ttf|otf|woff2?)$/;
export const family = (f) => `phosphor-font-${f.id}`;
const quote = (s) => `"${String(s).replace(/["\\\n;{}]/g, '')}"`;

/** CSS font-family for a font value. Unknown or missing fonts fall back to the terminal font. */
export function fontStack(v, theme) {
  if (typeof v === 'string' && v.startsWith('custom:')) {
    const f = (theme.fonts || []).find((x) => x.id === v.slice(7));
    return f && SAFE_URL.test(f.url) ? `${quote(family(f))}, var(--mono)` : 'var(--mono)';
  }
  if (typeof v === 'string' && v.startsWith('local:') && v.length > 6) return `${quote(v.slice(6))}, var(--mono)`;
  return STACKS[v] || STACKS.mono;
}

/** @font-face rules for the uploaded fonts. */
export function syncFontFaces(theme) {
  let el = document.getElementById('phosphor-fonts');
  if (!el) { el = document.createElement('style'); el.id = 'phosphor-fonts'; document.head.append(el); }
  const css = (theme.fonts || []).filter((f) => f && SAFE_URL.test(f.url) && /^[\w-]{1,40}$/.test(f.id))
    .map((f) => `@font-face { font-family: ${quote(family(f))}; src: url(${f.url}); font-display: swap; }`).join('\n');
  if (el.textContent !== css) el.textContent = css;
}

/** Options for a font picker: built-ins, uploaded fonts, then an installed font if one is set. */
export function fontOptions(theme, current, { same } = {}) {
  const opts = [];
  if (same) opts.push({ value: 'same', label: same });
  opts.push(...BUILTIN.map(([value, label]) => ({ value, label })));
  for (const f of theme.fonts || []) opts.push({ value: `custom:${f.id}`, label: `${f.name} (uploaded)` });
  if (typeof current === 'string' && current.startsWith('local:')) opts.push({ value: current, label: `${current.slice(6)} (installed)` });
  return opts;
}
