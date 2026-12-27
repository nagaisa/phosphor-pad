// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, calm, acts, pfp, kicker, countOf, alert }) {
  /** VHS: a blue tape screen with the on-screen display, a tracking band rolling through. */
  function vhsAlert(list, onDismiss) {
    const a = list[0];
    const now = new Date();
    const clock = `${now.getHours() < 12 ? 'AM' : 'PM'} ${((now.getHours() + 11) % 12) + 1}:${String(now.getMinutes()).padStart(2, '0')}`;
    return h('div.al-vhs', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.vh-osd', {}, h('span', {}, a.level === 'warn' ? '■ STOP' : '▶ PLAY'), h('span', {}, list.length > 1 ? `CH ${list.length}` : clock)),
      h('div.vh-band', { 'aria-hidden': 'true' }),
      h('div.vh-panel', {},
        h('div.vh-kick', {}, kicker(a)),
        h(`div.vh-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.vh-value', {}, a.value) : null,
        a.detail ? h('div.vh-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.vh-btn'), h('button.vh-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))),
      h('div.vh-foot', {}, 'SP'));
  }

  /** Glitch: the picture tears, colours split, and the name scrambles until it settles. */
  function glitchAlert(list, onDismiss) {
    const a = list[0];
    const title = h(`div.gl-title${a.title.length > 12 ? '.long' : ''}`, { 'data-text': a.title }, a.title);
    const quiet = calm();
    if (!quiet) { // scramble in: each letter settles from left to right
      const real = a.title; const junk = '#%&@$*!?/\\<>[]{}=+';
      let n = 0;
      const id = setInterval(() => {
        n++;
        const done = Math.floor(n / 2);
        title.textContent = [...real].map((c, i) => (i < done || c === ' ' ? c : junk[(i * 7 + n) % junk.length])).join('');
        if (done >= real.length || !title.isConnected && n > 3) { clearInterval(id); title.textContent = real; }
      }, 45);
    }
    return h('div.al-glitch', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.gl-tears', { 'aria-hidden': 'true' }, h('i'), h('i'), h('i')),
      h('div.gl-panel', {},
        h('div.gl-kick', {}, `// ${kicker(a)}${list.length > 1 ? ` · ${countOf(list)}` : ''}`),
        pfp(a, 'pf-glitch'),
        title,
        a.value ? h('div.gl-value', {}, a.value) : null,
        a.detail ? h('div.gl-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.gl-btn'), h('button.gl-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  alert('vhs', vhsAlert);
  alert('glitch', glitchAlert);
}
