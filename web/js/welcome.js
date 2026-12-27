// The welcome guide: opens by itself on a new deck until a device has started it, and again from
// Settings → About. Everything in it works right away and can be changed later in Settings.
import { S, mutate, emit } from './store.js';
import { h, btn, modal, toast } from './ui.js';
import { icon } from './icons.js';
import { api } from './api.js';
import { TEMPLATES } from './templates.js';
import { addLayoutFrom } from './tabs.js';
import { allLooks } from './looks.js';
import { theme, packTheme, packMini, packLooks, layoutMini, autostartField } from './settings.js';

const LOOKS = ['Plain Dark', 'P1 Green', 'Mono Dots', 'Paper', 'Sunset Drive', 'Neon', 'Hologram', 'Radar'];
const LAYOUTS = ['Music', 'Desk', 'System', 'Mixer', 'Gaming', 'Streaming'];
// the plugins to choose from: the extras, which are for particular apps, devices and habits
const PLUGINS = [
  ['Every day', ['timers', 'todo', 'calendar', 'weather', 'news', 'notify', 'alerts', 'scenes']],
  ['Streaming and chat', ['discord', 'obs', 'twitch', 'golive', 'chatterino', 'vtubestudio']],
  ['Sound and devices', ['ytmusic', 'soundboard', 'arctis', 'lights', 'displays', 'kdeconnect']],
  ['More', ['steam', 'autolayout', 'web']],
];
const SETUP = ['discord', 'obs', 'twitch', 'chatterino', 'vtubestudio', 'ytmusic', 'lights', 'kdeconnect', 'calendar']; // they need something from you first

const MINE = 'phosphor.welcome'; // this device has the guide open, at this step
const remember = (v) => { try { if (v === null) localStorage.removeItem(MINE); else localStorage.setItem(MINE, String(v)); } catch { /* private mode */ } };
const remembered = () => { try { return localStorage.getItem(MINE); } catch { return null; } };

let showing = null;
/** On a new deck. state: "new", "started" (on some device; only that one goes on with it) or nothing. */
export function offerWelcome(state) {
  if (!state || showing || (state === 'started' && remembered() === null)) return;
  openWelcome(state === 'started' ? Number(remembered()) || 0 : 0);
}

const say = (...text) => h('p', {}, ...text);
const failed = (err) => toast(err.message, 'error');

export function openWelcome(at = 0) {
  if (showing) return;
  const added = new Set(); const chosen = new Set(); // layouts
  const body = h('div.wl-body');
  const dots = h('div.wl-dots', { 'aria-hidden': 'true' });
  const foot = h('div.wl-foot');

  const welcome = () => [
    say('Phosphor turns any screen into a board of keys for the host computer, the one Phosphor runs on. Tap a key, and it happens there.'),
    h('ul.wl-list', {},
      h('li', {}, icon('grid', 18), h('span', {}, h('b', {}, 'Keys'), ' run actions or show something live, like the song playing.')),
      h('li', {}, icon('plug', 18), h('span', {}, h('b', {}, 'Plugins'), ' decide what keys can do. Use the ones you want.')),
      h('li', {}, icon('palette', 18), h('span', {}, h('b', {}, 'Theme packs'), ' decide how it looks. Every part can be changed.'))),
    h('p.dim', {}, 'This takes a minute or two. You can change all of it later.'),
  ];

  const look = () => {
    const looks = LOOKS.map((n) => packLooks().find((l) => l.name === n)).filter(Boolean);
    const wears = (l) => ['accent', 'keyStyle', 'background', 'bgStyle'].every((k) => S.deck.theme[k] === packTheme(l)[k]);
    return [
      say('Pick one to start with. It changes right away.'),
      h('div.presets.look-presets', {}, looks.map((l) => h(`button${wears(l) ? '.on' : ''}`, { type: 'button', 'aria-pressed': String(wears(l)), style: { '--c': l.swatch || l.theme.accent },
        onClick: () => { theme((t) => Object.assign(t, packTheme(l))); draw(); } }, packMini(l), h('b', {}, l.name), h('span.dim', {}, l.description)))),
      h('p.dim', {}, `${packLooks().length} looks, and every colour, shape and font, are in Settings → Look.`),
    ];
  };

  const layouts = () => [
    say('Your deck starts with a small layout for music, volume and apps. Add ready-made ones for what you do; they become tabs at the top.'),
    h('div.lt-grid', {}, LAYOUTS.map((n) => TEMPLATES.find((t) => t.bundle.name === n)).filter(Boolean).map(({ bundle: b, desc }) => {
      const on = chosen.has(b.name);
      return h('div.lt-card', {}, h(`button.lt-pick${on ? '.on' : ''}`, { type: 'button', 'aria-pressed': String(on), disabled: added.has(b.name),
        onClick: () => { chosen[on ? 'delete' : 'add'](b.name); draw(); } },
      layoutMini(b.cols, b.rows, b.pages.p.keys.map((k) => [k.x, k.y, k.w, k.h])), h('b', {}, b.name, on ? icon('check', 15) : null), h('small', {}, added.has(b.name) ? 'Added' : desc)));
    })),
    h('p.dim', {}, 'Pick none to build your own. More are in Settings → Tabs → New layout.'),
  ];
  const addLayouts = () => {
    const want = [...chosen].filter((n) => !added.has(n));
    if (!want.length) return;
    mutate((d) => { for (const n of want) { addLayoutFrom(d, structuredClone(TEMPLATES.find((t) => t.bundle.name === n).bundle), { name: n, allLooks }); added.add(n); } });
  };

  const plugins = () => {
    const extras = PLUGINS.flatMap(([, ids]) => ids).map((id) => S.plugins.find((p) => p.id === id)).filter(Boolean);
    const isOn = (p) => p.status !== 'disabled';
    const flip = async (list, on) => {
      body.inert = true;
      try {
        for (const p of list) if (isOn(p) !== on) await api('POST', `/api/plugins/${p.id}/${on ? 'enable' : 'disable'}`);
        S.plugins = (await api('GET', '/api/plugins')).plugins;
      } catch (err) { failed(err); }
      body.inert = false;
      if (steps[step].draw === plugins) draw();
    };
    return [
      say('Turn off what you won’t use, to keep the list of actions short. Media, volume, apps, clock and computer stats are always handy, so they aren’t listed here.'),
      h('div.row.wrap', {}, btn('All on', () => flip(extras, true), { cls: 'sm' }), btn('All off', () => flip(extras, false), { cls: 'sm' })),
      PLUGINS.map(([name, ids]) => [h('h3.lt-head', {}, name), h('div.wl-plugins', {}, ids.map((id) => extras.find((p) => p.id === id)).filter(Boolean).map((p) =>
        h('label.wl-plugin', { title: p.description }, h('span', {}, h('b', {}, p.name), SETUP.includes(p.id) ? h('small.dim', {}, 'needs a short setup') : null),
          h('span.switch', {}, h('input', { type: 'checkbox', checked: isOn(p), onChange: (e) => flip([p], e.target.checked) }), h('i')))))]),
      h('p.dim', {}, 'Settings → Plugins has their settings and setup, and is where you add your own.'),
    ];
  };

  let addr = 0;
  const devices = () => {
    const all = S.server.addresses || [];
    const pin = h('p.wl-pin');
    if (!S.security.pinSet) pin.textContent = 'No PIN is set, so any device on your network can use the deck.';
    else if (S.server.isLocal) api('GET', '/api/security/pin').then((r) => pin.replaceChildren('PIN ', h('b.mono', {}, r.pin))).catch(() => {});
    else pin.textContent = 'It asks for the PIN shown on the host computer.';
    if (!all.length) return [say('The host computer isn’t on a network, so other devices can’t reach it yet. Once it is, the address to open is in Settings → Connect.')];
    return [
      say('Open the deck on a phone or tablet on the same network: scan this, or type the address.'),
      h('div.wl-connect', {}, h('img.wl-qr', { src: `/api/qr?n=${addr}`, alt: `QR code for ${all[addr]}`, width: 190, height: 190 }),
        h('div', {}, all.map((u, i) => h(`button.wl-addr.mono${i === addr ? '.on' : ''}`, { type: 'button', onClick: () => { addr = i; draw(); } }, u)), pin,
          h('p.dim', {}, 'Then use “Add to Home Screen” in its browser, and it opens like an app.'))),
      h('details', {}, h('summary', {}, 'It doesn’t open?'),
        h('ul.tips', {}, h('li', {}, 'Check that both are on the same network (not a guest Wi-Fi).'), all.length > 1 ? h('li', {}, 'Try the other address.') : null,
          h('li', {}, `Allow port ${S.server.port} in the host computer’s firewall. With firewalld: `, h('code', {}, `sudo firewall-cmd --add-port=${S.server.port}/tcp --permanent && sudo firewall-cmd --reload`)))),
    ];
  };

  const basics = () => [
    h('ul.wl-list', {},
      h('li', {}, icon('edit', 18), h('span', {}, h('b', {}, 'Change the deck'), ' with the pencil at the top right, or ', h('kbd', {}, 'E'), '. Drag actions onto the grid, and click a key to set it up.')),
      h('li', {}, icon('layers', 18), h('span', {}, h('b', {}, 'One key can do more'), ': give it a long press or a double tap, or make it a toggle.')),
      h('li', {}, icon('folder', 18), h('span', {}, h('b', {}, 'Folders and tabs'), ' hold more keys. A Folder key opens a page; tabs at the top switch layouts.')),
      h('li', {}, icon('volume', 18), h('span', {}, h('b', {}, 'Faders'), ' follow your finger: drag them.')),
      h('li', {}, icon('settings', 18), h('span', {}, h('b', {}, 'Settings'), ' is the gear at the top right. This guide is there too, under About.'))),
    S.server.isLocal ? autostartField() : null,
  ];

  const steps = [
    { title: 'Welcome to Phosphor', draw: welcome, next: 'Set it up' },
    { title: 'Choose a look', draw: look },
    { title: 'What will you use it for?', draw: layouts, leave: addLayouts },
    { title: 'Choose your plugins', draw: plugins },
    { title: 'Add your other devices', draw: devices },
    { title: 'The basics', draw: basics },
  ];
  let step = Math.min(Math.max(0, at), steps.length - 1);

  const go = (n) => {
    if (n > step) steps[step].leave?.();
    step = n;
    remember(step);
    api('POST', '/api/welcome', { state: 'started' }).catch(() => {});
    draw(); body.parentElement.scrollTop = 0;
    m.root.querySelector('.dialog-head h2').textContent = steps[step].title;
    m.root.querySelector('.dialog').setAttribute('aria-label', steps[step].title);
    foot.querySelector('.primary')?.focus();
  };
  const finish = () => { finished = true; m.close(); };
  let finished = false;
  const focusable = () => [...body.querySelectorAll('button, input, summary')];
  const draw = () => {
    const last = step === steps.length - 1;
    const at = focusable().indexOf(document.activeElement); // redrawing the same step keeps your place
    body.replaceChildren(...steps[step].draw().flat(3).filter(Boolean));
    if (at >= 0) focusable()[at]?.focus({ preventScroll: true });
    dots.replaceChildren(...steps.map((_, i) => h(`i${i === step ? '.on' : ''}`)));
    foot.replaceChildren(
      step ? btn('Back', () => go(step - 1)) : btn('Skip', () => m.close()),
      dots,
      h('div.row', {}, last ? btn('Open editor', () => { finish(); emit('open-page', S.pageId, true); }) : null,
        btn(last ? 'Go to my deck' : steps[step].next || 'Next', () => (last ? finish() : go(step + 1)), { cls: 'primary' })));
  };

  let outside = false;
  const m = modal({ title: steps[step].title, size: 'wide', cls: 'welcome', body: h('div', {}, body), actions: [],
    mayClose: () => { const was = outside; outside = false; return !was; }, // a tap beside it shouldn't end it
    onClose: () => {
      showing = null; remember(null);
      api('POST', '/api/welcome', { state: 'done' }).catch(() => {});
      if (!finished) toast('You can open this guide again in Settings → About.');
    } });
  m.root.addEventListener('pointerdown', (e) => { outside = e.target === m.root; }, true);
  m.root.querySelector('.dialog').append(foot);
  showing = m;
  draw();
  foot.querySelector('.primary')?.focus();
}
