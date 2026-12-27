// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, pfp, kicker, boot, alert }) {
  function hud(f) {
    const total = f.plugins.length + f.bad.length;
    const list = h('div.bh-list');
    const pctEl = h('b', {}, '0%');
    const ring = h('div.bh-ring', {}, h('div.bh-dial'), pctEl);
    const state = h('b', {}, 'Systems check');
    const head = h('div.bh-head', {}, h('span', {}, `Phosphor ${f.version}`), state, h('span', {}, f.host));
    const line = (label, val, bad = false) => { list.append(h(`div${bad ? '.bad' : ''}`, {}, h('span', {}, label), h('b', {}, val))); while (list.children.length > 9) list.firstChild.remove(); };
    let n = 0;
    const tick = () => { n++; const p = Math.round((n / Math.max(1, total)) * 100); ring.style.setProperty('--p', `${p}%`); pctEl.textContent = `${p}%`; };
    const each = Math.min(80, 1000 / Math.max(1, total));
    const steps = [[420, () => line('Display', 'Online')], [140, () => line('Link', 'Locked')], [140, () => line('Deck', `${f.pages} pages · ${f.keys} keys`)]];
    steps.push(...f.plugins.map((p) => [each, () => { line(p, 'Ready'); tick(); }]), ...f.bad.map((p) => [each, () => { line(p, 'Fault', true); tick(); }]));
    if (!total) steps.push([120, () => { ring.style.setProperty('--p', '100%'); pctEl.textContent = '100%'; }]);
    steps.push([280, () => { state.textContent = f.bad.length ? `${f.bad.length} fault${f.bad.length > 1 ? 's' : ''}` : 'All systems go'; ring.classList.add('done'); }], [850, () => {}]);
    return { body: [h('i.bh-br.tl'), h('i.bh-br.tr'), h('i.bh-br.bl'), h('i.bh-br.br'), head, h('div.bh-main', {}, ring, list)], steps };
  }

  /** HUD: brackets lock onto a panel in the middle, a ring turning behind it. */
  function hudAlert(list, onDismiss) {
    const a = list[0];
    return h('div.al-hud', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.hd-ring', { 'aria-hidden': 'true' }),
      h('div.hd-panel', {},
        h('i.hd-br.tl'), h('i.hd-br.tr'), h('i.hd-br.bl'), h('i.hd-br.br'),
        h('div.hd-kick', {}, h('span', {}, kicker(a)), h('span', {}, list.length > 1 ? `1 of ${list.length}` : 'Locked')),
        a.image ? h('img.hd-img', { src: a.image, alt: '', referrerpolicy: 'no-referrer' }) : pfp(a, 'pf-spot'),
        h(`div.hd-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.hd-value', {}, a.value) : null,
        a.detail ? h('div.hd-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.hd-btn'), h('button.hd-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  boot('hud', hud);
  alert('hud', hudAlert);
}
