# Setting up apps and devices

Most keys work as soon as you add them. These need a few minutes first:

[Discord](#discord) · [YouTube Music](#youtube-music) · [Twitch](#twitch) · [Chatterino](#chatterino) · [Soundboard](#soundboard) · [Govee lights](#govee-lights) · [Fans](#fans)

## Discord

**Vesktop** (a recent version; 1.7 works) needs no setup: with "Discord client" on Automatic (the default), Phosphor finds Vesktop when it's running and sends it the mute, deafen and hang-up commands. The **Vesktop Shortcut** key also does camera, streamer mode, push-to-talk / voice activity, and back / forward.

To make the keys **show the state** with Vesktop (red when muted or deafened, a light while you speak, the call's channel and how many are talking), start Vesktop with its debug port open, using the same number as "Vesktop live status port" in the plugin settings (9223 by default):

```
/opt/Vesktop/vesktop --remote-debugging-port=9223
```

Put that in the launcher you use: `~/.config/autostart/vesktop.desktop` if it starts with your desktop, and a copy of `/usr/share/applications/vesktop.desktop` in `~/.local/share/applications/` for the app menu. Phosphor then reads Vesktop's state a few times a second, and "Turn on" / "Turn off" work too. Without the port the keys still work, but only toggle and don't light up. While the port is open, other programs on the host computer could control Vesktop (websites can't), so leave it off if you'd rather not.

**Message alerts** (Settings → Plugins → Discord) need that port open too. Messages are picked out inside Vesktop, so ones you didn't ask for never leave it, and Phosphor doesn't save any.

**The Discord app** only lets apps you own control voice, so you make one (it takes a minute):

1. Go to [discord.com/developers/applications](https://discord.com/developers/applications) → **New Application** (any name, e.g. "Phosphor").
2. Open **OAuth2**: copy the **Client ID** (a long number), click **Reset Secret** and copy the **Client Secret** (32 characters; not the bot token from the Bot page), add `http://localhost` under **Redirects**, and click **Save Changes**.
3. In Phosphor: **Settings → Plugins → Discord**, paste both.
4. Discord shows an **Authorize** window once. After that Phosphor remembers it (and renews it by itself). If sign-in fails or you close the window, Phosphor doesn't ask again by itself: the keys say what's wrong, and pressing a Discord key asks again.

With message alerts on, Discord asks you to authorize once more, to let Phosphor see notifications. You then get alerts for the messages the Discord app itself notifies you about.

Phosphor talks to the Discord app on the host computer (Linux and macOS; normal, Flatpak and Snap installs).

## YouTube Music

1. Install **Tampermonkey** (or Violentmonkey) in the browser you use for YouTube Music.
2. In Phosphor: **Settings → Plugins → YouTube Music → Install the userscript**. Tampermonkey opens it; click Install.
3. Reload music.youtube.com. The setting shows **Connected** with the song once it works.

With the script running, Now Playing keys also get the artist, album, cover and song length from the page, for browsers that pass on only the song title (such as Firefox web apps).

The script only talks to Phosphor on the host computer (`127.0.0.1`), with a secret token built into the script. If you change Phosphor's port, install the script again.

## Twitch

Phosphor signs in with a Twitch app of your own (a minute to make, no secret needed):

1. Go to [dev.twitch.tv/console/apps](https://dev.twitch.tv/console/apps) → **Register Your Application**: any name, OAuth Redirect URL `http://localhost`, Category **Other**, Client Type **Public**.
2. Copy its **Client ID** into **Settings → Plugins → Twitch**.
3. Press **Sign in with Twitch**. It shows a short code and a link; open it on any device and approve. Phosphor keeps the sign-in and renews it by itself; **Sign out** forgets it.

**Staying signed in.** Twitch makes a Public app sign in again every 30 days. To stay signed in for good, register the app with Client Type **Confidential** instead (Twitch doesn't let you change an existing app's type), put its Client ID in, press **New Secret** on the app's page and paste it into **Client Secret**, then sign in once. Either way Phosphor renews the sign-in a little before it runs out, one renewal at a time, and keeps it if Twitch can't be reached; it only signs out when Twitch refuses the renewal (for example after a password change, or if the app is disconnected under Twitch → Settings → Connections), and the log says why.

Counts refresh every minute; follows, subs, cheers, raids and ads arrive straight away. Ad Break, Chat Mode and Followed Live keys refresh every minute only while a deck shows them, and every 5 minutes otherwise (they catch up as soon as one comes on screen). Go-live checks for Twitch Channel keys and your own stream always run every minute, so live alerts are never late. Viewing other channels (Twitch Channel, Followed Live) only needs the sign-in. Some keys only work for affiliates or partners (subscribers, ads, clips on some channels), and Twitch decides who can run ads and raids.

## Chatterino

Chatterino 2.5.2 or newer (normal, AppImage or Flatpak):

1. **Settings → Plugins → Chatterino → Install the Chatterino plugin.** This writes a small Lua plugin into Chatterino's `Plugins` folder.
2. In Chatterino: **Settings → Plugins**, turn plugins on, enable **Phosphor** and allow it network access. Restart Chatterino.

When Phosphor has a newer version of the plugin, the Chatterino status (and a Mentions key) says so: press **Install or update** again and restart Chatterino.

The plugin only talks to Phosphor on the host computer (`127.0.0.1`) with a token of its own; if you change Phosphor's port, install it again. Keys work for channels that are open as a tab or split in Chatterino. In Chatterino, `/phosphor` says whether it's connected. Chat isn't saved anywhere. The Chatterino key starts Chatterino when it isn't running.

## Soundboard

The soundboard plays sounds into **Phosphor Mic**, a virtual microphone that carries your real mic and the sounds together. In Discord, OBS, a game and so on, choose **Phosphor Mic** as the input. (Linux with PipeWire or PulseAudio; ffmpeg plays every format, and without it WAV, OGG, FLAC and MP3 still work.)

- **Settings → Plugins → Soundboard:**
  - **Your microphone:** which real mic goes into Phosphor Mic (or none, for sounds only).
  - **Make Phosphor Mic the default microphone:** apps that use the default mic pick it up without changing their settings; your old default comes back when Phosphor stops.
  - **Speakers:** play sounds on your speakers too, so you hear them, at their own volume.
  - **Sounds folder:** `~/Music/Soundboard` by default (and folders in it, three deep). Play Sound keys pick their sound from a dropdown of the files in it and the sounds you uploaded (Settings → Sounds), or **Another file** with a full path typed in.
  - **Rescan the folder:** the list of sounds is made when Phosphor starts and when you change the sounds folder, and after that only when you press this (or **Rescan** next to a key's dropdown). A key whose file is gone keeps it, marked "not found", and shows MISSING.
- **Play Sound** keys have their own volume, and a choice for a second press while playing: stop, start again, or play another copy on top. Turn on **Hold to preview** and a long press plays the sound only on your speakers, not into Phosphor Mic, so you can check it first (the key shows PREVIEW with a blue light); a tap still plays it to everyone. Make one a long-press action for a second sound on the same key.
- Phosphor removes the virtual mic when it stops (Ctrl+C or SIGTERM). If it crashed, the next start tidies up.

## Govee lights

1. In the Govee Home app, open the light, then its settings, and turn on **LAN Control**. Not every model has it.
2. Add a Govee key. Phosphor finds every light with LAN Control on by itself. To use only some, list their addresses in **Settings → Plugins → Govee Lights → Lights**.
3. **Music Mirror** uses the Audio Visualizer plugin's analysis of what the host computer plays, so that plugin must be on. If the light stutters or falls behind, lower **Updates a second** in the plugin settings.
4. **Segments:** set how many separately lit parts the light has in the plugin settings. The **Segment test** in **Settings → Debugging → Govee lights** lights them one at a time to count. Gradients, cover colours and Music Mirror use the light's streaming mode, the same one Govee's PC sync uses. It's unofficial, so not every light supports it. If the colours come out upside down, turn on **Segments count from the top**.

Phosphor talks to the lights with Govee's LAN API: small UDP messages on ports 4001–4003, only on your network. If another app (such as Home Assistant) already listens on port 4002, the keys can't show the light's state until it lets go (Phosphor keeps trying), but commands still work.

## Fans

A **System Monitor** key showing the CPU's or graphics card's temperature can run those fans at full speed: turn on **Hold for full fan speed** on the key, then hold it. The key lights up and counts down (or says FANS MAX) until the time is up or you hold it again. Phosphor writes down how the fans were set first, and puts that back afterwards, also when it stops. If it was killed meanwhile, it does so the next time it starts.

**Graphics card (AMD, NVIDIA):** install [LACT](https://github.com/ilya-zlobintsev/LACT) and start its service. Your user must be allowed to use it (`admin_group` or `admin_user` in `/etc/lact/config.yaml`; administrators usually are). Only the fan setting is changed.

**CPU and case fans:** Dell and Alienware computers with fan boost in Linux's `alienware-wmi` driver. `cat /sys/class/hwmon/hwmon*/fan1_boost` shows a number if yours has it. Only root may change it until you add a rule, once:

```
sudo tee /etc/udev/rules.d/60-phosphor-fans.rules >/dev/null <<'RULE'
ACTION!="remove", SUBSYSTEM=="hwmon", ATTR{name}=="alienware_wmi", RUN+="/bin/sh -c 'chgrp wheel /sys%p/fan*_boost; chmod g+w /sys%p/fan*_boost'"
RULE
sudo udevadm control --reload
sudo udevadm trigger --action=change --subsystem-match=hwmon
```

This lets administrators (the group `wheel`; on Debian and Ubuntu write `sudo` instead) change the fan boost, and nothing else. To undo it, delete the file and restart the computer. If the fans don't get near full speed, Phosphor says so: some models only listen in certain power modes, and fans you've put in yourself can have a lower top speed than the computer thinks.

The graphics card part has been tried on an AMD card. The CPU part follows the driver's documentation, but hasn't been tried on real fans yet, so reports are welcome.
