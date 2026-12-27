// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, LOGO, units, boot }) {
  function lamps(f) {
    const COLS = 12; const ROWS = 4;
    const lights = Array.from({ length: COLS * ROWS }, () => h('i'));
    const label = h('div.bl-label', {}, 'Lamp test');
    const panel = h('div.bl-panel', {}, h('div.bl-head', {}, h('span', {}, 'Phosphor console'), h('span', {}, `Rev ${f.version}`)), h('div.bl-grid', {}, lights), label);
    const steps = [[260, () => {}]];
    for (let r = 0; r < ROWS; r++) steps.push([110, () => lights.slice(r * COLS, r * COLS + COLS).forEach((l) => l.classList.add('on'))]);
    steps.push([380, () => { lights.forEach((l) => l.classList.remove('on')); label.textContent = 'Loading units'; }]);
    const units = [...f.plugins.map((p) => [p, true]), ...f.bad.map((p) => [p, false])];
    const each = Math.min(70, 1000 / Math.max(1, units.length));
    units.forEach(([name, ok], i) => steps.push([each, () => { lights[i % lights.length].classList.add(ok ? 'on' : 'bad'); label.textContent = name; }]));
    steps.push([220, () => { label.textContent = f.bad.length ? `${f.plugins.length} ready · ${f.bad.length} fault` : `${f.plugins.length} units ready`; panel.classList.add('done'); }], [800, () => {}]);
    return { body: [panel], steps };
  }

  function signal(f) {
    const name = h('b.bs-name', {}, '');
    const meter = h('i.bs-fill');
    const info = h('div.bs-info', {}, 'No signal');
    const scr = h('div.bs', {}, h('div.bs-bars', { 'aria-hidden': 'true' }), h('div.bs-noise', { 'aria-hidden': 'true' }),
      h('div.bs-mid', {}, name, h('div.bs-meter', {}, meter), info));
    const real = 'PHOSPHOR'; const junk = '#%&@$*?/<>[]=+';
    const steps = [[300, () => {}]];
    for (let i = 1; i <= 10; i++) steps.push([110, () => { meter.style.width = `${i * 10}%`; info.textContent = i < 10 ? `Tuning · ${i * 10}%` : 'Signal locked'; if (i === 6) scr.classList.add('bars'); }]);
    steps.push([150, () => scr.classList.add('locked')]);
    for (let n = 0; n <= real.length * 2; n++) steps.push([45, () => { const done = Math.floor(n / 2); name.textContent = [...real].map((c, i) => (i < done ? c : junk[(i * 5 + n) % junk.length])).join(''); }]);
    steps.push([250, () => { info.textContent = `${f.plugins.length} channels · ${f.keys} keys`; }], [800, () => {}]);
    return { body: [scr], steps, clear: true };
  }

  function vhs(f) {
    const osd = h('div.bv-osd', {}, h('span', {}, ''), h('span', {}, ''));
    const [mode, count] = osd.children;
    const title = h('div.bv-title', {}, 'PHOSPHOR');
    const sub = h('div.bv-sub', {}, `${f.pages} PAGES · ${f.keys} KEYS · ${f.plugins.length} PLUGINS`);
    const scr = h('div.bv-screen', {}, osd, h('div.bv-mid', {}, title, sub), h('div.bv-noise'));
    const clock = (s) => { count.textContent = `${Math.floor(s / 3600)}:${String(Math.floor(s / 60) % 60).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`; };
    const steps = [[150, () => { mode.textContent = '⏏ TAPE IN'; clock(5025); }], [450, () => { mode.textContent = '◀◀ REW'; scr.classList.add('rew'); }]];
    for (let s = 5025; s > 0; s = Math.floor(s / 2.2)) steps.push([55, () => clock(s)]);
    steps.push([60, () => clock(0)], [250, () => { mode.textContent = '▶ PLAY'; scr.classList.remove('rew'); scr.classList.add('play'); }]);
    for (let s = 1; s <= 3; s++) steps.push([400, () => clock(s)]);
    steps.push([200, () => scr.classList.add('end')], [250, () => {}]);
    return { body: [scr], steps, clear: true };
  }

  function arcade(f) {
    const credits = h('b', {}, '00');
    const start = h('div.ba-start', {}, 'Insert credits');
    const body = [
      h('div.ba-top', {}, h('span', {}, '1UP'), h('span', {}, 'High score'), h('span', {}, '2UP')),
      h('div.ba-scores', {}, h('span', {}, '00'), h('span', {}, String(f.keys * 1000 + f.pages * 10).padStart(7, '0')), h('span', {}, '00')),
      h('pre.ba-logo', {}, LOGO.join('\n')),
      start,
      h('div.ba-foot', {}, h('span', {}, '© PHOSPHOR'), h('span', {}, 'Credit ', credits)),
    ];
    const n = f.plugins.length;
    const each = Math.min(80, 900 / Math.max(1, n));
    const steps = [[500, () => {}]];
    for (let i = 1; i <= n; i++) steps.push([each, () => { credits.textContent = String(i).padStart(2, '0'); }]);
    steps.push([200, () => { start.textContent = 'Press start'; start.classList.add('blink'); }], [1300, () => { start.textContent = 'Player 1 ready'; start.classList.remove('blink'); }], [500, () => {}]);
    return { body, steps };
  }

  boot('lamps', lamps);
  boot('signal', signal);
  boot('vhs', vhs);
  boot('arcade', arcade);
}
