// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, pfp, kindOf, dismissBtn, alert }) {
  /** Arcade: rays turning behind chunky pixel letters, the picture framed like a player card, a blinking prompt. */
  function arcadeAlert(list, onDismiss) {
    const a = list[0];
    return h('div.al-arcade', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done', onClick: (e) => { if (e.target === e.currentTarget) onDismiss(a.id); } },
      h('div.ar-rays', { 'aria-hidden': 'true' }),
      h('div.ar-panel', {},
        h('div.ar-kick', {}, a.level === 'warn' ? 'Warning!' : kindOf(a).startsWith('twitch:live:') ? 'Live now!' : 'Incoming!'),
        pfp(a, 'pf-arcade'),
        h(`div.ar-title${a.title.length > 10 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.ar-value', {}, a.value) : null,
        a.detail ? h('div.ar-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.ar-btn'), dismissBtn(a, onDismiss, 'button.ar-btn.ar-ok', 'Continue')),
        h('div.ar-press', { 'aria-hidden': 'true' }, list.length > 1 ? `${list.length - 1} more waiting` : 'Tap to continue')));
  }

  alert('arcade', arcadeAlert);
}
