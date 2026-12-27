// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, units, acts, pfp, kicker, countOf, boot, alert }) {
  function radar(f) {
    const units = [...f.plugins.map((p) => [p, true]), ...f.bad.map((p) => [p, false])];
    const scope = h('div.br-scope', {}, h('i.br-sweep'));
    const count = h('b', {}, '0');
    const last = h('span.br-last', {}, 'Scanning');
    const each = Math.min(80, 1300 / Math.max(1, units.length));
    const steps = [[300, () => {}]];
    units.forEach(([name, ok], i) => steps.push([each, () => {
      const ang = (i * 137.5) % 360; const r = 18 + ((i * 29) % 26);
      scope.append(h(`i.br-blip${ok ? '' : '.bad'}`, { style: { transform: `rotate(${ang}deg) translateY(-${r}%)` } }));
      count.textContent = String(i + 1); last.textContent = name;
    }]));
    steps.push([300, () => { last.textContent = f.bad.length ? `${f.bad.length} not answering` : 'All contacts friendly'; scope.classList.add('done'); }], [800, () => {}]);
    return { body: [h('div.br', {}, scope, h('div.br-side', {}, h('div.br-head', {}, 'Phosphor · search radar'), h('div.br-count', {}, 'Contacts ', count), last))], steps };
  }

  /** Radar: a scope sweeps round and finds it; a blip, and a contact readout beside it. */
  function radarAlert(list, onDismiss) {
    const a = list[0];
    const angle = (String(a.title).length * 47) % 360;
    return h('div.al-radar', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.rd-scope', { 'aria-hidden': 'true', style: { '--ang': `${angle}deg` } }, h('i.rd-sweep'), h('i.rd-blip')),
      h('div.rd-panel', {},
        h('div.rd-kick', {}, h('span', {}, a.level === 'warn' ? 'Threat' : 'Contact'), h('span', {}, countOf(list) || kicker(a))),
        pfp(a, 'pf-radar'),
        h(`div.rd-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.rd-value', {}, `BRG ${String(angle).padStart(3, '0')} · `, h('b', {}, a.value)) : null,
        a.detail ? h('div.rd-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.rd-btn'), h('button.rd-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  boot('radar', radar);
  alert('radar', radarAlert);
}
