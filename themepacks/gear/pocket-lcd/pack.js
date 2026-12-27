// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, acts, kicker, alert }) {
  /** Pager: a little grey-green LCD in the corner, the message scrolling across it, beeping. */
  function pagerAlert(a, onDismiss) {
    const line = [a.title, a.detail].filter(Boolean).join(' · ');
    return h('div.al-pager', { role: 'alert', 'data-level': a.level || 'done' },
      h('div.pg-top', {}, h('i.pg-led'), h('span', {}, kicker(a)), h('span', {}, new Date().toTimeString().slice(0, 5))),
      h('div.pg-lcd', {}, h('div.pg-val', {}, a.value || (a.level === 'warn' ? '!!' : 'MSG')), h('div.pg-win', {}, h('span.pg-run', {}, ...[0, 1].map(() => h('span', {}, `${line}   `))))),
      h('div.pg-btns', {}, ...acts(a, onDismiss, 'button.pg-btn'), h('button.pg-btn', { type: 'button', onClick: () => onDismiss(a.id) }, 'Clear')));
  }

  alert('pager', pagerAlert);
}
