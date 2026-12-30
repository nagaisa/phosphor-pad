// What a key press is about to do, as a short command for the status line: "PAUSE", "MIC MUTE",
// "CD STREAM", "KEYS CTRL+C". Worked out from the key's state just before the press, so a
// play/pause key says PLAY or PAUSE and a mute key says MUTE or UNMUTE.
import { S } from './store.js';

const base = (p) => String(p || '').split(/[\\/]/).filter(Boolean).pop() || '';
const host = (u) => { try { return new URL(u).host; } catch { return String(u || '').slice(0, 40); } };
const pageName = (id) => S.deck.pages[id]?.name || 'page';
const muted = (st) => !!st.alert || /-(x|off)$/.test(st.icon || '');
const signed = (n, unit = '') => `${n >= 0 ? '+' : ''}${n}${unit}`;
const quoteShort = (t, n = 28) => `"${String(t).length > n ? `${String(t).slice(0, n)}…` : t}"`;

/** Is something playing right now? (from the key itself, or any media key on the deck) */
function playing(st) {
  if (st.media && !st.media.empty) return st.media.playing;
  if (st.icon === 'i:pause') return true;
  if (st.icon === 'i:play') return false;
  for (const s of Object.values(S.states)) if (s.media && !s.media.empty && s.media.title) return s.media.playing;
  return null;
}
const playPause = (st) => { const p = playing(st); return p === true ? 'PAUSE' : p === false ? 'PLAY' : 'PLAY / PAUSE'; };
const onOff = (mode, st, on, off) => (mode === 'on' || mode === 'start' ? on : mode === 'off' || mode === 'stop' ? off : muted(st) ? off : on);

const timerCmd = (s, st, what) => ({ reset: `RESET ${what}`, add: '+1 MINUTE', skip: 'NEXT PART' }[s.on_press] || (st.alert ? `CLEAR ${what}` : st.active ? `PAUSE ${what}` : `START ${what}`));

const DESCRIBE = {
  'media.now-playing': (s, st) => (s.on_press === 'next' ? 'NEXT TRACK' : s.on_press === 'none' ? null : playPause(st)),
  'media.play-pause': (s, st) => playPause(st),
  'media.next': () => 'NEXT TRACK',
  'media.previous': () => 'PREVIOUS TRACK',
  'media.stop': () => 'STOP',
  'media.seek': (s) => `SEEK ${signed(Number(s.seconds ?? 10), 'S')}`,
  'visualizer.spectrum': (s, st) => (s.on_press === 'none' ? null : playPause(st)),

  'system.run': (s) => (s.command ? `RUN ${s.command}` : null),
  'system.open': (s) => (s.target ? `OPEN ${base(s.target)}` : null),
  'system.hotkey': (s) => (s.keys ? `KEYS ${s.keys}` : null),
  'system.modifier': (s) => `KEY ${s.mod || 'ctrl'}`,
  'system.type': (s) => (s.text ? `TYPE ${quoteShort(s.text)}` : null),
  'system.volume': (s) => { const n = Number(s.step ?? 5); return { up: `VOLUME +${n}%`, down: `VOLUME -${n}%`, mute_on: 'VOLUME MUTE', mute_off: 'VOLUME UNMUTE', mute: 'VOLUME MUTE / UNMUTE', set: `VOLUME ${n}%` }[s.mode || 'up']; },
  'system.app-mute': (s, st) => `${muted(st) ? 'UNMUTE' : 'MUTE'} ${s.app || 'APP'}`,
  'system.mic-mute': (s, st) => (s.mode === 'on' ? 'MIC MUTE' : s.mode === 'off' ? 'MIC UNMUTE' : muted(st) ? 'MIC UNMUTE' : 'MIC MUTE'),

  'discord.mute': (s, st) => onOff(s.mode, st, 'DISCORD MUTE', 'DISCORD UNMUTE'),
  'discord.deafen': (s, st) => onOff(s.mode, st, 'DISCORD DEAFEN', 'DISCORD UNDEAFEN'),
  'discord.voice': () => 'LEAVE CALL',
  'soundboard.play': (s) => (s.file ? `PLAY ${base(s.file)}` : null),
  'soundboard.stop': () => 'STOP SOUNDS',

  'obs.scene': (s) => (s.scene ? `SCENE ${s.scene}` : null),
  'obs.stream': (s, st) => onOff(s.mode, st, 'START STREAM', 'STOP STREAM'),
  'obs.record': (s, st) => (s.mode === 'pause' ? 'PAUSE RECORDING' : onOff(s.mode, st, 'START RECORDING', 'STOP RECORDING')),
  'obs.mute': (s, st) => `${muted(st) ? 'UNMUTE' : 'MUTE'} ${s.input || 'SOURCE'}`,

  'core.folder': (s) => `CD ${pageName(s.page)}`,
  'core.page': (s) => `CD ${pageName(s.page)}`,
  'core.back': () => 'CD ..',
  'core.home': () => 'CD ~',
  'core.restart': () => 'RESTART PHOSPHOR',
  'core.open-url': (s) => (s.url ? `OPEN ${host(s.url)}` : null),
  'core.toast': (s) => (s.message ? `ECHO ${quoteShort(s.message)}` : null),
  'core.multi': (s) => `RUN ${(s.steps || []).length} STEPS`,
  'scenes.scene': (s) => `SCENE: ${(s.steps || []).length} STEPS`,
  'scenes.look': (s) => { const l = (S.deck.looks || []).flatMap((e) => (e.folder ? e.looks : [e])).find((x) => x.id === s.look); return l ? `LOOK ${l.name}` : null; },
  'displays.dim': (s) => { const n = Number(s.step ?? 10); return { up: `BRIGHTNESS +${n}%`, down: `BRIGHTNESS -${n}%`, set: `BRIGHTNESS ${s.level ?? 50}%` }[s.mode || 'up']; },
  'displays.hdr': (s, st) => (s.mode === 'on' ? 'HDR ON' : s.mode === 'off' ? 'HDR OFF' : st.active ? 'HDR OFF' : 'HDR ON'),
  'displays.arrange': (s, st) => (st.active && s.again !== 'stay' ? 'MONITORS BACK' : `MONITORS ${st.title || ''}`),
  'steam.game': (s) => (s.game ? `PLAY ${s.game}` : null),
  'steam.time': () => 'PLAYTIME: NEXT VIEW',
  'steam.dashboard': (s, st) => (s.on_press === 'launch' ? `PLAY ${st.game?.name || s.game || 'GAME'}` : null),
  'core.delay': (s) => `WAIT ${Number(s.ms ?? 0)}MS`,
  'web.request': (s) => (s.url ? `${s.method || 'POST'} ${host(s.url)}` : null),

  'widgets.counter': (s) => `COUNT ${signed(Number(s.step ?? 1))}`,
  'widgets.timer': (s, st) => (s.mode === 'reset' ? 'RESET TIMER' : st.sub === 'RUNNING' ? 'STOP TIMER' : 'START TIMER'),
  'timers.countdown': (s, st) => timerCmd(s, st, 'TIMER'),
  'timers.pomodoro': (s, st) => timerCmd(s, st, 'POMODORO'),
  'timers.timer': (s, st) => (st.alert ? 'STOP TIMER' : 'SET TIMER'),
  'timers.alarm': (s, st) => (st.alert ? 'STOP ALARM' : 'SET ALARM'),
  'alerts.status': () => 'DISMISS ALERTS',
  'alerts.dnd': (s, st) => (s.mode === 'on' || (s.mode !== 'off' && !st.active) ? 'DO NOT DISTURB ON' : 'DO NOT DISTURB OFF'),
  'media.lyrics': (s, st) => (s.on_press === 'none' ? null : s.on_press === 'play_pause' ? playPause(st) : 'LYRICS'),
  'notify.last': () => 'MARK READ',
  'weather.weather': (s) => (s.on_press === 'none' ? null : s.on_press === 'refresh' ? 'REFRESH WEATHER' : 'WEATHER: NEXT VIEW'),
  'ytmusic.like': (s, st) => (st.active ? 'REMOVE LIKE' : 'LIKE'),
  'ytmusic.dislike': (s, st) => (st.active ? 'REMOVE DISLIKE' : 'DISLIKE'),
  'ytmusic.shuffle': (s, st) => (st.active ? 'SHUFFLE OFF' : 'SHUFFLE ON'),
  'ytmusic.repeat': (s, st) => ({ OFF: 'REPEAT ALL', ALL: 'REPEAT ONE', ONE: 'REPEAT OFF' }[st.sub] || 'REPEAT'),
  'ytmusic.upnext': (s, st) => (st.title && st.title !== 'Up next' ? `SKIP TO ${st.title}` : 'NEXT TRACK'),
};

/** The action a press will run, like the server picks it (engine.rs pick_action). */
function picked(k, kind, st) {
  const sub = (v) => (v?.action ? v : null);
  if (kind === 'hold' || kind === 'double') return sub(k[kind]) || k;
  if (k.toggle && st.on && sub(k.toggle)) return k.toggle;
  return k;
}

/** A short command for a press on key k, or the key's title / action name when there's nothing better. */
export function describePress(k, kind = 'tap') {
  const st = S.states[k.id] || {};
  const p = picked(k, kind, st);
  let cmd = null;
  try { cmd = DESCRIBE[p.action]?.(p.settings || {}, st) ?? null; } catch { cmd = null; }
  const a = S.actionMap.get(p.action);
  return (cmd || k.title || st.title || a?.name || 'key').replace(/\s+/g, ' ').trim();
}
