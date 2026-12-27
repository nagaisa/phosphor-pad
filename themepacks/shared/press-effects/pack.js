// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, pressLayer, press }) {
  // Press effects: a ring spreading from the finger, a scan line down the key, an outline bursting
  // outwards, and brackets snapping onto the key. style.css moves them.
  function ripple(key, at) {
    const fx = pressLayer('ripple', key, at, { rounded: true, inside: true });
    fx?.style.setProperty('--fx-d', `${Math.hypot(key.offsetWidth, key.offsetHeight) * 2.1}px`);
    fx?.append(h('b'));
  }

  const sweep = (key, at) => { pressLayer('sweep', key, at, { rounded: true, inside: true }); };

  const shock = (key, at) => { pressLayer('shock', key, at, { rounded: true }); };

  const lock = (key, at) => { pressLayer('lock', key, at)?.append(h('b.tl'), h('b.tr'), h('b.bl'), h('b.br')); };

  // The key tears sideways for a moment
  function glitch(key) {
    key.classList.remove('fx-glitch'); void key.offsetWidth; key.classList.add('fx-glitch');
    setTimeout(() => key.classList.remove('fx-glitch'), 420);
  }

  press('ripple', ripple);
  press('sweep', sweep);
  press('shock', shock);
  press('lock', lock);
  press('glitch', glitch);
}
