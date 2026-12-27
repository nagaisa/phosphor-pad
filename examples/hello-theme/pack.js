// What a pack draws beyond CSS. It gets everything it can use as an argument (docs/THEMEPACKS.md).
export default function pack({ h, units, kicker, countOf, pfp, btnRow, background, boot, alert }) {
  // A moving background: setup() runs when the size is known (or changes), draw() every `every` ms.
  background('hello-bubbles', {
    every: 60,
    setup: (ctx, w, hgt) => Array.from({ length: 24 }, () => ({ x: Math.random() * w, y: Math.random() * hgt, r: 6 + Math.random() * 26 })),
    draw(ctx, w, hgt, theme, bubbles) {
      ctx.clearRect(0, 0, w, hgt);
      ctx.strokeStyle = theme.accent;
      for (const b of bubbles) {
        b.y = b.y < -b.r ? hgt + b.r : b.y - 0.6;
        ctx.beginPath(); ctx.arc(b.x, b.y, b.r, 0, Math.PI * 2); ctx.stroke();
      }
    },
  });

  // A boot screen: what's on it, and steps of [milliseconds to wait, what to do then].
  boot('hello-count', (facts) => {
    const n = h('div', {}, '0');
    const all = units(facts); // the plugins, each [name, whether it works]
    return { body: [n], steps: [...all.map((_, i) => [60, () => { n.textContent = String(i + 1); }]), [600, () => {}]] };
  });

  // A full-screen alert gets every alert that's waiting; the first is the one to show.
  alert('hello-slip', (list, onDismiss) => {
    const a = list[0];
    return h('div.al-hello', { role: 'alertdialog', 'aria-label': a.title }, h('div.slip', {},
      h('span', {}, kicker(a), ' ', countOf(list)), pfp(a, 'pf-spot'), h('b', {}, a.title), a.value ? h('span', {}, a.value) : null, h('span', {}, a.detail),
      btnRow(a, onDismiss, 'hello-btn')));
  });
}
