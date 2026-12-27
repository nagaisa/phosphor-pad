// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, pfp, kicker, countOf, cells, boot, alert }) {
  // Five by seven dots per letter, a row per number (top first, the left dot as the highest bit).
  const DOT_FONT = { P: [30, 17, 17, 30, 16, 16, 16], H: [17, 17, 17, 31, 17, 17, 17], O: [14, 17, 17, 17, 17, 17, 14], S: [15, 16, 16, 14, 1, 1, 30], R: [30, 17, 17, 30, 20, 18, 17] };

  /** Dot matrix: the name lights up dot by dot, column by column, then the light strips run round the edge. */
  function dotBoot(f) {
    const word = 'PHOSPHOR';
    const cols = word.length * 6 - 1;
    const cells = []; // by column
    const grid = h('div.bdm-word', { style: { gridTemplateColumns: `repeat(${cols}, 1fr)` } });
    for (let y = 0; y < 7; y++) {
      for (let x = 0; x < cols; x++) {
        const l = DOT_FONT[word[Math.floor(x / 6)]]; const bit = x % 6 < 5 && (l[y] >> (4 - (x % 6))) & 1;
        const dot = h(`i${bit ? '.lit' : ''}`);
        grid.append(dot);
        if (bit) (cells[x] ||= []).push(dot);
      }
    }
    const strips = h('div.bdm-strips', {}, h('i.st-tl'), h('i.st-tr'), h('i.st-r'), h('i.st-dot'), h('i.st-b'));
    const sub = h('div.bdm-sub', {}, h('i.bdm-red'), `${f.plugins.length} plugins · ${f.keys} keys`, f.bad.length ? ` · ${f.bad.length} not answering` : '');
    const steps = [[300, () => {}]];
    for (let x = 0; x < cols; x += 2) steps.push([28, () => { for (const d of [...(cells[x] || []), ...(cells[x + 1] || [])]) d.classList.add('on'); }]);
    [...strips.children].forEach((s) => steps.push([90, () => s.classList.add('on')]));
    steps.push([200, () => sub.classList.add('on')], [900, () => {}]);
    return { body: [h('div.bdm', {}, strips, h('div.bdm-mid', {}, grid, sub))], steps, clear: true };
  }

  /** Dot matrix: black, the title in big round dots, a red dot by the source, light strips blinking at the edges. */
  function dotAlert(list, onDismiss) {
    const a = list[0];
    return h('div.al-dots', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.dm-strips', { 'aria-hidden': 'true' }, h('i.st-tl'), h('i.st-tr'), h('i.st-r'), h('i.st-b'), h('i.st-dot')),
      h('div.dm-panel', {},
        h('div.dm-kick', {}, h('i.dm-red', { 'aria-hidden': 'true' }), kicker(a), list.length > 1 ? h('span.dm-count', {}, countOf(list)) : null),
        pfp(a, 'pf-dots'),
        h(`div.dm-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.dm-value', {}, a.value) : null,
        a.detail ? h('div.dm-sub', {}, a.detail) : null,
        h('div.al-btns.dm-btns', {}, ...acts(a, onDismiss, 'button.dm-btn'), h('button.dm-btn.dm-main', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  boot('dots', dotBoot);
  alert('dotmatrix', dotAlert);
}
