// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, units, pfp, kicker, countOf, kindOf, btnRow, boot, alert }) {
  /** Studio: the VU needles kick, a pilot lamp per plugin lights, then READY. */
  function studio(f) {
    const vu = (side) => h(`div.bs2-vu.${side}`, {}, h('i.bs2-arc'), h('i.bs2-red'), h('b', {}, 'VU'), h('i.bs2-needle'));
    const lamps = h('div.bs2-lamps');
    const ready = h('div.bs2-ready', {}, 'Ready');
    const all = units(f).slice(0, 16);
    const steps = [[200, () => scr.classList.add('on')]];
    all.forEach(([n, ok]) => steps.push([Math.min(110, 1300 / Math.max(1, all.length)), () => lamps.append(h(`i.bs2-lamp${ok ? '' : '.bad'}`, { title: n }))]));
    steps.push([300, () => ready.classList.add('on')], [1000, () => {}]);
    const scr = h('div.bs2', {}, h('div.bs2-plate', {}, 'Phosphor'), h('div.bs2-meters', {}, vu('left'), vu('right')), lamps, ready);
    return { body: [scr], steps, clear: true };
  }

  /** On air: a red light box with the source on it, the message on a metal plate below. */
  function onAirAlert(list, onDismiss) {
    const a = list[0];
    return h('div.al-onair', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.oa-box', {}, h('span', {}, a.level === 'done' && /^twitch:live:/.test(kindOf(a)) ? 'On air' : kicker(a))),
      h('div.oa-plate', {},
        pfp(a, 'pf-onair'),
        h(`div.oa-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.oa-value', {}, a.value) : null,
        a.detail ? h('div.oa-sub', {}, a.detail) : null,
        list.length > 1 ? h('div.oa-count', {}, countOf(list)) : null,
        btnRow(a, onDismiss, 'oa-btn')));
  }

  boot('studio', studio);
  alert('onair', onAirAlert);
}
