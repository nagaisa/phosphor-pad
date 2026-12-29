// The panels that Alarm and Timer keys open, to set them on the deck itself. They work by touch, wheel and keyboard.
import { api } from './api.js';
import { S } from './store.js';
import { btn, h, modal, toast } from './ui.js';

const DAYS = [['Mo', 'Monday'], ['Tu', 'Tuesday'], ['We', 'Wednesday'], ['Th', 'Thursday'], ['Fr', 'Friday'], ['Sa', 'Saturday'], ['Su', 'Sunday']];
const two = (n) => String(n).padStart(2, '0');

/** Runs `step(n)` once, and while the button is held over and over, faster and faster. */
function holdButton(tag, label, text, step) {
  let timer = 0;
  const stop = () => { clearTimeout(timer); timer = 0; };
  const b = h(tag, { type: 'button', 'aria-label': label,
    onPointerdown: (e) => {
      if (e.button) return;
      b.setPointerCapture?.(e.pointerId); // a finger that slides off keeps holding
      let n = 0;
      const run = () => { if (!b.isConnected) return; step(n); n++; timer = setTimeout(run, n === 1 ? 300 : n < 8 ? 90 : 70); };
      stop(); run();
    },
    onPointerup: stop, onPointercancel: stop, onLostpointercapture: stop, onContextmenu: (e) => e.preventDefault(),
    onClick: (e) => { if (e.detail === 0) step(0); } }, text); // Enter or Space
  return b;
}

/** One number with + and −. Held, it runs on: numbers up to 60 soon go by fives, landing on 5, 10, 15… */
function spinner(label, size, get, set, show = two) {
  const num = h('div.alm-num', { role: 'spinbutton', tabindex: '0', 'aria-label': label });
  const paint = () => { num.textContent = show(get()); num.setAttribute('aria-valuenow', get()); num.setAttribute('aria-valuetext', num.textContent); };
  const by = (d) => { set((get() + d + size) % size); paint(); };
  const five = (d) => by(d > 0 ? 5 - (get() % 5) : -(get() % 5 || 5));
  let typed = '';
  num.addEventListener('keydown', (e) => {
    const d = { ArrowUp: 1, ArrowDown: -1 }[e.key];
    if (d) { e.preventDefault(); by(d); typed = ''; }
    else if (/^\d$/.test(e.key)) { typed = Number(typed + e.key) < size ? typed + e.key : e.key; set(Number(typed)); paint(); if (typed.length > 1) typed = ''; }
  });
  num.addEventListener('blur', () => { typed = ''; });
  num.addEventListener('wheel', (e) => { e.preventDefault(); by(e.deltaY < 0 ? 1 : -1); }, { passive: false });
  const arrow = (d, text) => holdButton('button.alm-step', `${label} ${d > 0 ? 'up' : 'down'}`, text, (n) => (n > 7 && size === 60 ? five(d) : by(d)));
  paint();
  return { el: h('div.alm-spin', {}, arrow(1, '+'), num, arrow(-1, '−')), paint };
}

/** Tapped on twice: only one panel. */
const closeOthers = () => { for (const p of document.querySelectorAll('.scrim .alarm-panel')) p.closest('.scrim').remove(); };

/** m: { route, key, title, time: "07:30", days: [0 = Monday …], on, hour12 }, from the server. */
export function openAlarm(m) {
  closeOthers();
  let [hour, min] = m.time.split(':').map(Number);
  const days = new Set(m.days);
  const half = h('button.alm-half', { type: 'button', onClick: () => { hour = (hour + 12) % 24; paint(); } });
  const hours = spinner('Hour', 24, () => hour, (v) => { hour = v; paint(); }, (v) => (m.hour12 ? String((v + 11) % 12 + 1) : two(v)));
  const mins = spinner('Minute', 60, () => min, (v) => { min = v; });
  const when = h('p.help.alm-when');
  const paint = () => {
    half.textContent = hour < 12 ? 'AM' : 'PM';
    hours.paint();
    when.textContent = days.size === 7 ? 'Every day' : days.size ? `Every ${[...days].sort().map((d) => DAYS[d][1]).join(', ')}` : 'Once. Pick days to repeat it.';
  };
  const chips = DAYS.map(([short, long], d) => h(`button${days.has(d) ? '.on' : ''}`, { type: 'button', 'aria-pressed': String(days.has(d)), 'aria-label': long, onClick: (e) => {
    if (!days.delete(d)) days.add(d);
    e.currentTarget.classList.toggle('on', days.has(d)); e.currentTarget.setAttribute('aria-pressed', String(days.has(d))); paint();
  } }, short));
  const save = async (on, close) => {
    try {
      const r = await api('GET', `${m.route}?${new URLSearchParams({ key: m.key, time: `${two(hour)}:${two(min)}`, days: [...days].join(','), on: on ? '1' : '0' })}`);
      toast(on ? `Alarm set, ${r.in}` : 'Alarm off', 'success');
      close();
    } catch (err) { toast(err.message, 'error'); }
  };
  paint();
  modal({ title: m.title, cls: 'alarm-panel',
    body: h('div', {}, h('div.alm-time', {}, hours.el, h('b', {}, ':'), mins.el, m.hour12 ? half : null), h('div.alm-days', {}, chips), when),
    actions: [m.on ? { label: 'Turn off', run: (c) => save(false, c) } : { label: 'Cancel', run: (c) => c() }, { label: 'Set alarm', primary: true, run: (c) => save(true, c) }] });
}

const PRESETS = [[60, '1m'], [180, '3m'], [300, '5m'], [600, '10m'], [900, '15m'], [1800, '30m'], [3600, '1h']];
const clock = (secs) => { const s = Math.ceil(Math.max(0, secs)); return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`; };

/** m: { id, route, key, title, timer: { run, end (ms), left, total } }, from the server. The key's state keeps it
 *  up to date, so changes made on another deck show too. */
export function openTimer(m) {
  closeOthers();
  let t = m.timer; let from = S.states[m.id]?.timer;
  const total = t.total > 0 ? Math.round(t.total) : 300;
  const v = { h: Math.floor(total / 3600), m: Math.floor(total / 60) % 60, s: total % 60 };
  const send = async (what, secs = 0) => {
    try { t = await api('GET', `${m.route}?${new URLSearchParams({ key: m.key, do: what, secs })}`); paint(); return true; } catch (err) { toast(err.message, 'error'); return false; }
  };
  const body = h('div'); const foot = h('footer.dialog-foot');
  let dlg = null; let shown = null; let big = null;

  const setting = () => {
    const spins = [spinner('Hours', 100, () => v.h, (n) => { v.h = n; }), spinner('Minutes', 60, () => v.m, (n) => { v.m = n; }), spinner('Seconds', 60, () => v.s, (n) => { v.s = n; })];
    const chips = PRESETS.map(([secs, label]) => h('button', { type: 'button', onClick: () => { [v.h, v.m, v.s] = [Math.floor(secs / 3600), Math.floor(secs / 60) % 60, 0]; spins.forEach((s) => s.paint()); } }, label));
    body.replaceChildren(h('div.alm-time.three', {}, spins[0].el, h('b', {}, ':'), spins[1].el, h('b', {}, ':'), spins[2].el), h('div.alm-days', {}, chips),
      h('p.help.alm-when', {}, 'Hours, minutes, seconds'));
    foot.replaceChildren(btn('Cancel', () => dlg.close()),
      btn('Start', async () => {
        const secs = v.h * 3600 + v.m * 60 + v.s;
        if (!secs) toast('Set a time first', 'warn'); else if (await send('start', secs)) dlg.close();
      }, { cls: 'primary' }));
  };
  const going = () => {
    big = h('div.alm-num.alm-left');
    const more = (secs, label) => h('button', { type: 'button', onClick: () => send('add', secs) }, label);
    body.replaceChildren(big, h('div.alm-days.four', {}, more(-60, '−1m'), more(60, '+1m'), more(300, '+5m'), more(600, '+10m')));
    foot.replaceChildren(btn('Cancel timer', async () => { if (await send('cancel')) dlg.close(); }, { cls: 'danger' }),
      t.run === 'paused' ? btn('Resume', () => send('resume'), { cls: 'primary' }) : btn('Pause', () => send('pause'), { cls: 'primary' }));
  };
  const paint = () => {
    const kind = t.run === 'on' || t.run === 'paused' ? t.run : 'set';
    if (shown !== kind) {
      if (shown && shown !== 'set' && kind === 'set') { dlg?.close(); return; } // it ended, or was cancelled elsewhere
      shown = kind;
      if (kind === 'set') setting(); else going();
    }
    if (kind !== 'set') big.textContent = clock(t.run === 'paused' ? t.left : (t.end - Date.now() - S.clockSkew) / 1000);
  };
  paint();
  const tick = setInterval(() => {
    const now = S.states[m.id]?.timer;
    if (now && JSON.stringify(now) !== JSON.stringify(from)) { from = now; t = now; }
    paint();
  }, 200);
  dlg = modal({ title: m.title, cls: 'alarm-panel', body, onClose: () => clearInterval(tick) });
  dlg.root.querySelector('.dialog').append(foot);
}
