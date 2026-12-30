# Writing Phosphor plugins

A plugin adds actions: things a key can do. It's a folder with a `plugin.toml` and a program, in any language. Phosphor starts the program and they exchange lines of JSON over stdin and stdout.

Everything Phosphor itself can do comes from plugins too. Those are in [`plugins/`](../plugins) (the basics in `base`, the rest in `extras`), written in Rust, and use the same messages as yours. If a plugin crashes, only that plugin stops: Settings → Plugins shows the last thing it printed, and the others go on.

Two places to start:

- [`examples/hello-python`](../examples/hello-python): a small plugin in Python with `phosphor.py`, a helper that needs only the standard library. Copy it.
- [`plugins/base/widgets`](../plugins/base/widgets): small examples in Rust, with the [Rust SDK](#in-rust).

Contents: [Folder](#folder) · [plugin.toml](#plugintoml) · [Fields](#fields) · [Messages](#messages) · [How a key looks](#how-a-key-looks) · [Alerts](#alerts) · [Topics](#topics) · [Web addresses](#web-addresses) · [In Rust](#in-rust) · [Updates](#updates)

## Folder

```
hello-python/
  plugin.toml      what it is (required)
  main.py          your program
  phosphor.py      the helper, from the example
```

**To install it:** zip the folder and use Settings → Plugins → **Install .zip**. Or copy it into `data/plugins/` and press **Rescan**. A plugin with the same id as one that comes with Phosphor is used instead of it; removing yours brings the original back.

> A plugin is a program that runs as you, and can do anything you can. Only install ones from people you trust.

## plugin.toml

```toml
id = "hello-python"            # lowercase letters, numbers, - and _
name = "Hello Python"
version = "1.0.0"
description = "What it does."
author = "You"
category = "Hello Python"      # its group in the action library (the name if left out)
command = ["python3", "-u", "main.py"]   # run in the plugin's folder
update_url = "https://…/latest.json"     # optional, see Updates

[[settings]]                   # for the whole plugin (Settings → Plugins)
key = "greeting"
label = "Greeting"
type = "text"
default = "Hello"

[[actions]]
id = "dice"                    # keys see it as hello-python.dice
name = "Roll Dice"
icon = "🎲"                    # an emoji, or "i:<glyph>" from web/js/icons.js
description = "Shown in the action library."
size = [1, 1]                  # when it's dropped on the deck
pressable = true               # send "press" (default true)
live = true                    # send "mount" and "unmount"
fields = [
  { key = "sides", label = "Sides", type = "select", default = "6",
    options = [{ value = "6", label = "D6" }, { value = "20", label = "D20" }] },
]
```

A program named with a `/` (`./bin/x`) is in the plugin's folder. A bare name is looked for in the folder, then beside Phosphor's own program, then in `PATH`.

More an action can have:

| | |
|---|---|
| `fader = true` | a slider: sends `value` with 0 to 100 |
| `release = true` | a slider that only sends where it was let go |
| `background = true` | its live keys keep running on layouts nobody has open |
| `suggest = true` | fields can ask the plugin for options |
| `holds = "<setting>"` | with that setting on, a long press arrives as a press with `_press: "hold"` in its settings |
| `momentary = true` or `"<setting>"` | its keys (or those with that setting on) send `_press: "down"` when a finger lands and `_press: "up"` when it lifts or the deck goes away. Presses from elsewhere, such as a Multi Action, have no `_press` |

A plugin can also leave out `[[actions]]` and list its actions when it starts, in `ready`.

## Fields

`type` is one of `text`, `textarea`, `password`, `number` and `range` (with `min`, `max`, `step`), `toggle`, `select` (with `options`), `color`, `page` (a layout), `hotkey` (records a key combination), `steps` (a list of actions, as in Multi Action), `look` (a saved look), `image` (a picture the user uploads) and `sound` (a sound the user uploads, saved as `{url, name}`; its `url` can go straight into an [alert](#alerts)'s `sound`).

Any field can have `help`, `placeholder` and `default`, and:

| | |
|---|---|
| `suggest = true` | a text field that offers what the plugin answers to `suggest` |
| `only = { mode = ["set"] }` | shown while another field has one of these values |
| `solo = true` | hidden when the action is a step in a scene or Multi Action |
| `optionsFrom = "/p/<plugin>/<path>"` | plugin settings only: a `select` filled from that [address](#web-addresses), which answers `{"options": [{value, label}]}` |
| `type = "checklist"`, `from = "/p/<plugin>/<path>"` | plugin settings only: things to tick from the list that address answers (with a `note` to show, if any). Saved as `[{value, label}]` |
| `type = "levels"`, `levels = 5` | plugin settings only: a level from 1 to `levels` for each of the `options` (`{value, label, help, level}`, where `level` is the default). Saved as `{value: level}`; missing until the user changes one |
| `"@alert-looks"` in `options` | every way an alert can look, theme packs' included. In `only`, any of them |
| `"@dancers"` in `options` | every dancer for the Lyrics key |

## Messages

Each message is one JSON object on one line. Phosphor writes to your **stdin**; you write to **stdout**. **Flush after every message.** What you print to **stderr** goes to Phosphor's log.

A plugin that lists its actions in `plugin.toml` can be as simple as: read lines, answer every `press` with `done`.

### From Phosphor

| type | with | |
|---|---|---|
| `start` | `plugin`, `settings`, `dataDir`, `version`, `port`, `debug`, `status`, `keys`, `alertLooks` | always first |
| `settings` | `settings` | the plugin's settings changed |
| `press` | `id`, `action`, `key`, `keyData`, `settings`, `size` `[w, h]`, `device`, `quiet` | answer with `done` and the same `id` |
| `value` | the same, and `value` (0 to 100) | answer with `done` |
| `mount` | `action`, `key`, `keyData`, `settings`, `size`, `mount` | a live key is in use: keep it up to date |
| `unmount` | `key`, `mount` | it isn't any more |
| `suggest` | `id`, `action`, `field`, `settings` | answer with `options` within 5 s |
| `stop` | | tidy up and exit within 2.5 s. Stdin closes too |
| `topic` | `topic`, `value` | see [Topics](#topics) |
| `followers` | `topic`, `count` | how many follow a topic of yours |
| `route` | `id`, `path`, `query`, `body`, `public` | see [Web addresses](#web-addresses) |
| `capture` | `id` | see `ready` |
| `status`, `keys` | the same name | only if asked for in `ready` |
| `alert-gone` | `id` | a `done` alert of yours was dismissed |
| `alert-looks` | `looks` | theme packs changed. The alert looks there are, each with how much of the screen it takes (1 to 3), as in `start`'s `alertLooks` |
| `result` | `id`, and `value` or `error` | the answer to a question of yours |

`action` is the short id (`dice`). `key` is the key's id, `keyData` the whole key as saved. `device` is the deck that pressed. `quiet` means the press is one step of a scene or Multi Action, so the key isn't yours to draw on. Skip types you don't know: there may be more later.

A press can come from a tap, a long press, a double tap or a toggle. You don't need to care which.

### To Phosphor

| type | with | |
|---|---|---|
| `done` | `id`, and any of `error`, `toast` (text, or `{message, level}`), `navigate` (a layout's id, `"back"` or `"home"`), `openUrl` | the answer to a press. `error` shows as a failed press |
| `set` | `key`, `state`, `mount` | changes [how a key looks](#how-a-key-looks). With the `mount` number it's ignored once that live key is gone |
| `frame` | `key`, `levels`, `peaks` | levels for a `bars` key, as base64 bytes. Much lighter than `set` many times a second |
| `options` | `id`, `options`: `[{value, label}]` | the answer to `suggest` or `capture` |
| `notify` | `message`, `level` (`info`, `success`, `warn`, `error`) | a message on every deck |
| `log` | `message`, `level` | |
| `key-settings` | `key`, `settings` | changes some of a key's saved settings |
| `alert`, `alert-clear`, `alert-dismiss`, `alert-hide` | | see [Alerts](#alerts) |
| `publish`, `follow`, `unfollow` | | see [Topics](#topics) |
| `response` | `id`, `status`, `contentType`, `body`, `cache`, `error` | the answer to `route` |
| `broadcast` | `message` | sends a message to the page of every deck |
| `device` | `device`, `message` | the same, for one deck |

**`ready`** says what else the plugin does. It's optional, unless `plugin.toml` lists no actions (then it has 15 s to say it). Send it again when something changes.

| | |
|---|---|
| `actions` | used instead of the ones in `plugin.toml` |
| `routes`, `publicRoutes` | its [web addresses](#web-addresses) |
| `wants` | `["status", "keys"]`: be told when these change |
| `timeout` | seconds a press may take (30 if left out, 0 for as long as it needs) |
| `capture` | true: it answers `capture` with how its things are set up now, so scenes can save them: `[{id, label, detail, on, steps}]` |

`status` is `{watched, devices, visualizer, beat, accent, home}`: whether a deck is visible, how many are open, whether any shows the visualizer or pulses with the music, the deck's colour, and the home layout. Do less while `watched` is false. `keys` is every key that uses the plugin: `[{page: {id, name}, key}]`.

**Questions** have an `id` of your own and get a `result` with it:

| type | with | |
|---|---|---|
| `run` | `step` `{action, settings, value}`, `key`, `device` | runs another plugin's action |
| `fetch` | `plugin`, `path`, `query` | asks another plugin's address: `status`, `contentType`, `body` (base64) |
| `action-name` | `action` | what an action is called |
| `switch-look` | `look` | puts a saved look on |
| `capture-all` | | what every plugin answers to `capture` |
| `restart` | | restarts Phosphor |

### Where to keep files

In `dataDir`, also in the environment as `PHOSPHOR_DATA_DIR`. It survives updates; the plugin's own folder doesn't. `PHOSPHOR_PLUGIN_ID` is there too.

## How a key looks

`set` changes only the fields it names. `null` removes one.

| field | |
|---|---|
| `view` | `icon` (default), `text` (a big readout), `meter`, `fader`, `bars`, `media` |
| `title`, `icon` | instead of the key's own |
| `big`, `sub` | the readout and its caption. In other views `sub` is a corner label |
| `value` | 0 to 100, for `meter` and `fader` |
| `history` | numbers from 0 to 100, a small graph on a `meter` |
| `active` | lit |
| `alert` | flashing red |
| `badge` | a counter in the corner |
| `led` | a blinking light in the corner: `green`, `red`, `amber`, `accent` or a CSS colour |
| `bg`, `fg` | colours |
| `image`, `dim` | a picture behind the key, darkened if you like, in the deck's album-art style |
| `bars`, `peaks`, `barStyle` | levels for `bars`, as `bars`, `mirror`, `led` or `ascii` |

`on` is Phosphor's, for toggle keys.

## Alerts

An alert shows on every deck until it's cleared or dismissed.

```json
{"type": "alert", "alert": {"id": "tea:1", "title": "Tea", "detail": "Ready", "value": "4:00", "level": "done", "style": "spotlight"}}
{"type": "alert-clear", "id": "tea:1"}
```

The same `id` again changes the one that's up. `level` is `done`, or `warn` for a problem; a dismissed warning stays quiet until it's cleared and comes back. `style` is any alert look, or `look` to match the deck's. Let the user choose it with a `select` whose options have `"@alert-looks"`. Looks come and go with theme packs, and one that's gone shows full screen.

It can also have `image` (https), `sound` (an upload, `/uploads/…`, or the built-in `/sounds/alarm.mp3`) with `volume` and `repeat`, and `buttons`: `[{label, action, settings}]`, which run an action and dismiss the alert. `alert-dismiss` dismisses one by `id`, or all without one.

`alert-hide` keeps alerts off the decks, whichever plugin raises them:

```json
{"type": "alert-hide", "ids": {"twitch:": "events", "twitch:signed-out": null}}
```

Each name is the start of an alert's id, with the group to count it in, or `null` to show it after all; the longest that fits decides. A new list takes the place of the last one, and `{}` or your plugin stopping shows everything again. What was held back is then in Recent Alerts.

## Topics

Plugins share live values by name. The latest value is kept for whoever follows later.

```json
{"type": "publish", "topic": "now", "value": {"title": "…"}}
{"type": "follow", "topic": "media/cover"}
```

You publish under your own name: `now` from the plugin `tea` is `tea/now`. You follow by full name and get a `topic` message now and at every change. The value is `null` while the other plugin is off or has nothing.

| topic | |
|---|---|
| `media/cover` | what's playing and its cover |
| `ytmusic/now` | what YouTube Music plays |
| `visualizer/bands:<n>` | `n` levels of the sound playing, from low to high |
| `obs/state` | whether OBS is connected and streaming |
| `twitch/stream` | your stream |
| `phosphor/alerts` | the alerts that are up, the last one, and how many of each group are `hidden` |
| `alerts/dnd` | which desktop notifications Do Not Disturb hides: `{desktop, discord}` |
| `phosphor/look` | the saved look in use |
| `phosphor/sounds` | the uploaded sounds: `[{url, name, file}]`, with `file` the full path |

## Web addresses

Paths listed as `routes` in `ready` are served at `/p/<plugin>/<path>`, for decks that have entered the PIN: a picture for a key, a list for a setting. A `route` message has the `query` and, for a POST, the `body` in base64. Answer with `response`, its `body` in base64 too.

`publicRoutes` are at `/pub/<plugin>/<path>` and need **no PIN**, for things that can't enter one, such as a userscript. Check a secret of your own in every request.

## In Rust

`crates/sdk` does the talking. A plugin describes its actions and what they do:

```rust
use phosphor_sdk::{json, Action};

fn main() {
    phosphor_sdk::run(|_api| {
        vec![Action::new("hello", "Say Hello")
            .icon("i:message")
            .desc("Shows a greeting.")
            .fields(json!([{"key": "name", "label": "Name", "type": "text", "default": "world"}]))
            .on_press(|ctx| async move {
                ctx.toast(&format!("Hello {}", ctx.str("name")), "info");
                Ok(())
            })]
    });
}
```

- **`on_mount`** runs for as long as the key is in use. Loop, call `ctx.set(json!({…}))`, and wait with `ctx.pause(…)`, which also waits until a deck is visible. It's cancelled when the key goes away, so tidy up in a `Drop`.
- **`on_value`** is for faders: `ctx.value` is 0 to 100. **`on_suggest`** answers fields with `suggest`.
- **`api`** has the settings, background `task`s, `publish` and `follow`, `route`, `fetch`, an `http` client and more. **`phosphor_sdk::alerts`** has the alerts, and `alerts::options` the choices for how one looks.

`cargo doc -p phosphor-sdk --open` lists all of it.

To add one to this repository, make `plugins/extras/<id>/` with a `Cargo.toml` (package `phosphor-<id>`), a `plugin.toml` with `command = ["phosphor-<id>"]`, and `src/main.rs`. Cargo finds it by itself, and `cargo build --release` builds it with the rest. To share one on its own, put the built program in the zip next to `plugin.toml`.

## Updates

With an `update_url`, **Check updates** fetches it and expects:

```json
{ "version": "1.1.0", "download": "hello-python-1.1.0.zip", "notes": "optional" }
```

`download` can be relative to that address. If the version is newer, an **Update** button appears. It replaces the plugin's folder and starts it again. Files in `dataDir` are kept.
