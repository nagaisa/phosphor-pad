# Phosphor guide

Every feature in detail. New to Phosphor? Start with the [README](../README.md).

- [Using the deck](#using-the-deck)
- [Look](#look)
- [Alerts](#alerts)
- [Running it](#running-it)

See also: [every action](ACTIONS.md) · [setting up apps and devices](SETUP.md) · [what works on which system](SYSTEMS.md)

## Using the deck

- **Welcome guide:** opens the first time a new deck is used, and again from **Settings → About**. Everything you choose in it applies right away and can be changed later. If you reload or lose the page halfway, the same device carries on where it was; other devices go straight to the deck. Skipping or closing it ends it for every device.
- **Deck:**
  - Tap keys.
  - Use the top bar to switch layouts (or `F1`–`F9` / `←` `→`), and `Esc` to go back. When the tabs don't all fit, swipe the strip or turn the mouse wheel over it; it stays where you left it. On a folder's page, a button at the right of the bar goes back up. The button at the left (or `M`) lists every page. `D` shows the debug overlay, `P` the profiler.
  - Faders: drag, or scroll over them with a mouse wheel.
  - **Dials:** any fader can be a round dial instead (the key's settings → **Appearance → Control → Dial**). Drag around it to turn it; touching it doesn't make it jump. Fits a single key.
  - Keys can also have a **long press** (hold for half a second; a bar fills along the bottom) and a **double tap** action, and can be **toggles** that switch on and off with each tap.
- **Edit** (`E`):
  - Drag actions from the library onto the grid, drag keys to move or swap them, and drag a corner to resize. On a touch screen (an iPad, say) the action list scrolls with a normal swipe; pick an action up by holding it a moment or sliding it sideways, or select a key and tap an action.
  - **Reset to defaults:** at the bottom of a key's settings (and of a long-press, double-tap, turn-off or scene step action's), puts every option (choices, sliders, switches, colours) back as on a new key, in one step Ctrl+Z undoes. Names, text, commands, pictures, sounds, pages and scene steps stay. It's greyed out when nothing differs.
  - Half keys: in the inspector set **Height → Top half / Bottom half** so two keys share one cell, such as CPU on top and RAM below. Half keys can be made wider, but not taller.
  - Click a key for its settings, title, icon and colours.
  - **Icon packs:** in the icon picker (Choose → Icon packs), import Stream Deck icon packs (`.streamDeckIconPack`), any `.zip` of images, a bunch of loose images, or a link to a pack. You can also drop files on the picker. Search covers icon names, tags (a zip's folder names become tags) and pack names. Packs are kept in `data/iconpacks/`.
  - Folders make sub-pages.
  - **Press** (in the key's settings): make the key a toggle (its own title, icon and colours while on, and optionally a different action to turn it off), and add long-press and double-tap actions. Keys with these show small marks in the editor (⇄ toggle, ⏱ long press, 2× double tap). Toggles remember whether they're on across restarts. Keys with a double-tap action wait a moment after a single tap to tell the two apart, so only add one where it's needed.
  - **Layout size:** each layout has its own grid (Mini 3×2 up to 16×12). Its sub-pages use the same size, and "Use … for all layouts" makes them match.
- **Settings → Look:** everything about how the deck looks. See [Look](#look).
- **Settings → Tabs:** layouts as tabs on the deck, sorted into folders.
  - **New layout** starts blank, from a template (Everyday: Music, Desk, System, Mixer, Focus, News & weather, Phone, Media mini; Streaming: Streaming, OBS, Twitch mod, Stream lite, VTuber; Gaming & voice: Gaming, Voice & sounds, Headset; keys for plugins that are off say so and wait until the plugin is on), from one of your saved layouts, or from a layout file.
  - **⋯ → Save to your layouts** keeps a copy of a whole layout (its keys, folder pages, grid size and the look it wears) in a library on the host computer (`data/layouts.json`), to add again on any device. The same name replaces the older copy. **⋯ → Save to a file** downloads it as a `.phosphor-layout.json` to share or open on another deck; its look comes with it as a saved look.
- **Settings → Plugins:** enable, configure, install (.zip or a link), check for updates.
- **Settings → Sounds:** the sounds you uploaded. See [Alerts](#alerts).
- **Settings → Device** (each device separately):
  - **Key size:** keys stretch a little wider or taller to fill the whole screen. Or keep them square, or go by the look's key shape.
  - **Vibration:** how long a press vibrates and in which style: Single, Key (also when you let go), Double, Heartbeat or Purr. Android only: iPhones and iPads don't allow it. Phones can block it in silent or night mode.
  - **Visualizer:** frame rate (Auto adapts to how well the device keeps up), drawing quality and smooth motion.
- **Settings → Debugging:**
  - **Previews** of everything the deck can show, on that device: any alert look with any kind of alert (timer, system warning, Twitch live or raid, calendar, phone call, to-do, news, headset), on every screen, three at once, or every look in turn; the notifications; every boot screen; every disconnected screen for any reason; and the idle screens.
  - **Debug overlay** (or `D`): latency, press round trip, message and frame rates, screen FPS, server CPU and memory, and how many live keys run or are paused.
  - **Server log**, with a verbose mode.
  - **Govee lights:** the lights found and their state, what Music Mirror hears and sends, the last commands, a segment test, and a button to look for lights again.
  - **Profiler** (or `P`): a panel showing what this device spends its time on over the last 5 seconds. It lists each kind of message from the host computer, redrawing keys (by action), whole-page redraws, fitting text, visualizer frames and drawing, the background art and moving backgrounds, with calls, ms per second, average and longest. It also shows frames per second, slow frames and which work landed in them, long tasks (not in Safari), the CSS animations running on screen, and which costly look effects are on. When frames are slow but little script runs, it says the time goes to drawing. **Copy** puts a report on the clipboard (on plain http it shows the text to copy). **Save** keeps what it shows now on the host computer, and **Record** keeps a sample every 5 seconds (frame rate, slow frames, the busiest work, which layout was open, whether the deck was hidden or idle) until you stop it, for up to two hours. A recording is saved every minute and when the device goes to sleep, so little is lost if the iPad locks. Saved reports are files in `data/profiles/` (the newest 50); **Saved profiles** lists them from any device, with View (a summary by layout, where the time went, the worst moments and a timeline), Download and Delete. It is set per device, so turn it on on the iPad itself. Off, it costs nothing.
- **Settings → Connect / Security / Backup:** addresses, PIN, and export/import. Tessera exports import too.

## Look

In **Settings → Look**, pick a look, or put one together. The styles to choose from come from [theme packs](../README.md#theme-packs); the ones named here are with all of Phosphor's packs on.

- **Phosphor:** colour, key and screen colours, a highlight colour (lit keys, the frame's name tag) and a key text colour, background (grid, honeycomb, dots, circuit board, solid, rain, stars, a horizon with a striped sun over a rolling grid, a radar sweep, a drifting aurora, rolling waves, paper, teletext-style mosaic blocks, contour lines like a map, carbon fibre or album cover; the moving ones hold still with the battery saver).
- **CRT:** scanlines, glow, curved glass, flicker, a screen mask (colour stripes, shadow-mask dots or an LCD pixel grid), film grain, colour fringing, a rolling bar, and album art drawn as colour pixels, phosphor pixels, tinted or full colour. The battery saver turns these off.
- **Frame:** terminal window, monitor bezel, HUD (corner brackets, ticks and a name tag), rack panel (brushed metal with screws), window (an old desktop window with a title bar) or none.
- **Paper:** a light screen colour turns the whole deck dark-on-light (ink on paper); the Paper look also drops the glow and the tube.
- **Faders** (volume, brightness and other sliders): Console (a groove with scale marks and a mixing-desk cap, the default), LED meter (green, amber and red segments), Smooth (a rounded well with a glowing fill), Groove (a thin line with a round knob), Blocks (five chunky steps), Dots (a column of round dots that light up), Gauge (a dashboard dial with a needle and a red zone), VU needle (a cream studio meter) or Stripes (the original look). A fader key can pick its own in the editor (Appearance → Fader look).
- **Numbers drawn as:** plain, Nixie tubes (orange filament digits in a tube), VFD (blue-green behind a fine grid), LED matrix (titles and numbers made of glowing dots), Dot matrix (crisp round dots with no glow, numbers only) or LCD segments (seven-segment digits with the unlit segments faintly behind).
- **Colours from the album art:** the deck glows in the strongest colour of the cover playing (and, with Both, a second colour for lit keys).
- **Pulse with the music:** a glow behind the keys beats with the bass. It uses the Audio Visualizer plugin's capture, but no visualizer key is needed.
- **Light strips:** thin lines of light in pieces around the screen's edge (two corner arcs, a bar down the right, a bar along the bottom and a dot), like the lights on the back of some phones. They flash when you press a key and blink while an alert is up; with Music too they also follow the bass, middle and treble (through the Audio Visualizer plugin, like the pulse). Still with the battery saver or reduced motion.
- **Night:** from a set hour to a set hour (each device's own clock), switch to a saved night look and/or dim and warm the screen. A layout with its own look keeps it.
- **Layout look:** in the editor (left panel, under Layout size), a layout and its sub-pages can wear one of your saved looks, e.g. red HUD for games. Only the screen changes; Settings → Look still edits the deck's own look.
- **Layout:** keys square or stretched to fill the screen (for devices whose Key size is **As the look says**), a largest key size (Small, Medium, Large) for big screens, the deck centred or at the top, and the bar at the top or bottom. These stay the same when you switch looks or packs.
- **Keys:** box, double line, solid block, [ brackets ], hexagon, plain, notched (two corners cut), HUD corners, raised (bevelled buttons that press in), round, pixel (stepped 8-bit corners), glass (frosted panes), inset (windows set into the panel), underline (just a glowing bar), vector (thin bright lines with a slow afterglow), teletext (a colour block per key and tall letters), keycap (mechanical keyboard caps that go down), holo (a drifting rainbow sheen), neon tube (a glowing tube bent round each key), widget (soft grey cards with big round corners, a red dot on lit keys), dotted (an outline of round dots over a faint dot grid), dashboard (smoked glass in a bezel; lit keys glow like warning lamps), brushed metal (engraved labels, an amber jewel lamp when lit), or LCD (a backlit panel in a dark frame); when pressed: invert, flash or sink, plus a press effect on top: a ripple from your finger, a glitch, a scan line sweeping down the key, brackets locking on, a shockwave (the outline bursts outwards), or sparks flying from your finger (off with the battery saver). Lit keys show in the highlight colour in every style.
- **Text:** built-in fonts (terminal, typewriter, narrow, display, rounded, condensed, serif, system), or upload your own (TTF, OTF, WOFF, WOFF2, e.g. a dot-matrix font like NDot 57). Phosphor stores uploaded fonts so they show on every device, or you can name a font installed on the device. Key text, big numbers (clocks, meters, counters) and the status line can each use a different font. Also: UPPERCASE; shrink, scroll or wrap long titles; scroll speed.
- **Status line** (off on a new deck; turn it on in Settings → Look → Behaviour → **Show the status line**): the little terminal at the bottom types out what each press does and whether it worked, e.g. `MAIN> PAUSE [OK 4MS]`, `MIC MUTE`, `CD STREAM`, `KEYS CTRL+C`. It can show any mix of what's playing, the last notification, computer stats (CPU, RAM, temperature, uptime), the date and your own text, side by side or taking turns. With none picked it shows just the prompt. The prompt can have your own name (`user>`, or `user@deck:{page}$`), and presses can show over everything for a few seconds (Settings → Look → Behaviour).
- **Boot sequence:** what the deck plays when it's opened, or when it reconnects after more than 30 seconds away: Terminal (a self-test that lists your plugins), Three computers (three hexagons vote on starting), Picture tube, Short text, HUD (a systems check round a filling ring), VHS tape (a blue screen rewinds and plays), Lamp panel (a lamp test, then a lamp per plugin), Arcade (an attract screen counting a credit per plugin), Neon sign (the letters flicker on one by one, then OPEN), Radar (a sweep finds a blip per plugin), Signal lock (noise and colour bars until the name scrambles in), Dot matrix (the name lights up dot by dot, then the light strips run round the edge), Instrument cluster (the needles sweep and the warning lamps go out), Studio (the VU needles kick and a lamp lights per plugin), or LCD test (every segment lights, then the time). **Match the look** (the default) picks one that suits the keys, frame and background, or Terminal when none does. Tap to skip; preview it in Settings → Look → Behaviour.
- **When disconnected:** what the deck shows when it can't reach Phosphor: Red alert (hazard bars and a wall of warning cells), Caution bars (moving bars down both sides, deck dimmed behind) or just a small label. In orange and red or your theme's colour, with previews (Settings → Look → Behaviour). Closing Phosphor, shutting down/restarting/logging out, and sleep can each have their own screen: Automatic shows Termination (a closing log, then TERMINATED) when Phosphor is closed and Standby (the picture collapses like a tube switching off, then a calm screen) for the rest. You can write your own title, message and small word for each reason. It says why the link dropped when it can tell:
  - Announced by Phosphor as it goes: system reboot, system shutdown, system asleep, logged out, program closed (Ctrl+C), program restart (Ctrl+R), terminal closed, program stopped.
  - Worked out by the deck: not running (the host computer answers but Phosphor doesn't, so it probably crashed), no answer (power cut, or a dropped network; takes up to about 20 seconds to notice), no network (this device is offline). If none fit, it shows Code 503.
- **Theme packs:** a look sets colours, font, key style, frame, background, CRT effects, boot and disconnected screen in one tap. Classic (Plain Dark, which a new deck starts with, P1 Green, P3 Amber, P4 White, Clean, Night, Terminal Blue, Mainframe, Instrument, Paper, Nixie, Keycaps), Sci-fi (Ice, Red Alert, Evangelion, Radar, Hazard, Starship, Tactical, Toxic, Sonar, Deep Sea, Vitals, Frost, VFD, Vector, Hologram, Survey), Neon & retro (Synth, Sunset Drive, Neon, Arcade, VHS, Ember, Blueprint, 8-Bit, Tideline, Teletext, LED Sign, Neon Bar), Dot matrix (Mono Dots, Paper Dots, Dot Outline) and Gear & gadgets (Dashboard, Studio, Pocket LCD, Backlit LCD). The dot looks use the built-in mono font; for a proper dot-matrix typeface, upload one under Text & icons → Your fonts. Saved looks can be saved to a file to share, and opened from one (an uploaded font isn't included).
- **Saved looks:** in folders, switched in one tap. Changes show on the deck right away, but a saved look only changes when you press **Save** in the bar at the bottom of Settings (or **Save as new**, or **Discard**). Switching looks or closing Settings with unsaved changes asks first. Settings that aren't part of a look, like the status line's contents, save by themselves.

## Alerts

Timers, system warnings, Twitch, Discord messages, calendar and to-do reminders, phone calls, headset battery and headlines can all raise an alert over the deck. It shows on every device, over the page you're on. Dismissing it on one device dismisses it on all.

**How an alert looks** is a setting of whatever raises it, and all of them offer the same list:

- **Small:** a banner, a scrolling ticker, a notification that drops in from the top, a card in the corner with the picture, a pager, or a red banner.
- **Around the edges:** the screen's edges glow red and the deck stays usable.
- **Full screen:** spotlight with the picture, striped alarm, terminal, HUD, VHS, neon sign, breaking news, arcade, radar, glitch, rubber stamp, dot matrix, instrument cluster, on air, LCD, three in the style of anime emergency screens, and red alert with hazard stripes or a flashing screen.
- **Match the look:** each screen picks a full-screen one that suits its own look.

Most come from [theme packs](../README.md#theme-packs). If you turn off the pack a look is from, its alerts show as a plain full-screen one, so none is missed.

**Buttons:** beside Dismiss there can be others, such as **Open** for a stream, **Join** for a meeting or **Shout out** for a raid.

**Sounds:** alarms, timers, Twitch and Discord alerts can play a sound file you upload. Upload it once and you can pick it anywhere, also on soundboard keys. **Settings → Sounds** lists your uploads, to hear, add and delete. An alarm or timer whose sound is deleted goes back to the built-in one. Browsers only allow sound after the page has been touched once.

**On this device** (Settings → Device → Alerts on this device): show every look, banners only, so that device's deck is never covered, or none.

**Some quiet:** a [Do Not Disturb](ACTIONS.md#system-alerts) key hides Discord and Twitch alerts while it's on.

**Missed one?** A [Recent Alerts](ACTIONS.md#system-alerts) key lists the last 30. To see what each look is like, use **Settings → Debugging → Previews**.

## Running it

**Command-line options:**

| option | default | |
|---|---|---|
| `--port` | `7430` | |
| `--host` | `0.0.0.0` | use `127.0.0.1` to allow only the host computer |
| `--data` | `data` | config, uploads, and the plugins and theme packs you add |
| `--plugins` | found automatically | folder with the plugins that come with Phosphor |
| `--themepacks` | found automatically | folder with the theme packs that come with Phosphor |
| `--web` | found automatically | folder with the web app |
| `--pin` | | shows the PIN and stops, without starting anything |
| `--debug` | off | verbose logs (or set `RUST_LOG`) |

The download's `run.sh` passes options on, and keeps your data in `~/.local/share/phosphor` unless you give another `--data` (as a full path).

**Stopping and restarting:** in the terminal, **Ctrl+C** stops Phosphor and **Ctrl+R** restarts it with the same options (and the new version, after a rebuild). Decks reconnect by themselves. You can also restart from the deck, with a **Restart Phosphor** key or the button in Settings → Device, where you set how long it pauses in between (10 seconds unless changed).

**PIN:** other devices need it once. The host computer itself doesn't, unless you turn that off in Settings → Security. To see the PIN, use any of these on the host computer:

- Open <http://localhost:7430>, then **Settings → Connect** (or Security).
- Run `./run.sh --pin` in Phosphor's folder, or `./target/release/phosphor --pin` if you built it yourself. It shows the PIN of the copy that starts at login if there is one, or else of the `data` folder you're in. Add `--data` for another folder.
- Look in the terminal, if Phosphor runs in one.

**Media control** uses MPRIS over D-Bus, so it works with any player that supports it.

**Start at login:** Settings → Device → Start Phosphor when you log in. Needs systemd, and a desktop that starts `graphical-session.target` (Plasma and GNOME do). This sets up a systemd user service (`~/.config/systemd/user/phosphor.service`) with the options Phosphor is running with now; it restarts after a crash. Control it with `systemctl --user stop|start|status phosphor`. No terminal shows the PIN then: see **PIN** above.

**Idle screen:** Settings → Device. A moving clock (plain, over falling code, or over the visualizer) with weather and the song playing, after 1 to 30 minutes without a touch. Set per device.

**Battery:** Settings → Device. A battery saver (off, on, or only when unplugged where the browser can tell) that lowers the visualizer to 15 frames a second, stops the effects that keep moving, and switches off glow and scanlines. You can also choose whether the deck keeps the screen on (this needs the secure address below, or localhost; over plain http the tablet's own screen timeout applies). The deck pauses behind the idle screen. Set per device.

**Secure address (HTTPS):** Settings → Connect. Off by default. Phosphor adds an https address on a second port (7443 unless you change it) after a restart. Each device trusts it once by installing Phosphor's certificate (`/phosphor-ca.crt`, steps are in Settings). That certificate can only vouch for home-network addresses and names, never a real website, and it's kept in `data/tls`. On the secure address a tablet can keep its screen on, and a deck added to the home screen keeps a copy of its files, so it opens while the host computer is off or starting and connects by itself when it's up. On an iPad or iPhone, also turn on full trust for it (Settings → General → About → Certificate Trust Settings). Certificates made before December 2026 marked their address limits in a way Apple devices can turn down; **Make a new certificate** (Settings → Connect) replaces it, and every device then installs the new one.

**Light on the network:** each device only gets updates for the keys on its screen (plus what's playing). It catches up on the rest when it opens that page. Bursts of updates go out as one message. Web files are compressed and only downloaded again when they change. While no deck is visible (all hidden, or behind their idle screens), the host computer checks meters, the mic, app volumes and Steam keys every 30 seconds instead of every second or two. The visualizer only analyses sound while a visible deck shows one. When the sound stops (a song paused, silence between tracks) it stops working out bars and sending frames about 3.5 seconds later, once the bars have fallen, and picks up again within a fraction of a second when sound comes back. Frames that would look the same as the last one aren't sent.

**Layouts off screen pause:** live keys (clocks, meters, players, Discord, OBS…) on a layout no visible deck has open stop updating and stop polling the host computer. They keep their last look, and start again the moment a deck opens that layout. A layout keeps running for 45 seconds after you leave it, so flipping between layouts doesn't restart it. Timers, Now Playing, Lyrics and every screen-wide alert (timers ending, Twitch, calendar, to-do, phone, headset battery, system warnings) keep running regardless. Settings → Tabs → On the deck → **Live keys off screen**: pause other layouts (the default), pause other pages too (only the page on screen runs), or keep everything running. The editor counts as showing every key. Discord's who-is-talking check (Vesktop) runs 5 times a second only while a deck shows a Discord key, otherwise every 2 seconds.

**Pages:** each device keeps its own page and remembers it across reloads, so a tablet and a desktop can be on different layouts or folders. Only Auto Layouts switches every device at once, and each device can opt out of that.
