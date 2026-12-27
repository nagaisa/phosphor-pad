// What style.css can't do. The arguments are explained in docs/THEMEPACKS.md.
export default function pack({ h, hhmm, kicker, countOf, btnRow, boot, alert, readout }) {
  // Seven segments, a to g: top, top right, bottom right, bottom, bottom left, top left, middle.
  const SEGS = {
    a: '2,1 3,0 9,0 10,1 9,2 3,2', b: '11,2 12,3 12,9 11,10 10,9 10,3', c: '11,10 12,11 12,17 11,18 10,17 10,11',
    d: '2,19 3,18 9,18 10,19 9,20 3,20', e: '1,10 2,11 2,17 1,18 0,17 0,11', f: '1,2 2,3 2,9 1,10 0,9 0,3', g: '2,10 3,9 9,9 10,10 9,11 3,11',
  };

  const CHARS = {
    0: 'abcdef', 1: 'bc', 2: 'abdeg', 3: 'abcdg', 4: 'bcfg', 5: 'acdfg', 6: 'acdefg', 7: 'abc', 8: 'abcdefg', 9: 'abcdfg',
    '-': 'g', _: 'd', A: 'abcefg', B: 'cdefg', C: 'adef', D: 'bcdeg', E: 'adefg', F: 'aefg', G: 'acdef', H: 'bcefg', I: 'ef', J: 'bcde',
    L: 'def', N: 'ceg', O: 'abcdef', P: 'abefg', Q: 'abcfg', R: 'eg', S: 'acdfg', T: 'defg', U: 'bcdef', V: 'bcdef', Y: 'bcdfg', Z: 'abdeg', '°': 'abfg', ' ': '',
  };

  const cache = new Map();

  function digit(ch) {
    const c = /[a-z]/.test(ch) ? ch.toUpperCase() : ch;
    if (cache.has(c)) return cache.get(c);
    let out = null;
    if (c === ':' || c === '.' || c === ',') {
      const dots = c === ':' ? '<circle cx="2" cy="6" r="1.3"/><circle cx="2" cy="14" r="1.3"/>' : '<circle cx="2" cy="19" r="1.3"/>';
      out = `<svg class="sg-p" viewBox="0 -.5 4 21" aria-hidden="true">${dots}</svg>`;
    } else if (CHARS[c] !== undefined) {
      const on = CHARS[c];
      out = `<svg class="sg-d" viewBox="-1 -.5 14 21" aria-hidden="true">${Object.entries(SEGS).map(([k, p]) => `<polygon points="${p}"${on.includes(k) ? '' : ' class="off"'}/>`).join('')}</svg>`;
    }
    cache.set(c, out);
    return out;
  }

  /** The text drawn as seven-segment digits (characters with no segment shape stay as text). */
  function segments(text) {
    return [...String(text)].map((ch) => digit(ch) ?? `<span class="sg-t">${ch.replace(/[&<>]/g, (x) => `&#${x.charCodeAt(0)};`)}</span>`).join('');
  }

  /** LCD test: every segment lights, then the greeting, then the time. */
  function lcd(f) {
    const big = h('div.blc-big.sg');
    const ann = h('div.blc-ann', {}, ['AM', 'PM', 'ALM', 'SNZ', '♪', 'BAT'].map((x) => h('span', {}, x)));
    const info = h('div.blc-info', {}, '');
    const panel = h('div.blc-panel', {}, ann, big, info);
    const show = (t) => { big.innerHTML = segments(t); };
    show('88:88');
    panel.classList.add('all');
    const steps = [[700, () => { panel.classList.remove('all'); show('    '); }], [250, () => show('HELLO')], [600, () => { show(hhmm()); info.textContent = `${f.plugins.length} plugins · ${f.keys} keys`; }], [1000, () => {}]];
    return { body: [h('div.blc', {}, panel)], steps, clear: true };
  }

  /** LCD: a backlit segment display, the value in big digits, blinking marks along the top. */
  function lcdAlert(list, onDismiss) {
    const a = list[0];
    const v = String(a.value || hhmm()).slice(0, 8);
    const digits = /^[0-9:.,\- %°]+$/.test(v); // words read better as letters than as segments
    const big = h(`div.lc-big${digits ? '.sg' : '.lc-text'}`, { 'aria-hidden': digits ? 'true' : null }, digits ? '' : v);
    if (digits) big.innerHTML = segments(v);
    return h('div.al-lcd', { role: 'alertdialog', 'aria-label': a.title, 'data-level': a.level || 'done' },
      h('div.lc-panel', {},
        h('div.lc-ann', {}, h('span.lc-alm', {}, a.level === 'done' ? 'Alert' : 'Alarm'), h('span', {}, kicker(a)), list.length > 1 ? h('span', {}, countOf(list)) : null, h('span.lc-bell', { 'aria-hidden': 'true' }, '((•))')),
        big,
        h(`div.lc-title${a.title.length > 16 ? '.long' : ''}`, {}, a.title),
        a.detail ? h('div.lc-sub', {}, a.detail) : null),
      btnRow(a, onDismiss, 'lc-btn'));
  }

  readout('segments', { draw(el, text) { el.classList.add('sg'); el.innerHTML = segments(text); } });
  boot('lcd', lcd);
  alert('lcd', lcdAlert);
}
