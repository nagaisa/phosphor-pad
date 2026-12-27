// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, hexColor, acts, pfp, kicker, kindOf, dismissBtn, vars, alert }) {
  /** Breaking news: the deck dims, a lower third slides in with a red tag, and a ticker runs under it. */
  function breakingAlert(list, onDismiss) {
    const a = list[0];
    const now = new Date();
    const run = [a.title, a.detail, a.value].filter(Boolean).join('  ·  ');
    return h('div.al-news', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.nw-third', {},
        h('div.nw-top', {}, h('b.nw-tag', {}, a.level === 'warn' ? 'Alert' : kindOf(a).startsWith('twitch:live:') ? 'Live' : 'Breaking'),
          h('span.nw-kick', {}, kicker(a)), h('span.nw-clock', {}, `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`)),
        h('div.nw-main', {}, pfp(a, 'pf-news'),
          h('div.nw-text', {}, h(`div.nw-title${a.title.length > 22 ? '.long' : ''}`, {}, a.title), a.detail ? h('div.nw-sub', {}, a.detail) : null),
          h('div.al-btns.nw-btns', {}, ...acts(a, onDismiss, 'button.nw-btn'), dismissBtn(a, onDismiss, 'button.nw-btn'))),
        h('div.nw-ticker', {}, h('span.nw-run', {}, ...[0, 1].map(() => h('span', {}, `${run}   ▪   `))))));
  }

  // Mosaic: teletext-style blocks, a fixed scatter so it doesn't change between loads.
  function mosaic(a, b) {
    const A = encodeURIComponent(hexColor(a) || '#33ff66'); const B = encodeURIComponent(hexColor(b) || '#33ff66');
    let seed = 7; const rnd = () => { seed = (seed * 16807) % 2147483647; return seed / 2147483647; };
    let rects = '';
    for (let i = 0; i < 46; i++) {
      const x = Math.floor(rnd() * 24) * 10; const y = Math.floor(rnd() * 16) * 15;
      rects += `%3Crect x='${x}' y='${y}' width='${rnd() < 0.5 ? 10 : 20}' height='15' fill='${rnd() < 0.7 ? A : B}' opacity='${(0.05 + rnd() * 0.1).toFixed(2)}'/%3E`;
    }
    return `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='240' height='240'%3E${rects}%3C/svg%3E")`;
  }

  alert('breaking', breakingAlert);
  vars((t) => ({ '--mosaic': mosaic(t.accent, t.accent2 || t.accent) }));
}
