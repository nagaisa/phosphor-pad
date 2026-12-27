// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, pfp, kicker, banner, full, alert }) {
  /** Red alert: the whole screen pulses red, the name huge in the middle. */
  function redFlash(list, onDismiss) {
    const a = list[0];
    return h('div.al-redflash', { role: 'alertdialog', 'aria-label': a.title },
      h('div.rf-panel', {},
        h('div.rf-kick', {}, h('span', {}, 'Red alert'), h('span', {}, list.length > 1 ? `1 of ${list.length}` : kicker(a))),
        pfp(a, 'pf-red'),
        h(`div.rf-title${a.title.length > 14 ? '.long' : ''}`, {}, a.title),
        a.value ? h('div.rf-value', {}, a.value) : null,
        a.detail ? h('div.rf-sub', {}, a.detail) : null,
        h('div.al-btns', {}, ...acts(a, onDismiss, 'button.rf-btn.rf-act'), h('button.rf-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss'))));
  }

  /** Red alert around the edges: the screen's border glows red and a small panel sits at the top, so the deck stays usable. */
  function redFrame(list, onDismiss) {
    const a = list[0];
    return h('div.al-redframe', {},
      h('div.rr-glow', { 'aria-hidden': 'true' }),
      h('div.rr-panel', { role: 'alert' },
        pfp(a, 'pf-small'),
        h('b.rr-tag', {}, a.value || 'Alert'),
        h('div.rr-text', {}, h('b', {}, a.title), a.detail ? h('span', {}, a.detail) : null),
        list.length > 1 ? h('span.rr-more', {}, `+${list.length - 1}`) : null,
        ...acts(a, onDismiss),
        h('button', { type: 'button', onClick: () => onDismiss(a.id) }, 'Dismiss')));
  }

  alert('red-banner', (a, onDismiss) => banner(a, onDismiss, 'red'));
  alert('red-frame', redFrame);
  alert('red-stripes', (list, onDismiss) => full(list, onDismiss, 'red'));
  alert('red-flash', redFlash);
}
