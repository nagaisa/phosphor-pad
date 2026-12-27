// The weather key (plugin "weather"): now, details, the next hours or days, or a mix for big keys.
import { h } from './ui.js';
import { svg } from './icons.js';

const ICONS = { sun: 'sun', moon: 'moon', partly: 'cloud-sun', 'partly-night': 'cloud-moon', cloud: 'cloud', fog: 'cloud-fog',
  drizzle: 'cloud-drizzle', rain: 'cloud-rain', snow: 'cloud-snow', thunder: 'cloud-lightning' };
// for text (the status line): characters, forced to plain text so they glow like the rest instead of turning into emoji
const GLYPHS = { sun: '☀', moon: '☾', partly: '☁', 'partly-night': '☁', cloud: '☁', fog: '≡', drizzle: '☂', rain: '☂', snow: '❄', thunder: 'ϟ' };
export const wxGlyph = (kind) => `${GLYPHS[kind] || '☁'}︎`;

const deg = (v) => (v == null ? '–' : `${v}°`);
const compass = (d) => (d == null ? '' : ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'][Math.round(d / 45) % 8]);
const icon = (kind, cls = 'wx-ic') => h(`span.${cls}`, { html: svg(ICONS[kind] || 'cloud', 24, 1.8) });

/** Pick a layout for the key's shape when Show is Auto. */
function autoMode(g) {
  if (g.w >= 2 && g.h >= 2) return 'dash';
  if (g.h <= 1 && g.w >= 3) return 'hours';
  return 'now';
}

export function weatherView(st, g, title) {
  const wx = st.wx;
  let mode = st.wxShow || 'auto';
  if (mode === 'auto') mode = autoMode(g);
  const across = g.w > g.h;
  const root = h(`div.wx.wx-${mode}${across ? '.across' : ''}`);
  const now = wx.now || {}; const today = wx.today || {};
  const nowBlock = () => h('div.wx-now', {}, icon(now.icon),
    h('div.wx-main', {},
      h('span.wx-temp', {}, deg(now.temp)),
      h('span.wx-text', {}, now.text || ''),
      g.w * g.h > 1 || across ? h('span.wx-hl', {}, `H ${deg(today.hi)}  L ${deg(today.lo)}`) : null));
  // as many columns as fit: about two per key width
  const cols = Math.max(3, Math.min(12, Math.round(g.w * (g.h >= 2 ? 2.5 : 2.2))));
  const strip = (items, label, value) => h('div.wx-strip', {}, items.map((it) => h('div.wx-col', {},
    h('span.wx-lbl', {}, label(it)), icon(it.icon, 'wx-ic-sm'), h('span.wx-v', {}, value(it)))));
  const hours = () => strip((wx.hours || []).slice(0, cols), (it) => it.t, (it) => deg(it.temp));
  const days = () => strip((wx.days || []).slice(0, Math.min(cols, 6)), (it) => (it.d === 'Today' ? 'Today' : it.d.slice(0, 3)), (it) => `${deg(it.hi)} ${it.lo ?? '–'}`);

  const place = title || (st.wxPlace === false ? '' : wx.place); // a title you typed always shows
  if (place && (g.h >= 1 || across)) root.append(h('span.wx-place', {}, place));
  if (mode === 'now') root.append(nowBlock());
  else if (mode === 'hours') root.append(hours());
  else if (mode === 'days') root.append(days());
  else if (mode === 'dash') root.append(nowBlock(), days());
  else { // details
    const u = wx.units || {};
    const small = g.w * g.h < 2; // a 1×1 key: short labels, no units on the wind
    const facts = [[small ? 'Feel' : 'Feels', deg(now.feels)], [small ? 'Hum' : 'Humidity', now.humidity == null ? '–' : `${now.humidity}%`],
      ['Wind', now.wind == null ? '–' : small ? `${now.wind}${compass(now.windDir)}` : `${now.wind} ${u.wind || ''} ${compass(now.windDir)}`],
      ['Rain', today.rain == null ? '–' : `${today.rain}%`], ['Sunrise', today.sunrise || '–'], ['Sunset', today.sunset || '–']];
    root.append(h('div.wx-head', {}, icon(now.icon, 'wx-ic-sm'), h('span.wx-temp', {}, deg(now.temp)), h('span.wx-text', {}, now.text || '')),
      h('div.wx-facts', {}, facts.slice(0, g.w * g.h >= 2 ? 6 : 4).map(([k, v]) => h('div', {}, h('span.wx-lbl', {}, k), h('span.wx-v', {}, v)))));
  }
  return root;
}
