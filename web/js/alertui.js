// Controls for setting up alerts: a sound picker and the per-event table for Twitch. Used in the key
// editor (go-live alerts on Twitch Channel keys) and in Settings → Plugins (alerts for events).
import { api } from './api.js';
import { h, btn, iconBtn, toast, modal, confirmDialog, pickFile, segmented } from './ui.js';
import { icon } from './icons.js';
import { previewAlert, previewEverywhere, alertStyles } from './alerts.js';

const AUDIO_TYPES = { mp3: 'audio/mpeg', ogg: 'audio/ogg', opus: 'audio/ogg', oga: 'audio/ogg', wav: 'audio/wav', flac: 'audio/flac', m4a: 'audio/mp4', aac: 'audio/mp4', webm: 'audio/webm' };

/** Asks for a sound file and uploads it to the computer: {url, name}, or null if none was chosen. */
async function uploadSound() {
  const file = await pickFile('audio/*,.mp3,.ogg,.opus,.wav,.flac,.m4a,.aac,.webm');
  if (!file) return null;
  const type = file.type || AUDIO_TYPES[file.name.split('.').pop().toLowerCase()] || '';
  if (!type.startsWith('audio/')) { toast('That isn’t a sound file Phosphor knows (MP3, OGG, WAV, FLAC, M4A or WebM)', 'error'); return null; }
  if (file.size > 10 * 1024 * 1024) { toast('That file is larger than 10 MB', 'error'); return null; }
  try {
    const { url } = await api('POST', `/api/upload?name=${encodeURIComponent(file.name)}`, file, { raw: true, type });
    return { url, name: file.name };
  } catch (err) { toast(err.message, 'error'); return null; }
}

let test = null; // the sound being listened to: { url, button, audio, timer }
function stopTest() {
  const was = test; test = null;
  if (!was) return;
  clearInterval(was.timer); was.audio.pause();
  was.button.replaceChildren(...was.kids);
}

/** Makes a button play a sound, and stop it when pressed again. Only one plays at a time, and it stops when its
 *  button goes away (the list is closed, another key or page is opened). */
function listens(button, url, volume = () => 80) {
  button.addEventListener('click', () => {
    const mine = test?.button === button;
    stopTest();
    if (mine) return;
    const audio = new Audio(url);
    audio.volume = Math.max(0, Math.min(1, Number(volume() ?? 80) / 100));
    const over = () => { if (test?.audio === audio) stopTest(); };
    audio.onended = over;
    test = { url, button, audio, kids: [...button.childNodes], timer: setInterval(() => { if (!button.isConnected || button.closest('.scrim.out')) over(); }, 100) };
    button.replaceChildren(icon('stop', 15), ...(button.classList.contains('btn') ? ['Stop'] : []));
    audio.play().catch((err) => { if (test?.audio === audio) { stopTest(); toast(`Couldn’t play it: ${err.message}`, 'error'); } });
  });
  return button;
}
const hearButton = (s, volume) => listens(h('button.snd-hear', { type: 'button', 'aria-label': `Listen to ${s.name}`, title: 'Listen' }, icon('play', 15)), s.url, volume);

/** Settings → Sounds: every uploaded sound, to hear, add and delete. */
export function soundsPage() {
  const list = h('div.snd-list', {}, h('span.dim.mono', {}, 'Loading…'));
  const load = async () => {
    try {
      const { sounds } = await api('GET', '/api/sounds');
      list.replaceChildren(...(sounds.length ? sounds.map((s) => h('div.snd-item', {}, hearButton(s),
        h('div.snd-name', {}, h('span', {}, s.name), h('small', {}, s.used ? `Used in ${s.used} place${s.used === 1 ? '' : 's'}` : 'Not used')),
        h('button.snd-hear.snd-del', { type: 'button', 'aria-label': `Delete ${s.name}`, title: 'Delete', onClick: () => remove(s) }, icon('trash', 15)))) : [h('p.dim', {}, 'No sounds yet.')]));
    } catch (err) { list.replaceChildren(h('p.dim', {}, err.message)); }
  };
  const remove = async (s) => {
    const uses = s.used ? ` It’s used in ${s.used} place${s.used === 1 ? '' : 's'}: alarms and timers there go back to the built-in sound, anything else goes quiet.` : '';
    if (!await confirmDialog('Delete this sound?', `“${s.name}” is deleted from the host computer.${uses}`)) return;
    try { await api('POST', '/api/sounds/delete', { url: s.url }); toast(`Deleted “${s.name}”`); } catch (err) { toast(err.message, 'error'); }
    load();
  };
  load();
  return h('div', {}, list, h('div.row', { style: { marginTop: '10px' } }, btn('Upload a sound…', async () => { const s = await uploadSound(); if (s) { toast(`Added “${s.name}”`, 'success'); load(); } }, { cls: 'sm', ic: 'upload' })));
}

/** The sounds uploaded so far, for any key or alert, and a button to upload another: {url, name}, or null. */
async function chooseSound(current, volume) {
  let sounds = [];
  try { ({ sounds } = await api('GET', '/api/sounds')); } catch { /* an older Phosphor: only new ones */ }
  if (!sounds.length) return uploadSound();
  return new Promise((resolve) => {
    let picked = null;
    const dlg = modal({ title: 'Choose a sound', onClose: () => { stopTest(); resolve(picked); },
      body: (close) => h('div.snd-list', {}, sounds.map((s) => {
        return h(`div.snd-item${s.url === current ? '.on' : ''}`, {}, hearButton(s, volume),
          h('button.snd-name', { type: 'button', onClick: () => { picked = { url: s.url, name: s.name }; close(); } }, h('span', {}, s.name), s.url === current ? icon('check', 15) : null));
      })),
      actions: [{ label: 'Upload another…', run: async (close) => { stopTest(); const s = await uploadSound(); if (s) { picked = s; close(); } } }] });
    dlg.root.querySelector('.snd-item.on')?.scrollIntoView({ block: 'nearest' });
  });
}

/** The file's name with Choose / Listen / Remove. value is {url, name} or empty; volume() is 0–100. */
export function soundPicker(value, onChange, volume = () => 80) {
  const has = value?.url;
  return h('div.row.wrap.snd', {},
    h(`span.mono${has ? '' : '.dim'}`, { style: { marginRight: '8px', overflowWrap: 'anywhere' } }, has ? value.name || 'Your sound' : 'No sound'),
    btn(has ? 'Change…' : 'Choose a sound…', async () => { stopTest(); const s = await chooseSound(value?.url, volume); if (s) onChange(s); }, { cls: 'sm', ic: 'upload' }),
    has ? listens(btn('Listen', () => {}, { cls: 'sm', ic: 'play' }), value.url, volume) : null,
    has ? btn('Remove', () => { stopTest(); onChange(null); }, { cls: 'sm', ic: 'x' }) : null);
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

const MESSAGES = [
  { kind: 'dm', label: 'Direct messages', title: 'Sam', detail: 'sent you a message', id: 'discord' },
  { kind: 'mention', label: 'Mentions of you', title: 'Sam', detail: 'mentioned you in #general · Friends', id: 'discord' },
  { kind: 'server', label: 'Messages in chosen servers', title: 'Sam', detail: 'wrote in #general · Friends', id: 'discord' },
];

/** Settings → Plugins → Twitch, and Discord's messages (events: 'discord'): for each kind of event, off / banner / full screen, a minimum,
 *  a sound and whether it repeats, with a preview. The value is the whole object; the current one
 *  (with older settings folded in) comes from `from`. */
export function eventAlertsField(f, value, onChange) {
  const events = f.events === 'discord' ? MESSAGES : EVENTS;
  const body = h('div.ev-alerts', {}, h('span.dim.mono', {}, 'Loading…'));
  let rules = null;
  const save = () => onChange(JSON.parse(JSON.stringify(rules)));
  const render = () => {
    const rows = events.map((e) => {
      const r = rules[e.kind];
      const set = (k, v, again = false) => { r[k] = v; save(); if (again) render(); };
      const style = h('select.in', { onChange: (ev) => set('style', ev.target.value, true) },
        [{ value: 'off', label: 'Off' }, ...alertStyles()].map(({ value: v, label: l }) => h('option', { value: v, selected: r.style === v }, l)));
      const on = r.style !== 'off';
      const alertOf = () => ({ id: `${e.id || 'twitch'}:preview:${e.kind}`, style: r.style, level: 'done',
        title: e.title, detail: e.detail, value: '', buttons: e.id ? [] : e.kind === 'raid' ? [{ label: 'Shout out' }, { label: 'Open' }] : e.kind === 'redeem' ? [{ label: 'Done' }, { label: 'Refund' }] : ['ad', 'hype', 'poll', 'prediction'].includes(e.kind) ? [] : [{ label: 'Open' }], sound: r.sound?.url || '', volume: Number(rules.volume ?? 80), repeat: !!r.repeat && !!r.sound });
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
  api('GET', f.from).then((r) => { rules = value && typeof value === 'object' && value[events[0].kind] ? { ...r, ...value } : r; render(); })
    .catch((err) => body.replaceChildren(h('span.dim', {}, err.message)));
  return h('div.fld', {}, h('span.lbl', {}, f.label), f.help ? h('p.help', {}, f.help) : null, body);
}

/** Things to tick from a list the plugin gives ({options: [{value, label}], note}), e.g. Discord servers. The value
 *  is the ticked ones as {value, label}, so they're still named when the list can't be read. */
export function checklistField(f, value, onChange) {
  let on = Array.isArray(value) ? value : [];
  const note = h('p.help.warn', { hidden: true });
  const list = h('div.check-list', {}, h('span.dim.mono', {}, 'Loading…'));
  const find = h('input.in', { type: 'search', placeholder: 'Find…', 'aria-label': `Find in ${f.label}`, hidden: true, onInput: () => {
    for (const el of list.children) el.hidden = !el.textContent.toLowerCase().includes(find.value.trim().toLowerCase());
  } });
  const draw = (options) => {
    const all = [...options, ...on.filter((s) => !options.some((o) => o.value === s.value))].sort((a, b) => a.label.localeCompare(b.label));
    const ticked = (o) => on.some((s) => s.value === o.value);
    all.sort((a, b) => ticked(b) - ticked(a)); // the ticked ones first
    find.hidden = all.length < 9;
    list.replaceChildren(...(all.length ? all.map((o) => h('label.row', {}, h('input', { type: 'checkbox', checked: ticked(o), onChange: (e) => {
      on = on.filter((s) => s.value !== o.value);
      if (e.target.checked) on = [...on, { value: o.value, label: o.label }];
      onChange(on);
    } }), h('span', {}, o.label))) : [h('span.dim', {}, 'None to show.')]));
  };
  api('GET', f.from).then((r) => { draw(r.options || []); note.textContent = r.note || ''; note.hidden = !r.note; })
    .catch(() => { draw([]); note.textContent = 'Turn this plugin on to see the list.'; note.hidden = false; });
  return h('div.fld', {}, h('span.lbl', {}, f.label), note, find, list, f.help ? h('p.help', {}, f.help) : null);
}

/** A level for each option, 1 being the highest: { value: level }. even: all start on 1 instead of their own. */
export function levelsField(f, value, onChange, even = false) {
  const of = (o) => value?.[o.value] ?? (even ? 1 : o.level);
  const levels = Object.fromEntries(f.options.map((o) => [o.value, of(o)]));
  const steps = Array.from({ length: f.levels }, (_, i) => ({ value: i + 1, label: String(i + 1), title: i ? `Level ${i + 1}` : 'Level 1: goes first' }));
  return h('div.fld', {}, h('span.lbl', {}, f.label),
    h('div.levels', {}, f.options.map((o) => {
      const seg = segmented(steps, levels[o.value], (v) => { levels[o.value] = v; onChange({ ...levels }); });
      seg.setAttribute('aria-label', o.label);
      return h('div.level', { 'data-kind': o.value }, h('div', {}, h('b', {}, o.label), o.help ? h('small.dim', {}, o.help) : null), seg);
    })),
    f.help ? h('p.help', {}, f.help) : null);
}

// What a rule can go by. unit: it takes a number; hint: it takes words.
const HIDE_BY = [
  { value: 'title', label: 'name has', hint: 'title or artist' },
  { value: 'site', label: 'address has', hint: 'example.com' },
  { value: 'app', label: 'app has', hint: 'firefox' },
  { value: 'shorter', label: 'under (seconds)', unit: 'seconds' },
  { value: 'longer', label: 'over (minutes)', unit: 'minutes' },
  { value: 'no_length', label: 'no length (live)' },
  { value: 'no_cover', label: 'no cover' },
  { value: 'no_artist', label: 'no artist' },
];

/** Media: what never shows on the media keys. Saved as [{ kind, by, value }]; below it, what's open now and what the saved rules do to it. */
export function sourceRulesField(f, value, onChange) {
  const rules = (Array.isArray(value) ? value : []).map((r) => ({ ...r }));
  const changed = () => onChange(rules.map((r) => ({ ...r })));
  const body = h('div.rules');
  const now = h('div.sources');
  const options = (list) => list.map((o) => h('option', { value: o.value }, o.label));
  const draw = () => body.replaceChildren(...rules.map((r, i) => {
    const by = HIDE_BY.find((b) => b.value === r.by) || HIDE_BY[0];
    return h('div.row.rule.hide-rule', {},
      h('select.in', { value: r.kind || '', 'aria-label': 'Kind of source', onChange: (e) => { r.kind = e.target.value; changed(); } }, options(f.options)),
      h('select.in', { value: by.value, 'aria-label': 'Hidden if it', onChange: (e) => { r.by = e.target.value; r.value = ''; changed(); draw(); } }, options(HIDE_BY)),
      by.hint || by.unit ? h('input.in', { type: by.unit ? 'number' : 'text', min: by.unit ? 0 : null, step: by.unit ? 'any' : null, value: r.value ?? '', placeholder: by.unit || by.hint, 'aria-label': by.unit || 'Words', onInput: (e) => { r.value = e.target.value; changed(); } }) : null,
      iconBtn('x', 'Remove', () => { rules.splice(i, 1); changed(); draw(); }));
  }));
  draw();
  const pull = async () => {
    try {
      const { sources } = await api('GET', f.from);
      now.replaceChildren(h('small.dim', {}, sources.length ? 'Open now, with the saved rules:' : 'Play something to see it here.'),
        ...sources.map((s) => h(`div.source${s.hidden ? '.is-hid' : ''}`, {}, h('span', {}, s.title),
          h('small.dim', {}, [s.player, f.options.find((o) => o.value === s.kind)?.label, s.playing ? 'playing' : 'paused', s.hidden ? 'hidden' : ''].filter(Boolean).join(' · ')))));
    } catch { now.replaceChildren(h('small.dim', {}, 'Turn this plugin on to see what’s open.')); }
  };
  pull();
  const timer = setInterval(() => { if (!now.isConnected) clearInterval(timer); else if (now.offsetParent) pull(); }, 2500); // only while it's unfolded
  return h('div.fld', {}, h('span.lbl', {}, f.label), body,
    btn('Add rule', () => { rules.push({ kind: '', by: 'title', value: '' }); changed(); draw(); }, { ic: 'plus', cls: 'sm' }), now, f.help ? h('p.help', {}, f.help) : null);
}
