// Controls for setting up alerts: a sound picker and the per-event table for Twitch. Used in the key
// editor (go-live alerts on Twitch Channel keys) and in Settings → Plugins (alerts for events).
import { api } from './api.js';
import { h, btn, toast, pickFile } from './ui.js';
import { previewAlert, previewEverywhere, alertStyles } from './alerts.js';

const AUDIO_TYPES = { mp3: 'audio/mpeg', ogg: 'audio/ogg', opus: 'audio/ogg', oga: 'audio/ogg', wav: 'audio/wav', flac: 'audio/flac', m4a: 'audio/mp4', aac: 'audio/mp4', webm: 'audio/webm' };

/** Asks for a sound file and uploads it to the computer: {url, name}, or null if none was chosen. */
export async function chooseSound() {
  const file = await pickFile('audio/*,.mp3,.ogg,.opus,.wav,.flac,.m4a,.aac,.webm');
  if (!file) return null;
  const type = file.type || AUDIO_TYPES[file.name.split('.').pop().toLowerCase()] || '';
  if (!type.startsWith('audio/')) { toast('That isn’t a sound file Phosphor knows (MP3, OGG, WAV, FLAC, M4A or WebM)', 'error'); return null; }
  if (file.size > 10 * 1024 * 1024) { toast('That file is larger than 10 MB', 'error'); return null; }
  try {
    const { url } = await api('POST', '/api/upload', file, { raw: true, type });
    return { url, name: file.name };
  } catch (err) { toast(err.message, 'error'); return null; }
}

/** The file's name with Choose / Listen / Remove. value is {url, name} or empty; volume() is 0–100. */
export function soundPicker(value, onChange, volume = () => 80) {
  let test = null;
  const stop = () => { test?.pause(); test = null; };
  const listen = () => {
    if (test) { stop(); return; }
    test = new Audio(value.url);
    test.volume = Math.max(0, Math.min(1, Number(volume() ?? 80) / 100));
    test.onended = stop;
    test.play().catch((err) => { stop(); toast(`Couldn’t play it: ${err.message}`, 'error'); });
  };
  const has = value?.url;
  return h('div.row.wrap.snd', {},
    h(`span.mono${has ? '' : '.dim'}`, { style: { marginRight: '8px', overflowWrap: 'anywhere' } }, has ? value.name || 'Your sound' : 'No sound'),
    btn(has ? 'Change…' : 'Choose a file…', async () => { const s = await chooseSound(); if (s) { stop(); onChange(s); } }, { cls: 'sm', ic: 'upload' }),
    has ? btn('Listen', listen, { cls: 'sm', ic: 'play' }) : null,
    has ? btn('Remove', () => { stop(); onChange(null); }, { cls: 'sm', ic: 'x' }) : null);
}

const EVENTS = [
  { kind: 'follow', label: 'Follows', title: 'Viewer', detail: 'followed' },
  { kind: 'sub', label: 'Subscriptions', title: 'Viewer', detail: 'subscribed (tier 1)' },
  { kind: 'gift', label: 'Gifted subs', title: 'Viewer', detail: 'gifted 5 subs', min: 'From how many subs' },
  { kind: 'cheer', label: 'Cheers', title: 'Viewer', detail: 'cheered 500 bits', min: 'From how many bits' },
  { kind: 'raid', label: 'Raids', title: 'Raider', detail: 'is raiding with 42 viewers', min: 'From how many viewers' },
  { kind: 'ad', label: 'Ad break starting', title: 'Ad break', detail: 'starting now, 90 seconds' },
  { kind: 'redeem', label: 'Channel point rewards', title: 'Viewer', detail: 'redeemed Hydrate! (500 points)', min: 'From how many points' },
  { kind: 'hype', label: 'Hype trains (start, level up, end)', title: 'Hype train!', detail: 'level 1 · 4:59 left', min: 'From which level' },
  { kind: 'poll', label: 'Poll results', title: 'Cats', detail: 'won the poll “Best pet?” with 62% of 140 votes', min: 'From how many votes' },
  { kind: 'prediction', label: 'Prediction results', title: 'Yes', detail: 'won “Will we win?”: 40 people share 12K points', min: 'From how many points' },
];

/** Settings → Plugins → Twitch: for each kind of event, off / banner / full screen, a minimum,
 *  a sound and whether it repeats, with a preview. The value is the whole object; the current one
 *  (with older settings folded in) comes from `from`. */
export function eventAlertsField(f, value, onChange) {
  const body = h('div.ev-alerts', {}, h('span.dim.mono', {}, 'Loading…'));
  let rules = null;
  const save = () => onChange(JSON.parse(JSON.stringify(rules)));
  const render = () => {
    const rows = EVENTS.map((e) => {
      const r = rules[e.kind];
      const set = (k, v, again = false) => { r[k] = v; save(); if (again) render(); };
      const style = h('select.in', { onChange: (ev) => set('style', ev.target.value, true) },
        [{ value: 'off', label: 'Off' }, ...alertStyles()].map(({ value: v, label: l }) => h('option', { value: v, selected: r.style === v }, l)));
      const on = r.style !== 'off';
      const alertOf = () => ({ id: `twitch:preview:${e.kind}`, style: r.style, level: 'done',
        title: e.title, detail: e.detail, value: '', buttons: e.kind === 'raid' ? [{ label: 'Shout out' }, { label: 'Open' }] : e.kind === 'redeem' ? [{ label: 'Done' }, { label: 'Refund' }] : ['ad', 'hype', 'poll', 'prediction'].includes(e.kind) ? [] : [{ label: 'Open' }], sound: r.sound?.url || '', volume: Number(rules.volume ?? 80), repeat: !!r.repeat && !!r.sound });
      const preview = () => previewAlert(alertOf());
      return h(`div.ev-row${on ? '' : '.ev-off'}`, {},
        h('div.row.wrap', {}, h('b.ev-name', {}, e.label), style, on ? btn('Preview', preview, { cls: 'sm', ic: 'eye' }) : null,
          on ? btn('Every screen', () => previewEverywhere(alertOf()), { cls: 'sm', ic: 'monitor', title: 'Preview on every screen' }) : null),
        on ? h('div.ev-more', {},
          e.min ? h('label.row', {}, h('span.dim', {}, e.min),
            h('input.in.num', { type: 'number', min: 1, value: r.min ?? 1, style: { width: '7em' }, onChange: (ev) => set('min', Math.max(1, Math.round(Number(ev.target.value) || 1))) })) : null,
          soundPicker(r.sound, (s) => set('sound', s, true), () => rules.volume),
          r.sound ? h('label.row', {}, h('input', { type: 'checkbox', checked: !!r.repeat, onChange: (ev) => set('repeat', ev.target.checked) }),
            h('span', {}, 'Repeat until dismissed (the alert stays up until then)')) : null) : null);
    });
    const vol = h('label.row', {}, h('span.dim', {}, 'Sound volume'),
      h('input', { type: 'range', min: 0, max: 100, value: rules.volume ?? 80, onInput: (ev) => { rules.volume = Number(ev.target.value); volText.textContent = `${rules.volume}%`; save(); } }));
    const volText = h('span.mono', {}, `${rules.volume ?? 80}%`);
    vol.append(volText);
    body.replaceChildren(...rows, vol);
  };
  api('GET', f.from).then((r) => { rules = value && typeof value === 'object' && value.follow ? { ...r, ...value } : r; render(); })
    .catch((err) => body.replaceChildren(h('span.dim', {}, err.message)));
  return h('div.fld', {}, h('span.lbl', {}, f.label), f.help ? h('p.help', {}, f.help) : null, body);
}
