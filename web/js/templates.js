// Ready-made layouts to start from (Settings → Tabs → New layout). Each is a bundle like a saved layout.
// Keys for plugins that are off show as "missing" until the plugin is on; any key can be changed afterwards.

const k = (action, x, y, w = 1, h = 1, settings = {}, title = '') => ({ id: `t${x}_${y}`, x, y, w, h, action, settings, title, icon: '', style: {} });
const one = (name, desc, cols, rows, keys, group = 'Everyday') => ({ group, desc, bundle: { phosphor: 'layout', version: 1, name, cols, rows, root: 'p', look: null,
  pages: { p: { id: 'p', name, parent: null, keys } } } });

const pad = (keys, x, y, w = 1, h = 1) => k('system.hotkey', x, y, w, h, { keys, hold: true });

export const TEMPLATES = [
  one('Music', 'Now playing, lyrics, volume and a visualizer', 8, 4, [
    k('media.now-playing', 0, 0, 2, 2), k('media.lyrics', 2, 0, 4, 2), k('ytmusic.volume', 6, 0, 1, 2), k('system.volume-fader', 7, 0, 1, 2),
    k('media.previous', 0, 2), k('media.play-pause', 1, 2), k('media.next', 2, 2), k('media.seek', 3, 2, 1, 1, { seconds: -10 }), k('media.seek', 4, 2, 1, 1, { seconds: 10 }),
    k('ytmusic.like', 5, 2), k('ytmusic.shuffle', 6, 2), k('ytmusic.repeat', 7, 2),
    k('visualizer.spectrum', 0, 3, 8, 1),
  ]),
  one('Streaming', 'Go live, OBS scenes, Twitch and chat', 8, 4, [
    k('golive.start', 0, 0), k('golive.end', 1, 0), k('obs.stream', 2, 0), k('obs.record', 3, 0), k('obs.health', 4, 0), k('twitch.stream', 5, 0), k('twitch.marker', 6, 0), k('twitch.clip', 7, 0),
    k('obs.scene', 0, 1, 1, 1, {}, 'MAIN'), k('obs.scene', 1, 1, 1, 1, {}, 'CHAT'), k('obs.scene', 2, 1, 1, 1, {}, 'BRB'), k('obs.scene', 3, 1, 1, 1, {}, 'ENDING'),
    k('system.mic-mute', 4, 1), k('obs.mute', 5, 1), k('twitch.ads', 6, 1), k('twitch.chatmode', 7, 1),
    k('twitch.followers', 0, 2), k('twitch.subs', 1, 2), k('twitch.events', 2, 2), k('twitch.hype', 3, 2), k('chatterino.mentions', 4, 2), k('chatterino.activity', 5, 2), k('chatterino.last', 6, 2, 2, 1),
    k('twitch.title', 0, 3), k('twitch.announce', 1, 3), k('twitch.shoutout', 2, 3), k('twitch.raid', 3, 3), k('twitch.commercial', 4, 3), k('alerts.recent', 5, 3), k('widgets.timer', 6, 3), k('widgets.clock', 7, 3),
  ], 'Streaming'),
  one('Gaming', 'Game dashboard, voice chat, PC stats and music', 8, 4, [
    k('steam.dashboard', 0, 0, 3, 2), k('discord.voice', 3, 0), k('discord.mute', 4, 0), k('discord.deafen', 5, 0), k('widgets.clock', 6, 0), k('displays.hdr', 7, 0),
    k('system.mic-mute', 3, 1), k('widgets.stat', 4, 1, 1, 1, { stat: 'cpu' }), k('widgets.stat', 5, 1, 1, 1, { stat: 'gpu' }), k('widgets.stat', 6, 1, 1, 1, { stat: 'gpu_temp' }), k('widgets.stat', 7, 1, 1, 1, { stat: 'memory' }),
    k('system.volume-fader', 0, 2, 1, 2), k('system.app-volume', 1, 2, 1, 2, { app: 'discord' }, 'VOICE'), k('media.now-playing', 2, 2, 2, 2),
    k('media.previous', 4, 2), k('media.play-pause', 5, 2), k('media.next', 6, 2), k('steam.time', 7, 2),
    k('displays.dim', 4, 3, 1, 1, { mode: 'down' }), k('displays.dim', 5, 3, 1, 1, { mode: 'up' }), k('widgets.timer', 6, 3), k('widgets.stat', 7, 3, 1, 1, { stat: 'net_down' }),
  ], 'Gaming & voice'),
  one('Desk', 'Clock, weather, calendar, to-dos, focus timer and phone', 8, 4, [
    k('widgets.clock', 0, 0, 2, 1, { format: 'both' }), k('weather.weather', 2, 0, 2, 1), k('calendar.agenda', 4, 0, 2, 2), k('todo.checklist', 6, 0, 2, 2),
    k('timers.pomodoro', 0, 1), k('timers.countdown', 1, 1, 1, 1, { minutes: 5 }), k('calendar.next', 2, 1), k('notify.last', 3, 1),
    k('news.latest', 0, 2, 3, 1), k('kdeconnect.phone', 3, 2), k('kdeconnect.clipboard', 4, 2), k('kdeconnect.ring', 5, 2), k('todo.habit', 6, 2), k('todo.counter', 7, 2),
    k('media.previous', 0, 3), k('media.play-pause', 1, 3), k('media.next', 2, 3), k('system.volume', 3, 3, 1, 1, { mode: 'down' }), k('system.volume', 4, 3, 1, 1, { mode: 'up' }),
    k('system.volume', 5, 3, 1, 1, { mode: 'mute' }), k('system.mic-mute', 6, 3), k('alerts.status', 7, 3),
  ]),
  one('System', 'Every computer stat, screens and sound', 8, 4, [
    ...['cpu', 'temp', 'memory', 'gpu', 'gpu_temp', 'gpu_memory', 'gpu_power', 'net_down'].map((stat, x) => k('widgets.stat', x, 0, 1, 1, { stat })),
    ...['net_up', 'disk', 'disk_free', 'uptime'].map((stat, x) => k('widgets.stat', x, 1, 1, 1, { stat })),
    k('displays.brightness', 4, 1, 1, 2), k('system.volume-fader', 5, 1, 1, 2), k('displays.hdr', 6, 1), k('displays.arrange', 7, 1),
    k('widgets.clock', 0, 2, 1, 1, { format: 'date' }), k('calendar.next', 1, 2), k('kdeconnect.phone', 2, 2), k('alerts.recent', 3, 2), k('widgets.clock', 6, 2, 1, 1, { seconds: true }), k('alerts.status', 7, 2),
    k('visualizer.spectrum', 0, 3, 8, 1),
  ]),
  one('Voice & sounds', 'Discord call controls and a 12-sound soundboard', 8, 4, [
    k('discord.voice', 0, 0), k('discord.mute', 1, 0), k('discord.deafen', 2, 0), k('discord.vesktop', 3, 0, 1, 1, { shortcut: 'toggleCamera' }),
    k('discord.vesktop', 4, 0, 1, 1, { shortcut: 'disconnectFromVoiceChannel' }, 'HANG UP'), k('system.mic-mute', 5, 0),
    k('system.app-volume', 6, 0, 1, 2, { app: 'discord' }, 'VOICE'), k('system.volume-fader', 7, 0, 1, 2),
    ...Array.from({ length: 12 }, (_, i) => k('soundboard.play', i % 6, 1 + Math.floor(i / 6), 1, 1, {}, `SOUND ${i + 1}`)),
    k('soundboard.stop', 6, 2), k('alerts.recent', 7, 2),
    k('media.previous', 0, 3), k('media.play-pause', 1, 3), k('media.next', 2, 3), k('system.volume', 3, 3, 1, 1, { mode: 'down' }), k('system.volume', 4, 3, 1, 1, { mode: 'up' }),
    k('system.volume', 5, 3, 1, 1, { mode: 'mute' }), k('widgets.clock', 6, 3), k('widgets.timer', 7, 3),
  ], 'Gaming & voice'),

  // ── more everyday ──
  one('Mixer', 'A fader for every app, with mute keys under them', 8, 3, [
    k('system.volume-fader', 0, 0, 1, 2, {}, 'MASTER'),
    ...[['firefox', 'BROWSER'], ['spotify', 'MUSIC'], ['discord', 'VOICE'], ['steam', 'GAMES'], ['obs', 'OBS']].map(([app, t], i) => k('system.app-volume', 1 + i, 0, 1, 2, { app }, t)),
    k('ytmusic.volume', 6, 0, 1, 2), k('displays.brightness', 7, 0, 1, 2),
    k('system.volume', 0, 2, 1, 1, { mode: 'mute' }),
    ...[['firefox', 'BROWSER'], ['spotify', 'MUSIC'], ['discord', 'VOICE'], ['steam', 'GAMES'], ['obs', 'OBS']].map(([app, t], i) => k('system.app-mute', 1 + i, 2, 1, 1, { app }, t)),
    k('system.mic-mute', 6, 2), k('media.play-pause', 7, 2),
  ]),
  one('Focus', 'Pomodoro, to-dos and habits on a small deck', 5, 3, [
    k('timers.pomodoro', 0, 0), k('timers.countdown', 1, 0, 1, 1, { minutes: 25 }, 'DEEP WORK'), k('todo.checklist', 2, 0, 2, 2), k('widgets.clock', 4, 0),
    k('todo.habit', 0, 1, 1, 1, { name: 'Stretch' }), k('todo.counter', 1, 1, 1, 1, { name: 'Water', goal: 8, unit: 'glasses' }), k('calendar.next', 4, 1),
    k('notify.last', 0, 2), k('system.mic-mute', 1, 2), k('media.play-pause', 2, 2), k('media.next', 3, 2), k('system.volume', 4, 2, 1, 1, { mode: 'mute' }),
  ]),
  one('Numpad', 'A numpad, with Ctrl, Shift, Alt and Super beside it to hold or tap', 5, 5, [
    ...['ctrl', 'shift', 'alt', 'super'].map((mod, y) => k('system.modifier', 0, y, 1, 1, { mod })), pad('esc', 0, 4),
    pad('numlock', 1, 0), pad('kpdivide', 2, 0), pad('kpmultiply', 3, 0), pad('kpminus', 4, 0),
    ...['kp7', 'kp8', 'kp9', 'kp4', 'kp5', 'kp6', 'kp1', 'kp2', 'kp3'].map((n, i) => pad(n, 1 + (i % 3), 1 + Math.floor(i / 3))),
    pad('kpplus', 4, 1, 1, 2), pad('kpenter', 4, 3, 1, 2), pad('kp0', 1, 4, 2, 1), pad('kpdot', 3, 4),
  ]),
  one('News & weather', 'Headlines, the forecast and your day', 5, 3, [
    k('weather.weather', 0, 0, 2, 1, { show: 'details' }), k('widgets.clock', 2, 0, 1, 1, { format: 'both' }), k('calendar.next', 3, 0), k('notify.last', 4, 0),
    k('news.headlines', 0, 1, 2, 2), k('weather.weather', 2, 1, 2, 1, { show: 'days', show_place: false }), k('alerts.recent', 4, 1),
    k('news.latest', 2, 2, 3, 1),
  ]),
  one('Phone', 'Your phone through KDE Connect', 5, 3, [
    k('kdeconnect.phone', 0, 0), k('kdeconnect.notifications', 1, 0, 2, 2), k('kdeconnect.ring', 3, 0), k('kdeconnect.ping', 4, 0),
    k('kdeconnect.clipboard', 0, 1), k('kdeconnect.share', 3, 1), k('kdeconnect.notifications', 4, 1, 1, 1, { show: 'count' }),
    k('media.previous', 0, 2), k('media.play-pause', 1, 2), k('media.next', 2, 2), k('widgets.clock', 3, 2), k('weather.weather', 4, 2),
  ]),
  one('Media mini', 'Just what’s playing, for a phone or a 3×2 deck', 3, 2, [
    k('media.now-playing', 0, 0, 2, 2), k('media.play-pause', 2, 0), k('media.next', 2, 1),
  ]),

  // ── more streaming ──
  one('OBS', 'Eight scenes, mutes, stream and record, health', 8, 4, [
    ...['STARTING', 'MAIN', 'GAME', 'CHAT', 'CAM', 'BRB', 'ENDING', 'OFFLINE'].map((t, x) => k('obs.scene', x, 0, 1, 1, {}, t)),
    ...['MIC', 'DESKTOP', 'GAME AUDIO', 'MUSIC', 'CAMERA', 'ALERTS'].map((t, x) => k('obs.mute', x, 1, 1, 1, {}, t)), k('system.mic-mute', 6, 1), k('system.app-volume', 7, 1, 1, 2, { app: 'obs' }, 'OBS'),
    k('obs.stream', 0, 2), k('obs.record', 1, 2), k('obs.record', 2, 2, 1, 1, { mode: 'pause' }, 'PAUSE REC'), k('twitch.marker', 3, 2), k('twitch.clip', 4, 2), k('widgets.timer', 5, 2), k('widgets.clock', 6, 2),
    ...['bitrate', 'dropped', 'cpu', 'fps'].map((show, x) => k('obs.health', x, 3, 1, 1, { show })), k('twitch.stream', 4, 3, 1, 1, { show: 'viewers' }), k('twitch.stream', 5, 3, 1, 1, { show: 'uptime' }),
    k('alerts.recent', 6, 3), k('alerts.status', 7, 3),
  ], 'Streaming'),
  one('Twitch mod', 'Chat modes, ads, polls, predictions and raids', 8, 3, [
    ...['slow', 'follower', 'subscriber', 'emote', 'unique_chat'].map((mode, x) => k('twitch.chatmode', x, 0, 1, 1, { mode })), k('twitch.ads', 5, 0), k('twitch.commercial', 6, 0), k('twitch.hype', 7, 0),
    k('twitch.poll', 0, 1, 2, 2), k('twitch.prediction', 2, 1, 2, 2), k('twitch.shoutout', 4, 1), k('twitch.raid', 5, 1), k('twitch.announce', 6, 1), k('twitch.chat', 7, 1),
    k('twitch.queue', 4, 2), k('twitch.queue', 5, 2, 1, 1, { do: 'refund' }), k('chatterino.mentions', 6, 2), k('chatterino.activity', 7, 2),
  ], 'Streaming'),
  one('Stream lite', 'Go live and the basics on a small deck', 5, 3, [
    k('golive.start', 0, 0), k('golive.end', 1, 0), k('twitch.stream', 2, 0, 1, 1, { show: 'viewers' }), k('twitch.stream', 3, 0, 1, 1, { show: 'uptime' }), k('obs.health', 4, 0),
    k('obs.scene', 0, 1, 1, 1, {}, 'MAIN'), k('obs.scene', 1, 1, 1, 1, {}, 'BRB'), k('system.mic-mute', 2, 1), k('twitch.marker', 3, 1), k('twitch.clip', 4, 1),
    k('chatterino.mentions', 0, 2), k('twitch.events', 1, 2), k('chatterino.last', 2, 2, 2, 1), k('alerts.recent', 4, 2),
  ], 'Streaming'),
  one('VTuber', 'VTube Studio hotkeys and expressions', 5, 3, [
    k('vtubestudio.status', 0, 0), ...['WAVE', 'HEART', 'SPIN', 'SHY'].map((t, i) => k('vtubestudio.hotkey', 1 + i, 0, 1, 1, {}, t)),
    ...['HAPPY', 'ANGRY', 'SAD', 'SURPRISED', 'BLUSH'].map((t, x) => k('vtubestudio.expression', x, 1, 1, 1, {}, t)),
    k('vtubestudio.model', 0, 2), k('obs.scene', 1, 2, 1, 1, {}, 'MODEL'), k('obs.scene', 2, 2, 1, 1, {}, 'BRB'), k('system.mic-mute', 3, 2), k('alerts.recent', 4, 2),
  ], 'Streaming'),

  // ── more gaming & voice ──
  one('Headset', 'SteelSeries Arctis: ChatMix, channels, mic and noise control', 5, 3, [
    k('arctis.chatmix', 0, 0, 2, 1), k('arctis.status', 2, 0), k('arctis.status', 3, 0, 1, 1, { show: 'spare' }), k('arctis.noise', 4, 0),
    k('arctis.volume', 0, 1, 1, 2, { channel: 'game' }), k('arctis.volume', 1, 1, 1, 2, { channel: 'chat' }), k('arctis.level', 2, 1, 1, 2, { setting: 'mic_volume' }),
    k('arctis.channel', 3, 1, 1, 1, { channel: 'chat', mode: 'mute' }), k('arctis.status', 4, 1, 1, 1, { show: 'mic' }),
    k('system.mic-mute', 3, 2), k('discord.deafen', 4, 2),
  ], 'Gaming & voice'),
];

export const TEMPLATE_GROUPS = ['Everyday', 'Streaming', 'Gaming & voice'];
