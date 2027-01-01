# Actions

Everything the plugins that come with Phosphor can put on a key. Turn plugins on and off in **Settings → Plugins**, or [write your own](PLUGINS.md).

**Base:** [Navigation & Flow](#navigation--flow) · [System](#system) · [Media](#media) · [Widgets](#widgets) · [Audio Visualizer](#audio-visualizer)

**Every day:** [Scenes](#scenes) · [Timers](#timers) · [To-do & Habits](#to-do--habits) · [Calendar](#calendar) · [Weather](#weather) · [News & RSS](#news--rss) · [Notifications](#notifications) · [System Alerts](#system-alerts)

**Streaming and chat:** [Discord](#discord) · [OBS Studio](#obs-studio) · [Twitch](#twitch) · [Stream Starter](#stream-starter) · [Chatterino](#chatterino) · [VTube Studio](#vtube-studio)

**Sound and devices:** [YouTube Music](#youtube-music) · [Soundboard](#soundboard) · [Arctis Sound Manager](#arctis-sound-manager) · [Govee Lights](#govee-lights) · [Monitors](#monitors) · [KDE Connect](#kde-connect)

**More:** [Steam](#steam) · [Auto Layouts](#auto-layouts) · [Web Requests](#web-requests)

# Base

## Navigation & Flow

- **Folder**, **Switch Page**, **Back**, **Home Page:** get around the deck.
- **Multi Action:** runs several actions in order. **Delay** waits between them.
- **Website:** opens a link. **Message:** shows a text on the deck.
- **Reload Page:** loads the deck page again with fresh files, on this device or every device. Handy for a home-screen app, which has no reload button. It works even while Phosphor is down, after pressing Hide on the disconnected screen.
- **Restart Phosphor.**

## System

- **Open App / Command**, **Open File / Folder**.
- **Hotkey** and **Text:** press a key combination, or type a text. A Hotkey without a title shows its keys. With **Stay down while held** it's down for as long as your finger is, so it repeats and works for push to talk.
- **Modifier Key:** Ctrl, Shift, Alt or Super for the Hotkeys beside it. Hold it while you tap others, or tap it and it goes with the next one. It can also stay on until tapped again. While held or on, it works with your real keyboard and mouse too. The **Numpad** template has a set.
- **Volume** (up, down, mute, set) and **Volume Fader**.
- **App Volume:** a fader for one app, like a mixer channel. **App Mute** goes with it.
- **Mic Mute.**

## Media

Works with any player that supports MPRIS, browsers included.

- **Now Playing:** cover, title, artist and progress. Layouts: cover, card, stack, text, art, terminal, hi-fi, ticker, vinyl, cassette, Polaroid, CD and radio tuner. Each key has its own progress bar place, scroll speed and scroll style.
- **Play / Pause**, **Next Track**, **Previous Track**, **Stop**, **Seek**.
- **Song Position:** a fader or dial that jumps through the song when you let go.
- **Lyrics:** the words scroll in time with the song; press for full screen. Text size, alignment and timing are set per key. Small buttons in the corners turn the words off and on (per device) and move them earlier or later for the current song. When a song has no words, the key can show a small dancer (blob, robot or ghost) or a picture or GIF of yours.

Good to know:

- Lyrics come from LRCLIB, which gets only the title and artist. If it has no words for that artist, the title alone is tried. Covers are looked up online only when the player has none.
- **Twitch streams** in a browser show the title, the streamer and their picture, the category, a LIVE badge, viewers and time live. This asks Twitch's public web API, without signing in; only the channel name is sent. Turn it off under **Twitch stream details** in the plugin's settings.
- **Live radio** (a station in a browser, a radio app, or a stream address in VLC or mpv) shows LIVE and how long the song has been on. Stations that run on AzuraCast also give the song's length, its start and, if they have them, their own timed lyrics; a button on the Lyrics key changes between those and LRCLIB's. The station is found by name in the public directory radio-browser.info, which gets only that name. Turn it off under **Radio station details**.
- **Radio delay:** you hear a stream some seconds late, so the words can run early. Set **Radio delay** in the plugin's settings, or turn on **Find the radio delay by itself** (off by default): it compares the player's sound with the station's public stream for a few seconds after you tune in. It listens to that player only, and keeps and sends nothing. Needs `ffmpeg`, `pactl` and `parec`.
- **Priority** decides what the media keys show and control when several things play at once. In the plugin's settings, give each kind of source a level from 1 (goes first) to 5: music apps, music in a browser, radio, Twitch and live streams, videos and everything else, calls and recording. On the same level, whatever started last wins. When it pauses, the next one that still plays shows. A key with its own **Player** set only looks at that player.
- **Hide** keeps things off the media keys: by title or artist, address, app, length (shorter, longer, or none), or having no cover or artist, for any source or one kind. What's hidden isn't controlled either, also by a key set to that player. The settings list what's open now, what kind it counts as and whether it's hidden.
- When a browser shows up twice for one song, the entry with the artist and cover is used.

## Widgets

- **Clock.**
- **System Monitor:** CPU load and temperature, memory, graphics card (load, temperature, memory, power), network speed, uptime, and storage used or free on any drive or network folder. Graphics cards: AMD, or NVIDIA with `nvidia-smi`. A drive that isn't there shows NOT CONNECTED. With **Hold for full fan speed** on, a long press on a CPU or graphics card temperature key runs those fans at full speed for a set time, or until you hold it again; see [Fans](SETUP.md#fans).
- **Counter** and **Stopwatch**.

## Audio Visualizer

- **Visualizer:** a live spectrum of what's playing, as bars, mirror, LED, ASCII blocks, dot matrix, hollow bars, a glowing line, mountains, a circle, VU meters or an oscilloscope. Each key can show both channels mixed, left, right, or stereo.

The plugin also gives looks their music effects, such as the pulse and the light strips.

# Extras: every day

## Scenes

- **Scene:** sets up everything with one key: layout, look, volume, headset levels, monitor arrangement, HDR and brightness. **Capture current setup** in the key's settings fills it in from how things are now. Each part becomes a step you can change, remove or add to, such as opening an app. If a step fails the rest still run, and the key says which one it was. The microphone is never ticked by itself.
- **Switch Look:** changes to a saved look. If the look on screen isn't saved, it's kept as “Unsaved changes”.

## Timers

- **Countdown Timer** and **Pomodoro:** the key empties as time runs out, then an alert, or just the key, says so.
- **Timer:** tap the key to pick how long, right on the deck: hold + or − to run on, or tap 1m to 1h. While it runs, tap it again to pause it, add or take off minutes, or cancel.
- **Alarm:** tap the key to set the time, once or on chosen days of the week. It goes by the host computer's clock.

Keys with the same timer name share one timer: start it on one, reset it or add a minute on another. Timers keep going while Phosphor restarts.

**Timer** and **Alarm** ring on the decks until you press the key, dismiss the alert or ask for more minutes, for 10 minutes at most. The key's settings have the alert's look, the sound (the built-in alarm, [one of yours](GUIDE.md#alerts) or none), its volume and a preview. The host computer has to be on and awake. If it wasn't, and is more than 10 minutes late, the key says MISSED, or waits for the next day an alarm repeats.

## To-do & Habits

- **Checklist:** press to tick items off or add new ones. It can start fresh every day or week.
- **Counter:** counts up to a goal, such as glasses of water, with an alert when you reach it. Another key with the same name can take away.
- **Habit:** press once a day. Shows your streak and the last seven days, with an optional reminder if it isn't done by a set time.

Lists are kept on the host computer. Keys with the same name share one.

## Calendar

- **Next Event:** when and what, lit just before. Press to join its Meet, Zoom, Teams or Discord link.
- **Agenda** (2×2): the rest of today, or the next days, with what's on now highlighted.

Reads iCal (.ics) links or files: Google, Outlook, Proton, Nextcloud, or your Twitch schedule. Optional reminders before events have a Join button.

## Weather

- **Weather:** now, details (feels like, humidity, wind, rain, sunrise and sunset), the next hours, the next days, or a dashboard on 2×2 keys. **Auto** picks one to fit the key. Press to switch views or refresh.

Forecasts come from Open-Meteo, with no account. Set one location for all keys in **Settings → Plugins → Weather**, or one per key. Type a city for suggestions (`Springfield, Illinois`), or use `lat, lon`. The city name can be hidden on each key and on the status line.

## News & RSS

- **Headlines:** the newest from one or more RSS or Atom feeds, only or without headlines that have certain words. Press to see them all and open one, on the host computer or the device in your hand. New ones can raise an alert with a Read button.
- **Latest Headline:** the newest one; press to open it.

Works with news sites, blogs, YouTube channels and subreddits.

## Notifications

- **Last Notification:** the newest desktop notification, with a count of new ones. Press to mark them read.

Phosphor listens for notifications only once you use this, and saves nothing. The message text is hidden unless you turn it on. Notifications clear after a time you choose (1 minute unless changed). Linux only.

## System Alerts

Warns you over the deck when the CPU or graphics card is too hot, the CPU stays overloaded, memory or the disk is nearly full, or a phone paired in KDE Connect is low. The CPU and the graphics card each have two temperature warnings, a heads-up and a serious one that takes its place, each with its own limit, look, text and sound. Set the limits (0 is off) and the look in **Settings → Plugins → System Alerts**. A warning you dismiss is gone from every device, and stays quiet until the problem goes away and comes back. Linux only.

- **Alert Status:** whether all is well.
- **Recent Alerts:** counts new alerts of every kind. Press for the last 30, and tap one to show it again.
- **Do Not Disturb:** keeps Discord and Twitch alerts off every deck while it's on, sounds included. Choose what each key hides: direct messages, mentions, messages in chosen servers, channels going live, follows and other events, or other desktop notifications on the status line. The key counts what it held back, which is in Recent Alerts once you turn it off. Timers, alarms and system warnings still show.

How alerts look and where they show: [Alerts](GUIDE.md#alerts) in the guide.

# Extras: streaming and chat

## Discord

Works with the Discord app or Vesktop. [Set it up](SETUP.md#discord).

- **Discord Mute** and **Discord Deafen:** red while on, with a green light while you speak.
- **Discord Call:** the voice channel you're in and how many are talking. Press to leave.
- **Vesktop Shortcut:** camera, streamer mode, push-to-talk, back and forward.

**Message alerts** in the plugin's settings can raise one for direct messages, mentions of you, and every message in the servers you tick. Each has its own look and sound, and everything else is ignored. The message text is hidden unless you turn it on. They're quiet while your Discord status is Do Not Disturb, and for chats and channels you've muted.

## OBS Studio

Uses obs-websocket v5 (in OBS: **Tools → WebSocket Server Settings**).

- **Scene**, **Stream**, **Record**, **Mute Source**.
- **Stream Health:** bitrate with a graph, dropped frames over the last 30 seconds, CPU or frame rate; press to switch. Its light turns amber when something is worth a look (1% of frames dropped or skipped, a congested connection, OBS using over 90% CPU). The key goes red when the stream is in trouble (5% or more, reconnecting, or no data going out). Off air it shows CPU and frame rate.

## Twitch

Signs in with a Twitch app of your own. [Set it up](SETUP.md#twitch).

Your channel:

- **My Stream** (viewers, time live or title), **Followers**, **Subscribers** (with sub points).
- **Latest Event:** follows, subs, gifts, cheers and raids. Press for older ones.
- **Ad Break** (time to the next ad, snoozes) and **Chat Mode** (slow, followers-only, sub-only, emote-only).
- **Stream Marker**, **Clip**, **Stream Info** (title and category), **Run Ad**, **Chat Message**, **Announcement**, **Shoutout**, **Raid** (press twice).

With your viewers:

- **Poll** (2×2): live votes and time left. Press twice to start it, or to end it early.
- **Prediction:** points on each outcome. Press twice to start and twice to lock, then press to pick the winner, or cancel and refund.
- **Hype Train:** level, progress to the next and time left.
- **Channel Reward:** a channel points reward set up on the key. Phosphor makes it on Twitch and keeps it matching; press to pause it or turn it off.
- **Reward Queue:** redemptions waiting. Press to mark the oldest done, or refund it.

These need a few more Twitch permissions, which **Settings → Plugins → Twitch** asks for once. Twitch only lets an app change rewards it made, and has no public way to vote in other channels' polls.

Other channels:

- **Twitch Channel:** whether a channel is live, its viewers, category and picture. It can raise an alert when the channel goes live, with a sound of yours.
- **Followed Live:** who you follow is live. Press to step through them, or have it open the one shown.

**Alerts for events** in the plugin's settings can raise one for follows, subs, gifted subs, cheers, raids, redemptions, hype trains, poll and prediction results, or an ad break starting. Each kind has its own look, sound and smallest amount, with a preview. Go-live alerts come up whichever page the deck shows, also for a stream that started up to 10 minutes before Phosphor did. While Twitch is signed out, an alert says they're paused.

## Stream Starter

Uses the OBS and Twitch plugins.

- **Start Stream** (press twice): sets the title and category and the opening scene, counts down on the key, starts OBS streaming (and recording), and waits until Twitch shows you live. Then it can add a stream marker, post in chat, and post to Discord through a webhook. `{title}`, `{category}` and `{link}` are filled in.
- **End Stream:** a goodbye in chat, a raid, a countdown, then OBS stops.

Press during a countdown to stop it.

## Chatterino

Uses a small Lua plugin inside Chatterino. [Set it up](SETUP.md#chatterino).

- **Chat Activity:** messages a minute, and who spoke last.
- **Last Message.**
- **Mentions:** messages that say your name, or those plus everything Chatterino highlights. Press to clear.
- **Channel Live.**
- **Chat Command:** sends a message or `/command` in a channel, or in whichever one is selected.
- **Chatterino:** whether it's connected. Starts Chatterino when it isn't running.

## VTube Studio

Turn on **Start API** in VTube Studio's settings. It asks once whether to allow Phosphor.

- **VTS Hotkey:** any hotkey of the loaded model.
- **VTS Expression:** on, off or toggle; lit while on.
- **VTS Model:** switches models. **VTS Status:** whether it's connected.

# Extras: sound and devices

## YouTube Music

Needs a userscript in your browser. [Set it up](SETUP.md#youtube-music). The [Media](#media) keys work with YouTube Music without it.

- **Like**, **Dislike**, **Shuffle**, **Repeat** (off, all or one): lit to match the player.
- **YT Music Volume:** a fader.
- **Up Next:** the next song. Press to skip to it.

## Soundboard

Plays into a virtual microphone. [Set it up](SETUP.md#soundboard).

- **Play Sound:** a sound from your sounds folder, or one you uploaded. Lit, with the time left, while it plays.
- **Stop Sounds.**

## Arctis Sound Manager

For SteelSeries Arctis headsets with the [Arctis Sound Manager](https://github.com/loteran/Arctis-Sound-Manager) app (Linux). What's available depends on the headset.

- **Channel Fader** and **Channel Volume** (mute, step or set): Game, Chat, Media, Aux or the whole headset.
- **ChatMix:** the same balance as the headset's dial.
- **App to Channel:** moves an app between channels.
- **Headset Status:** battery, spare battery, mic, volume dial.
- **Noise Control:** noise cancelling, transparent or off.
- **Headset Level** (sidetone, mic volume, transparency…) and **Headset Setting** (mic noise reduction, volume limiter…).

It can raise an alert when the headset's battery is low.

## Govee Lights

Over your home network, with no account. [Set it up](SETUP.md#govee-lights).

- **Light Power**, and **Light Brightness**, a fader that turns the lights off at the bottom.
- **Light Colour:** a colour, or white from 2000K to 9000K. Lit while the light shows it.
- **Gradient:** colours along the light, still or flowing: sunset, ocean, aurora, fire, candy, rainbow, the deck's colour or three of your own.
- **Cover Colours:** the colours of the cover playing now, changing with each song.
- **Music Mirror:** shows what the host computer plays on the light, as it plays. It doesn't guess the beat or tempo, so it follows any music straight away.

Music Mirror's styles:

| | |
|---|---|
| Spectrum | bass at the bottom, treble at the top |
| Center | the spectrum, out from the middle |
| Meter | fills up with the loudness |
| Center Meter | the same, out from the middle both ways |
| Center Layers | three meters inside each other: bass, mids and treble |
| Glow | the whole light, coloured by bass or treble |
| Bass | the whole light pulses with the bass |

It can use the gradient themes, the cover's colours or one colour. **Base colour** keeps the light on steadily underneath so it flashes less, **Auto level** gives quiet and loud songs the whole range, and **Harder to max out** makes it take a louder sound to fill the light.

Effect keys are lit while they run. Pressed again, they put the light back how it was, or leave it. What's running carries on after a restart and with no deck open.

## Monitors

KDE Plasma only. Brightness needs Plasma 6.2 or newer.

- **Brightness Fader** and **Brightness:** one monitor or all.
- **HDR** on or off.
- **Monitor Arrangement:** saves how your monitors are set up (which are on, position, resolution, refresh rate, scale, rotation, main monitor, HDR) and switches to it. Press again to go back. It won't apply one that leaves every monitor off, and can't save mirrored monitors.

## KDE Connect

For your paired phone. Phosphor never starts KDE Connect itself.

- **Phone Status:** battery and mobile signal; dim when out of reach.
- **Find My Phone:** rings it, even on silent. **Ping Phone.**
- **Send Clipboard**, and **Send to Phone:** a link opens on the phone, text goes to its clipboard.
- **Phone Notifications:** press to read them, reply or dismiss them. The key can show just the apps, or just a count.

It can raise alerts for incoming and missed calls, and when the phone is fully charged. Low battery is in [System Alerts](#system-alerts).

# Extras: more

## Steam

Read from Steam's files on the host computer, without an account, so sessions and days only cover the host computer. The total is Steam's own.

- **Game Dashboard** (best at 3×2): the game you're playing or played last, with time for this session, today, the last 7 days and in total.
- **Playtime:** one of those as a number, for the current game, one game or all games.
- **Steam Game:** its cover. Press to start it.

Restarting a game within 5 minutes carries on the same session, and a day can start later than midnight. Steam's store is asked for the names of games that aren't installed; you can turn that off.

## Auto Layouts

Switches the deck's layout to match the app in front, and back again. It adds no keys: make rules (an app's name or words from its window title, and a layout) in **Settings → Plugins → Auto Layouts**. A device can opt out in **Settings → Device**.

KDE Plasma only. Phosphor loads a small KWin script that reports the active window, and removes it when it stops. Window names stay on the host computer.

## Web Requests

- **Webhook:** calls a web address. On a fader, `{{value}}` is where it is.
