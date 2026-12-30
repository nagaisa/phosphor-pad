# Phosphor

**Turn any phone, tablet or spare screen into a macro deck for your Linux computer.**

Run Phosphor on your computer, open its address on another device, and you have a board of keys: launch apps, control music and volume, switch OBS scenes, mute Discord, start a timer, or watch your processor's temperature. It works like a hardware Stream Deck, without the hardware.

It's built from parts. What keys can do comes from **plugins**, and how the deck looks comes from **theme packs**. Keep the ones you want, change them, or make your own.

![Phosphor on a tablet and a phone: the tablet in the Plain Dark look with a song, a visualizer, a clock, computer stats, a timer and app keys; the phone in the Sunset Drive look with music keys](docs/images/devices.webp)

[Will it work for me?](#will-it-work-for-me) · [Quick start](#quick-start) · [Build your deck](#build-your-deck) · [Make it yours](#make-it-yours) · [Plugins](#plugins) · [Theme packs](#theme-packs) · [Docs](#docs) · [Planned features](#planned-features) · [Bugs and ideas](#bugs-and-ideas)

## What you get

- **Keys that do things, and show things.** Over 100 actions, many of them live: the song playing with its cover, a visualizer, stream health, the weather, your next meeting.
- **More than one tap.** Keys can have a long press, a double tap, be a toggle or a fader, or run several steps at once.
- **A deck for each job.** Keep layouts for work, games and streaming as tabs, and folders for more keys.
- **Every screen you own.** Nothing to install on them, just a browser. Several can be connected, each on its own page.
- **No account, no cloud.** It runs on your computer. Only features that need the internet, such as weather, lyrics and Twitch, use it.

## Will it work for me?

**The deck** opens on anything with a modern browser: phone, tablet, laptop or TV.

**The host computer**, the one Phosphor runs on, has to run **Linux**. Windows and macOS aren't supported.

| your Linux | what to expect |
|---|---|
| **KDE Plasma 6** | everything. This is what Phosphor is developed on (Fedora, Wayland) |
| **GNOME and other desktops** | everything except **Auto Layouts** and **Monitors** (brightness, HDR, arrangements), which are made for KDE Plasma |
| **Sway, Hyprland, i3…** | the same, and starting at login may need a line in your own config |
| **Any distribution** | fine if it's current. Without systemd, there's no start at login |

Only Plasma on Fedora is tested regularly, so reports from other systems are welcome. Hotkeys, typing and sound also need a small tool or two. [What works on which system](docs/SYSTEMS.md) has the details.

## Quick start

**[Download the latest release](../../releases/latest)** (`phosphor-linux-x86_64.tar.xz`, for 64-bit Intel and AMD computers), or do it in a terminal:

```sh
curl -LO https://github.com/nagaisa/phosphor-pad/releases/latest/download/phosphor-linux-x86_64.tar.xz
tar xf phosphor-linux-x86_64.tar.xz
cd phosphor
./install-deps.sh --tools
./run.sh
```

`install-deps.sh --tools` installs the small tools for sound and hotkeys with your distribution's package manager, and shows you the command first. `run.sh` starts Phosphor. The download needs a system from about 2023 or newer (glibc 2.36): Debian 12, Ubuntu 24.04, or a current Fedora, Arch or openSUSE Tumbleweed.

**To update,** stop Phosphor, delete the `phosphor` folder and unpack the new one in the same place. Your deck and settings are in `~/.local/share/phosphor`, so they stay.

<details>
<summary><b>Or build it yourself</b></summary>

In the folder with the source, run:

```sh
./install-deps.sh
./build-and-run.sh
```

The first installs what's needed with your distribution's package manager, and shows you the command before it does anything. It works on Fedora, Debian, Ubuntu, Arch, openSUSE and their relatives. You also need [Rust](https://rustup.rs) 1.95 or newer, and it tells you if yours is missing or too old. The second builds Phosphor and starts it. Your deck and settings are then in `data`, in this folder.

Or do it by hand. Install a C compiler and `cmake`, plus the tools for sound:

```sh
# Fedora
sudo dnf install gcc cmake pulseaudio-utils pipewire-utils
# Debian, Ubuntu, Mint
sudo apt install build-essential cmake pulseaudio-utils pipewire-bin
# Arch
sudo pacman -S --needed base-devel cmake libpulse pipewire
# openSUSE
sudo zypper install gcc cmake pulseaudio-utils pipewire-tools
```

For hotkeys and typing, add `xdotool` on X11 or `wtype` on Sway and Hyprland. Plasma and GNOME with Wayland need [permission or `ydotool`](docs/SYSTEMS.md#hotkeys-and-typing). Then:

```sh
cargo build --release
./target/release/phosphor
```

</details>

Once it's running:

1. **On the host computer,** open <http://localhost:7430>. A short guide helps you pick a look, add ready-made layouts and choose plugins.
2. **On a phone or tablet** on the same network, scan the QR code the guide shows, or type the address from the terminal. Then enter the **PIN**, which is shown in both places, and later in **Settings → Connect** on the host computer.
3. **Add it to the home screen** if you like, so it opens like an app.

In the terminal, **Ctrl+C** stops Phosphor and **Ctrl+R** restarts it. To have it always there, turn on **Settings → Device → Start Phosphor when you log in**. It then has no terminal, so look up the PIN at <http://localhost:7430> under **Settings → Connect**, or run `./run.sh --pin` (`./target/release/phosphor --pin` if you built it yourself).

> [!WARNING]
> Anyone with the PIN can press your keys, and keys can run commands on your computer. Use Phosphor on a network you trust, and don't open its port to the internet.

<details>
<summary><b>Other programs some features need</b></summary>

| for | one of these |
|---|---|
| volume and mic | `wpctl`, `pactl` |
| volume per app, the soundboard | `pactl` |
| the visualizer | `pw-record`, `parec` |
| hotkeys and typing | `xdotool` (X11), nothing or `ydotool` (Plasma and GNOME on Wayland), `wtype` (Sway, Hyprland) |

Plugins for an app or device need that app or device.

</details>

<details>
<summary><b>It doesn't open on my phone</b></summary>

- Check that both are on the same network, and not on a guest Wi-Fi.
- If the terminal lists several addresses, try the others.
- Allow port 7430 in the host computer's firewall. With firewalld: `sudo firewall-cmd --add-port=7430/tcp --permanent && sudo firewall-cmd --reload`. With ufw: `sudo ufw allow 7430/tcp`

</details>

## Build your deck

![The editor: pages and grid size on the left, the deck in the middle, the action library on the right](docs/images/editor.webp)

1. **Open the editor** with the pencil at the top right, or press `E`.
2. **Add a key** by dragging an action from the right onto the grid. On a touch screen, hold it for a moment first.
3. **Set it up** by clicking it: settings, title, icon, colours, and what a long press does. Drag a corner to make it bigger.
4. Press **Done**, and it's on every device.

Good things to try next:

- **Ready-made layouts** for music, streaming, gaming and more, in **Settings → Tabs → New layout**.
- A **Scene** key, which sets up layout, look, volume, monitors and apps with one press. It can fill itself in from how things are now.
- **Auto Layouts**, which switches the deck to match the app you're using (KDE Plasma).

## Make it yours

A new deck starts plain and dark. This is the same deck in that look and five others:

| | |
|---|---|
| ![Plain Dark with borders around the keys](docs/images/plain-dark.webp) Plain Dark (the default), here with key borders turned on | ![P1 Green](docs/images/p1-green.webp) P1 Green |
| ![Mono Dots](docs/images/mono-dots.webp) Mono Dots | ![Sunset Drive](docs/images/sunset-drive.webp) Sunset Drive |
| ![Hologram](docs/images/hologram.webp) Hologram | ![Studio](docs/images/studio.webp) Studio |

Pick one of 47 looks in **Settings → Look**, then change any part of it or mix parts from several:

- **Keys:** shape, colours, corners, spacing, and what a press looks like
- **Screen:** backgrounds, frames, and CRT effects such as scanlines and glow, or none at all
- **Text and numbers:** built-in fonts or your own, Nixie tubes, LCD segments, dot matrix
- **Faders:** mixing-desk sliders, LED meters, needles, dials
- **Everything around it:** boot screens, alerts, the idle screen, and what shows when the host computer is off

You can save looks, give a layout its own, or have the deck change at night. Any key can have its own icon, picture and colours, and Stream Deck icon packs work too. Looks and layouts can be saved to a file to share.

## Plugins

Phosphor itself only serves the deck, keeps your settings and runs the parts. Every action comes from a plugin, and 28 come with it:

| | |
|---|---|
| **Base** | Navigation & Flow, System, Media, Widgets, Audio Visualizer |
| **Every day** | Scenes, Timers, To-do & Habits, Calendar, Weather, News & RSS, Notifications, System Alerts |
| **Streaming and chat** | Discord, OBS Studio, Twitch, Stream Starter, Chatterino, VTube Studio |
| **Sound and devices** | YouTube Music, Soundboard, Arctis Sound Manager, Govee Lights, Monitors, KDE Connect |
| **More** | Steam, Auto Layouts, Web Requests |

Turn them on or off and set them up in **Settings → Plugins**. Each is a program of its own, so if one crashes, the others keep going.

**Add more without rebuilding anything.** Install a .zip or a link in Settings, or drop the plugin's folder into `data/plugins/` and press **Rescan**.

**Write one in any language.** A plugin is a folder with a `plugin.toml` and a program that reads and writes lines of JSON. Copy [hello-python](examples/hello-python) and follow [Writing plugins](docs/PLUGINS.md).

## Theme packs

A theme pack holds looks and the styles they're made of, such as key shapes, backgrounds, boot screens and alerts. The ones that come with Phosphor are sorted into Classic, Sci-fi, Neon & retro, Dot matrix and Gear & gadgets. Add more, or turn off ones you don't use, in **Settings → Look → Theme packs**, or drop a folder into `data/themepacks/` and press **Rescan** there. Open decks change right away.

**Make one from a single file of colours,** or go as far as your own boot screens. Copy [hello-theme](examples/hello-theme) and follow [Making theme packs](docs/THEMEPACKS.md).

**Yours and ours work the same way.** What comes with Phosphor uses the same folders and rules as anything you add, so all of it doubles as examples. Add a plugin or pack with the same id as a bundled one, and yours is used instead. Remove it, and the original is back.

> [!CAUTION]
> Plugins run as you, and theme packs can run scripts on your decks. Only add ones you trust.

## Docs

| | |
|---|---|
| [Guide](docs/GUIDE.md) | every feature in detail: editor, looks, alerts, devices, command-line options, HTTPS |
| [Actions](docs/ACTIONS.md) | everything the bundled plugins can put on a key |
| [Setting up apps and devices](docs/SETUP.md) | Discord, YouTube Music, Twitch, Chatterino, Soundboard, Govee lights |
| [What works on which system](docs/SYSTEMS.md) | desktops, distributions, and the tools some features need |
| [Writing plugins](docs/PLUGINS.md) | the format, the messages and the Rust SDK |
| [Making theme packs](docs/THEMEPACKS.md) | looks, styles, boot screens and alerts |

## Planned features

- **Home Assistant integration:** control lights, switches and scenes from the deck, and show sensors on keys.

This is what's planned, not a promise of when. Missing something? [Request a feature](../../issues/new?template=feature_request.yml).

## Bugs and ideas

- **Something's broken?** [Report a bug](../../issues/new?template=bug_report.yml). Say what you did, what happened, and which distribution and desktop you use. The lines in **Settings → Debugging → Server log** often help.
- **Want something?** [Request a feature](../../issues/new?template=feature_request.yml), or see if someone [already has](../../issues).
- **Tried it on another system?** Tell us how it went, even if it all worked.

Take your PIN, tokens and names out of logs and pictures before you post them. If you find a security problem, leave out the details and ask for a private way to send them.

Pull requests are welcome too. For something big, open a feature request first, so nobody does work that doesn't fit. A new plugin or look doesn't have to be part of Phosphor: you can share it as a .zip.

## Working on Phosphor

```
src/            the server (Rust)
web/            the web app: plain ES modules, no build step
plugins/        the plugins that come with it: base/ and extras/
themepacks/     the theme packs that come with it, a folder for each look
crates/         the Rust SDK for plugins, and sensor reading that a few of them share
examples/       a plugin and a theme pack to copy
docs/           the guides
packaging/      makes the download
data/           made when it runs: your deck, uploads, added plugins and packs. Keep it private
```

After changing `web/`, reload the deck. After changing Rust code, build again and press **Ctrl+R** in the terminal.

`cargo test --workspace` runs the Rust tests.

**To publish a release,** set `version` in `Cargo.toml`, build once so `Cargo.lock` follows, commit and push both, then push a tag with the same version: `git tag v0.2.0 && git push origin v0.2.0`. GitHub tests, builds and publishes it ([release.yml](.github/workflows/release.yml)).

## AI use / slopcode warning

lots of Phosphor's code, tests and documentation was written with AI (Claude,and some locally ran models), a fully human made version is in the works and will release when done

## Licence

Phosphor is released under the [MIT License](LICENSE). Copyright (c) 2026 nagaisa.

Some icons come from Lucide and Feather; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
