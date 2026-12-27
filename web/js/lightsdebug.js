// Settings → Debugging → Govee lights: the lights found, what Music Mirror hears and what goes to the light,
// live, with the last commands, a segment test and a button to look for lights again.
import { api } from './api.js';
import { h, btn, toast } from './ui.js';
import { S } from './store.js';

const on = () => (S.plugins || []).some((p) => p.id === 'lights' && p.status === 'active');

export function lightsDebug() {
  const lamp = h('div.lx-lamp');
  const bands = h('div.lx-bands');
  const status = h('pre.dim.small', {}, 'Looking…');
  const log = h('pre.log.lx-log');
  const act = (what, done) => async () => {
    try { await api('GET', `/p/lights/do?what=${what}`); if (done) toast(done); } catch (e) { toast(e.message, 'error'); }
  };
  const body = h('div', { hidden: true },
    h('div.lx-top', {},
      h('div', {}, lamp, h('div.lx-cap', {}, 'Sent to the light')),
      h('div', { style: 'flex: 1; min-width: 220px' }, bands, h('div.lx-cap', {}, 'What Music Mirror hears, bass to treble'))),
    h('div.row.wrap', {},
      btn('Look for lights', act('look', 'Looking for lights on the network'), { cls: 'sm' }),
      btn('Segment test', act('segments'), { cls: 'sm' }),
      btn('Stop', act('stop'), { cls: 'sm' })),
    h('ul.tips', {},
      h('li', {}, 'Segment test: a white segment climbs the light, one at a time, twice. Count the steps to set Segments (Settings → Plugins → Govee Lights); if it climbs down, turn on Segments count from the top.'),
      h('li', {}, 'Nothing found? Turn on LAN Control for the light in the Govee Home app, and check the host computer and the light are on the same network.')),
    log);
  const el = h('section.set-block', {}, h('h3', {}, 'Govee lights'),
    h('p.dim', {}, 'The lights found and what is sent to them, live. Only while this page is open.'), status, body);

  const paint = (box, list, style) => {
    if (box.childElementCount !== list.length) box.replaceChildren(...list.map(() => h('i')));
    [...box.children].forEach((e, i) => style(e, list[i]));
  };
  let busy = false;
  let rest = 0;
  const tick = async () => {
    if (!el.isConnected) { clearInterval(timer); return; }
    if (busy || Date.now() < rest) return;
    if (!on()) { body.hidden = true; status.textContent = 'The Govee Lights plugin is off (Settings → Plugins).'; rest = Date.now() + 2000; return; }
    busy = true;
    try {
      const d = await api('GET', '/p/lights/debug');
      body.hidden = false;
      paint(lamp, d.sent.length ? d.sent : ['#000000'], (e, c) => { e.style.background = c; e.style.boxShadow = `0 0 10px ${c}`; });
      paint(bands, d.bands, (e, v) => { e.style.height = `${Math.round(Math.max(0.01, v) * 100)}%`; });
      const lights = d.lights.length ? d.lights.map((l) => {
        const s = l.status;
        const st = s ? (s.on ? `on, ${s.brightness}%, ${s.kelvin && s.colour === '#000000' ? `white ${s.kelvin}K` : s.colour}` : 'off') : 'no reply yet';
        return `${l.ip}${l.sku ? ` (${l.sku})` : ''}: ${st}${l.heard != null ? `, heard ${l.heard} s ago` : ''}`;
      }).join('\n') : 'No light found yet';
      const fx = d.effect ? `${{ music: 'Music Mirror', gradient: 'Gradient', cover: 'Cover Colours', test: 'Segment test' }[d.effect.kind]}${d.effect.style ? ` (${d.effect.style})` : ''}, key ${d.effect.key}` : 'nothing streaming';
      status.textContent = [
        lights,
        d.listed.length ? `only these, from settings: ${d.listed.join(', ')}` : '',
        d.listening ? '' : `can't listen on UDP ${d.port} (something else has it): commands still go out, replies are lost; trying again every few seconds`,
        `${fx}${d.note ? ` · ${d.note}` : ''}`,
        d.effect ? `sending ${d.sentRate}/s (up to ${d.rate}) · ${d.frames} frames · level ${Math.round(d.level * 100)}%${d.cover.length ? ` · cover colours ${d.cover.join(' ')}` : ''}` : '',
        `segments ${d.segments} · send errors ${d.errors}${d.lastError ? ` (${d.lastError})` : ''}`,
      ].filter(Boolean).join('\n');
      log.textContent = d.log.map(([t, ip, cmd, x]) => `${new Date(t).toLocaleTimeString([], { hour12: false })}.${String(t % 1000).padStart(3, '0')}  ${ip}  ${cmd.padEnd(10)} ${x}`).join('\n');
    } catch (e) {
      body.hidden = true;
      rest = Date.now() + 3000;
      status.textContent = e.message;
    } finally { busy = false; }
  };
  const timer = setInterval(tick, 200);
  requestAnimationFrame(tick);
  return el;
}
