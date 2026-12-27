// Steam → Game Dashboard: art, name and how long it's been played. Built once per game and size;
// after that only the numbers change, so a ticking session doesn't redraw the picture every second.
import { h } from './ui.js';

const HTML = { session: 'Session', today: 'Today', week: '7 days', total: 'Total' };

/** g: size in cells. art(src, cls, px) draws a picture in the deck's art style. */
export function gameView(st, g, art, fit) {
  const d = st.game;
  const small = g.w * g.h <= 1; // one cell: the session, or today
  const flat = g.h < 2;
  const days = d.days || [];
  const graph = g.w >= 3 && g.h >= 2;
  const stat = (f) => h('div.g-stat', {}, h('span', {}, HTML[f]), h('b', { dataset: { f } }, d[f]));
  const root = h(`div.g${small ? '.g-small' : flat ? '.g-flat' : ''}${graph ? '.g-graph' : ''}${g.w === 1 && g.h > 1 ? '.g-slim' : ''}`, {},
    d.art ? art(d.art, 'g-art', Math.min(360, 120 * g.w)) : null, h('div.g-shade'),
    h('div.g-top', {}, h('span.g-state'), fit(h('span.g-name', {}, d.name))),
    h('div.g-main', {}, h('b.g-big'), h('span.g-what')),
    small ? null : h('div.g-stats', {}, ['today', 'week', 'total'].map(stat)),
    graph ? h('div.g-days', { 'aria-hidden': 'true' }, days.map((_, i) => h('div', {}, h('i'), h('span', {}, d.labels?.[i] || '')))) : null);
  tickGame(root, st);
  return root;
}

export function tickGame(root, st) {
  const d = st.game;
  const put = (sel, text) => { const el = root.querySelector(sel); if (el && el.textContent !== text) el.textContent = text; };
  root.classList.toggle('playing', !!d.running);
  put('.g-state', d.running ? 'Now playing' : 'Last played');
  put('.g-big', d.session);
  put('.g-what', d.running ? 'this session' : 'last session');
  for (const el of root.querySelectorAll('[data-f]')) if (el.textContent !== d[el.dataset.f]) el.textContent = d[el.dataset.f];
  const top = Math.max(60, ...(d.days || [0])); // a full bar is the longest day, at least an hour
  root.querySelectorAll('.g-days i').forEach((el, i) => { el.style.height = `${d.days[i] ? Math.max(4, (d.days[i] / top) * 100) : 0}%`; });
}

export const gameSig = (st) => { const d = st.game || {}; return [d.name, d.art, (d.labels || []).join('')].join('|'); };
