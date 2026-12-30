# What works on which system

This page is about the **host computer**, where Phosphor runs. The devices you open the deck on don't matter: any phone, tablet or computer with a modern browser will do.

Phosphor is developed and used on **Fedora with KDE Plasma 6 on Wayland**. The rest of this page comes from what each part of the code needs, not from testing every system. If something is different on yours, please [tell us](../README.md#bugs-and-ideas).

- [Works on any Linux](#works-on-any-linux)
- [Desktops](#desktops)
- [Hotkeys and typing](#hotkeys-and-typing)
- [Distributions](#distributions)
- [Sound](#sound)
- [Sensors](#sensors)
- [Windows and macOS](#windows-and-macos)

## Works on any Linux

The deck and editor, looks, layouts, plugins and theme packs. Also everything that talks to an app or service directly: OBS, Twitch, Discord, Chatterino, VTube Studio, YouTube Music, Steam, Govee lights, weather, news, calendar, timers, to-dos and web requests.

These use what nearly every desktop has:

- **Media keys:** any player that supports MPRIS, over the D-Bus session bus.
- **Last Notification:** any desktop with standard notifications.
- **Opening apps, files and links:** `xdg-open`.

## Desktops

| | KDE Plasma 6 | GNOME, Cinnamon, Xfce and others | Sway, Hyprland, i3 and other window managers |
|---|---|---|---|
| Hotkeys and typing | yes, [with a tool](#hotkeys-and-typing) | yes, [with a tool](#hotkeys-and-typing) | yes, [with a tool](#hotkeys-and-typing) |
| **Auto Layouts** (follow the app in front) | yes | no | no |
| **Monitors** (brightness, HDR, arrangements), also as steps in a Scene | yes; brightness needs 6.2 or newer | no | no |
| **KDE Connect** | yes | with KDE Connect itself; GSConnect isn't supported | with KDE Connect itself |
| **Start when you log in** | yes | yes, with systemd | only if your session starts systemd's `graphical-session.target`; otherwise start Phosphor from the window manager's own config |
| Decks say "logged out" when you log out | yes | they may say "program stopped" instead | they may say "program stopped" instead |

Plasma 5 works like the other desktops: Auto Layouts needs Plasma 6.

## Hotkeys and typing

A program can't simply press keys on Linux, so Phosphor uses one of these. It picks one by itself, or you choose in **Settings → Plugins → System**.

| session | use | |
|---|---|---|
| X11, any desktop | `xdotool` | |
| Wayland: Sway, Hyprland, River and similar | `wtype` | |
| Wayland: KDE Plasma, GNOME | Phosphor's own keyboard | nothing to install, but it needs permission to use `/dev/uinput` (below) |
| the same, without that permission | `ydotool` | version 1.0 or newer; its service, `ydotoold`, has to be running, and needs permission to use `/dev/uinput` |

Debian 12 and Ubuntu 24.04 have a `ydotool` that's too old, and Debian 13 has none. On those you'd have to build a newer one yourself, or use X11.

Steam's and KDE Connect's packages often give you that permission already. If not, this does, for whoever is logged in at the computer. Programs you run can then press keys too:

```
echo 'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/60-phosphor-keyboard.rules
sudo udevadm control --reload
sudo udevadm trigger --action=change /dev/uinput
```

Then restart Phosphor. Holding a **Modifier Key** or a Hotkey down works with all of these except `wtype`, where a modifier only goes with Phosphor's own Hotkeys.

On Wayland, `xdotool` only reaches older apps that run through XWayland. `ydotool` and Phosphor's own keyboard press keys by their place on a US keyboard, so with another keyboard layout, typed text can come out wrong. The own keyboard types only what's on a US keyboard: no é or emoji.

## Distributions

Any current one should do. What can differ:

- **Rust:** you need 1.95 or newer, and many distributions ship an older one. [rustup](https://rustup.rs) always has it.
- **To build,** you also need a C compiler, such as `gcc`, and on some systems `cmake`. `./install-deps.sh` installs those and the tools below on Fedora, Debian, Ubuntu, Arch, openSUSE and their relatives. With `--dry-run` it only shows what it would do.
- **Without systemd** (Alpine, Void, Artix, Devuan…): **Start when you log in** isn't available, so start Phosphor another way. Decks can only say the computer is shutting down or going to sleep if `elogind` runs.
- **Firewall:** some, Fedora among them, block other devices until you allow port 7430. With firewalld: `sudo firewall-cmd --add-port=7430/tcp --permanent && sudo firewall-cmd --reload`. With ufw: `sudo ufw allow 7430/tcp`.
- **ARM,** such as a Raspberry Pi: nothing in the code rules it out, but it hasn't been tried.

There are no ready-made packages yet: you build it yourself.

## Sound

PipeWire and PulseAudio both work. Plain ALSA doesn't.

| for | needs |
|---|---|
| volume and mic mute | `wpctl` or `pactl` |
| volume per app, Arctis channels | `pactl`, which also works with PipeWire |
| the visualizer, Music Mirror, and looks that move with the music | `pw-record` or `parec` |
| finding the radio delay (off by default) | `pactl`, `parec` and `ffmpeg` |
| the Soundboard | `pactl`, and one of `ffmpeg`, `pw-play` or `paplay` |

The tools are usually in packages called `wireplumber`, `pulseaudio-utils` and `pipewire-utils` (or `pipewire-bin`).

## Sensors

Processor, memory, storage and network readings come from Linux itself. Graphics card readings need an AMD card, or an NVIDIA one with `nvidia-smi`. Intel graphics aren't supported.

## Windows and macOS

Not supported. A few parts have code for them, but nobody has finished or tested it. Phosphor doesn't build on Windows as it is, and media info, the visualizer, the soundboard, notifications and system alerts are Linux only.

A Windows or Mac computer works fine as a device to open the deck on.
