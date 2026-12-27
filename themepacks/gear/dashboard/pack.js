// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, pfp, kicker, countOf, btnRow, boot, alert }) {
  /** Instrument cluster: the needles sweep to the end and back, the warning lamps go out one by one. */
  function cluster(f) {
    const lamps = ['!', '⚡', '◉', '≋', '⊙', '▲'].map((c) => h('i.bc-lamp.on', {}, c));
    const mid = h('div.bc-text', {}, 'Phosphor');
    const sub = h('div.bc-sub', {}, 'Systems check');
    const gauge = (side) => h(`div.bc-gauge.${side}`, {}, h('i.bc-needle'));
    const steps = [[200, () => scr.classList.add('sweep')], [900, () => {}]];
    lamps.forEach((l) => steps.push([140, () => l.classList.remove('on')]));
    steps.push([200, () => { sub.textContent = f.bad.length ? `${f.bad.length} not answering` : `${f.plugins.length} systems OK`; if (f.bad.length) lamps[0].classList.add('on', 'warn'); }], [1000, () => {}]);
    const scr = h('div.bc', {}, gauge('left'), h('div.bc-mid', {}, h('div.bc-lamps', {}, lamps), mid, sub), gauge('right'));
    return { body: [scr], steps, clear: true };
  }

  /** Instrument cluster: two gauges sweep, a warning lamp lights, the message is on the middle display. */
  function clusterAlert(list, onDismiss) {
    const a = list[0];
    const gauge = (side) => h(`div.cl-gauge.${side}`, { 'aria-hidden': 'true' }, h('i.cl-needle'));
    return h('div.al-cluster', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.cl-dash', {},
        gauge('left'),
        h('div.cl-mid', {},
          h('div.cl-lamp', { 'aria-hidden': 'true' }, a.level === 'done' ? 'i' : '!'),
          h('div.cl-screen', {},
            h('div.cl-kick', {}, kicker(a), list.length > 1 ? `  ·  ${countOf(list)}` : ''),
            pfp(a, 'pf-cluster'),
            h(`div.cl-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
            a.value ? h('div.cl-value', {}, a.value) : null,
            a.detail ? h('div.cl-sub', {}, a.detail) : null)),
        gauge('right')),
      btnRow(a, onDismiss, 'cl-btn', 'OK'));
  }

  boot('cluster', cluster);
  alert('cluster', clusterAlert);
}
