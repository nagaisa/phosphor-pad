// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, hexColor, acts, pfp, kicker, countOf, vars, alert }) {
  /** Rubber stamp: a sheet of paper, the name slammed on in ink, the details typed under it. */
  function stamp(list, onDismiss) {
    const a = list[0];
    const d = new Date();
    return h('div.al-stamp', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.st-sheet', {},
        h('div.st-head', {}, h('span', {}, kicker(a)), h('span', {}, `${d.getDate()}.${d.getMonth() + 1}.${d.getFullYear()}`), h('span', {}, countOf(list) || 'No. 1')),
        h('div.st-ink', {},
          pfp(a, 'pf-stamp'),
          h(`div.st-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
          a.value ? h('div.st-value', {}, a.value) : null),
        a.detail ? h('div.st-sub', {}, a.detail) : null,
        h('div.st-btns', {}, ...acts(a, onDismiss, 'button.st-btn'), h('button.st-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Filed'))));
  }

  // Paper: fibres and a faint tooth, tinted with the ink colour.
  function paper(ink) {
    const c = encodeURIComponent(hexColor(ink) || '#222222');
    return `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='220' height='220'%3E%3Cfilter id='n'%3E%3CfeTurbulence type='fractalNoise' baseFrequency='.9' numOctaves='2' seed='4'/%3E%3CfeColorMatrix values='0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 -1.6 1.1'/%3E%3C/filter%3E%3Crect width='220' height='220' filter='url(%23n)' opacity='.16' fill='${c}'/%3E%3Cg stroke='${c}' stroke-opacity='.07' fill='none'%3E%3Cpath d='M12 40c30 6 52-4 80 2M140 160c24-8 40 4 70-2M30 190c18 4 30-6 52-1M150 30c14 10 30 8 50 14'/%3E%3C/g%3E%3C/svg%3E")`;
  }

  alert('stamp', stamp);
  vars((t) => ({ '--paper': paper(t.accent) }));
}
