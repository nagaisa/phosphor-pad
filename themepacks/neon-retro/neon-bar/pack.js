// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, pfp, kicker, dismissBtn, pressLayer, boot, alert, press }) {
  function neon(f) {
    const word = 'PHOSPHOR';
    const letters = [...word].map((c) => h('span', {}, c));
    const open = h('div.bn-open', {}, 'Open');
    const sub = h('div.bn-sub', {}, `${f.plugins.length} plugins · ${f.keys} keys`);
    const steps = [[350, () => {}]];
    const order = [0, 4, 2, 6, 1, 7, 3, 5];
    for (const i of order) steps.push([120, () => letters[i].classList.add('flick')], [90, () => { letters[i].classList.remove('flick'); letters[i].classList.add('on'); }]);
    steps.push([300, () => open.classList.add('on')], [260, () => sub.classList.add('on')], [900, () => {}]);
    return { body: [h('div.bn-wall', {}, h('div.bn-word', {}, letters), open, sub)], steps };
  }

  /** Neon sign: the name in glowing tube letters that flicker on, the picture in a neon ring. */
  function neonAlert(list, onDismiss) {
    const a = list[0];
    return h('div.al-neon', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.ne-panel', {},
        h('div.ne-kick', {}, kicker(a), list.length > 1 ? `  ·  1 of ${list.length}` : ''),
        pfp(a, 'pf-neon'),
        h(`div.ne-title${a.title.length > 12 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.ne-value', {}, a.value) : null,
        a.detail ? h('div.ne-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.ne-btn'), dismissBtn(a, onDismiss, 'button.ne-btn'))));
  }

  // Sparks fly out from the finger
  function sparks(key, at) {
    const fx = pressLayer('sparks', key, at);
    const r = key.getBoundingClientRect();
    fx?.style.setProperty('--fx-r', `${Math.min(r.width, r.height) * 0.75}px`);
    for (let i = 0; i < 10; i++) fx?.append(h('b', { style: { '--a': `${i * 36 + Math.random() * 20}deg` } }));
  }

  boot('neon', neon);
  alert('neon', neonAlert);
  press('sparks', sparks);
}
