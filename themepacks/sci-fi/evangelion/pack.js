// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, deck, units, acts, pfp, kicker, countOf, kindOf, cells, vars, boot, alert }) {
  function magi(f) {
    const total = f.plugins.length + f.bad.length;
    const units = [['Melchior', 1, 'Deck', `${f.keys} keys`], ['Balthasar', 2, 'Plugins', `${f.plugins.length} of ${total}`], ['Casper', 3, 'Link', 'Open']];
    const cells = units.map(([name, n, what, found]) => ({ found, el: h(`div.bm-unit.bm-${n}`, {}, h('div.bm-in', {}, h('span.bm-name', {}, `${name}·${n}`), h('b', {}, 'Standby'), h('span.bm-what', {}, what))) }));
    const head = h('b', {}, 'Deliberating');
    const rows = h('div.bm-code', { 'aria-hidden': 'true' });
    const board = h('div.bm', {}, h('div.bm-head', {}, h('span', {}, 'Phosphor startup'), head, h('span', {}, `Code ${String(f.keys * 7 + 101).padStart(3, '0')}`)),
      h('div.bm-tri', {}, h('i.bm-line.l1'), h('i.bm-line.l2'), h('i.bm-line.l3'), cells[1].el, cells[2].el, cells[0].el, h('span.bm-mid', {}, 'Magi')), rows);
    const hex = () => Array.from({ length: 6 }, () => Math.floor(Math.random() * 65536).toString(16).padStart(4, '0')).join(' ').toUpperCase();
    const noise = (times) => Array.from({ length: times }, () => [70, () => { rows.append(h('span', {}, hex())); while (rows.children.length > 5) rows.firstChild.remove(); }]);
    const steps = [[350, () => cells.forEach((c) => { c.el.classList.add('busy'); c.el.querySelector('b').textContent = 'Thinking'; })]];
    for (const c of cells) steps.push(...noise(8), [60, () => { c.el.classList.remove('busy'); c.el.classList.add('yes'); c.el.querySelector('b').textContent = 'Approved'; c.el.querySelector('.bm-what').textContent = c.found; }]);
    steps.push([320, () => { head.textContent = 'Approved 3 of 3'; board.classList.add('done'); rows.replaceChildren(h('span', {}, 'All units agree. Starting the deck.')); }], [1000, () => {}]);
    return { body: [board], steps };
  }

  /** The same honeycomb as the shutdown screen, in orange, pulsing out from the middle with LIVE (a channel
   *  going live) or EMERGENCY (anything else). */
  function hexGrid(a) {
    const el = h('div.off-cells.hx-grid', { 'aria-hidden': 'true' });
    el.innerHTML = cells(kindOf(a).startsWith('twitch:live:') ? 'LIVE' : 'EMERGENCY');
    return el;
  }

  function hexEmergency(list, onDismiss) {
    const a = list[0];
    return h('div.al-anime.al-hex', { role: 'alertdialog', 'aria-label': a.title }, hexGrid(a),
      h('div.an-panel', {},
        h('div.an-kick', {}, h('span', {}, 'Emergency'), h('span', {}, list.length > 1 ? `1 of ${list.length}` : kicker(a))),
        pfp(a, 'pf-hex'),
        h(`div.an-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.an-badge', {}, a.value) : null,
        a.detail ? h('div.an-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.an-btn'), h('button.an-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  function warningBands(list, onDismiss) {
    const a = list[0];
    const band = (dir) => h(`div.wb-band.${dir}`, { 'aria-hidden': 'true' }, h('div.wb-run', {}, ...Array.from({ length: 16 }, () => h('span', {}, 'WARNING'))));
    const side = (lines) => h('div.wb-side', { 'aria-hidden': 'true' }, lines.map((l) => h('div', {}, l)));
    return h('div.al-anime.al-warn', { role: 'alertdialog', 'aria-label': a.title },
      band('top'), band('bottom'),
      side(['SIGNAL', 'DETECTED', '', 'CH-01', 'STATUS', a.value || 'ALERT']),
      h('div.an-panel', {},
        h('div.wb-word', {}, 'WARNING'),
        pfp(a, 'pf-warn'),
        h(`div.an-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.an-badge', {}, a.value) : null,
        a.detail ? h('div.an-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.an-btn'), h('button.an-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  /** White heavy serif on black, words at different sizes, like an episode's title card. */
  function titleCard(list, onDismiss) {
    const a = list[0];
    return h('div.al-anime.al-tcard', { role: 'alertdialog', 'aria-label': a.title, onClick: (e) => { if (e.target === e.currentTarget) onDismiss(a.id); } },
      h('div.tc-body', {},
        pfp(a, 'pf-tcard'),
        h('div.tc-kick', {}, kicker(a), list.length > 1 ? `  ·  ${countOf(list)}` : ''),
        h(`div.tc-title${a.title.length > 10 ? '.long' : ''}`, {}, a.title),
        h('div.tc-rule'),
        h('div.tc-line', {}, a.value ? h('b', {}, a.value) : null, a.detail ? h('span', {}, a.detail) : null)),
      h('div.tc-btns', {}, ...acts(a, onDismiss, 'button.tc-btn'), h('button.tc-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss')));
  }

  /** Honeycomb background, in the phosphor colour. */
  function comb(color) {
    const c = /^#[0-9a-f]{6}$/i.test(color) ? color : '#33ff66';
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="84" height="48.5" fill="none" stroke="${c}" stroke-opacity=".13"><path d="M0 24.25h14l14-24.25h28l14 24.25h14M14 24.25l14 24.25h28l14-24.25"/></svg>`;
    return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
  }

  boot('magi', magi);
  alert('hex-emergency', hexEmergency);
  alert('warning-bands', warningBands);
  alert('title-card', titleCard);
  vars((t) => ({ '--comb': comb(t.accent) }));
}
