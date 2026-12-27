# Making theme packs

A theme pack adds looks to Settings → Look, and the styles they are made of: key shapes, backgrounds, frames, faders, boot screens, alerts and so on. The packs that come with Phosphor are in [`themepacks/`](../themepacks) and work exactly like ones you make. There's a folder for each look, such as `themepacks/sci-fi/radar`, holding the look and the styles that go with it. Styles that several looks use are in `themepacks/shared`.

[`examples/hello-theme`](../examples/hello-theme) is a small one with a bit of everything. Copy it to start.

- [Folder](#folder)
- [pack.toml](#packtoml)
- [style.css](#stylecss)
- [pack.js](#packjs)
- [While you work on one](#while-you-work-on-one)

## Folder

```
hello-theme/
  pack.toml     what's in it (required)
  style.css     how its styles look
  pack.js       what CSS can't do: boot screens, alerts, moving backgrounds
  …             pictures, fonts
```

Only `pack.toml` is needed. A pack that combines styles there already are into new looks has nothing else.

**To install one:** Settings → Look → Theme packs → **Add or remove theme packs**, then a .zip or a link to one. Or copy the folder into `data/themepacks/` and press **Rescan**. Open decks change right away. Each pack can be turned off there. A pack you add with the same id as one that comes with Phosphor is used instead of it.

When a pack is off or gone, keys, backgrounds and so on in its styles go back to plain ones. Alerts in its looks show full screen, so none is missed.

> **`pack.js` is a program.** It runs in the page on every device that opens your deck, and can press any key. Only add packs from people you trust. A pack's files can also be read without the PIN by anyone who can reach Phosphor, so keep private things out of them.

## pack.toml

```toml
id = "hello-theme"        # lowercase letters, numbers, - and _; the same as the folder
name = "Hello Theme"
group = "My themes"       # the heading its looks go under in Settings (its name if left out)
version = "1.0.0"
author = "You"
description = "One look with file-tab keys"
order = 100               # its place among the packs (optional)
```

### Styles

`[styles]` has a list for each kind of style the pack adds:

```toml
[styles]
keyStyle = [{ value = "hello-tab", label = "File tab" }]
alert = [{ value = "hello-slip", label = "Slip across the middle", size = 3 }]
```

`value` is lowercase letters, numbers and `-`, at most 30. All packs share the names, so start yours with something of your own. `label` is what Settings shows.

| kind | what | drawn by | extra fields |
|---|---|---|---|
| `keyStyle` | the keys | CSS | |
| `bgStyle` | behind the keys | CSS or `background()` | |
| `frame` | around the keys | CSS | `pad = [least, share]`: room around the keys, as a share of a key (at least the first number, or the border setting times the second). `titleBar`: extra room on top. `sizeLabel`: the border setting's name |
| `readout` | big numbers | CSS or `readout()` | |
| `faderStyle` | sliders | CSS | |
| `pressFx` | an effect on a pressed key | `press()` | |
| `bootStyle` | the boot screen | `boot()` | |
| `alert` | alerts | `alert()` | `size`: 1 a strip along the top, 2 a corner, 3 the whole screen (required). `place = "edges"`: a size 2 that goes round the screen. `small`: the look shown while editing the deck, where a whole-screen one would be in the way |
| `idle` | the idle screen | `idle()` | `moving = true`: moves, so the battery setting applies. `help` |
| `dancer` | dances on the Lyrics key when a song has no words | `dancer()` | |

### Looks

Each `[[looks]]` is a button in Settings → Look:

```toml
[[looks]]
name = "Hello"
description = "File tabs over slow bubbles"
swatch = "#ff9de2"
[looks.theme]
accent = "#ff9de2"
keyStyle = "hello-tab"
bgStyle = "hello-bubbles"
```

`[looks.theme]` can set anything Settings → Look can. The names, with what each can be, are in the default theme in [`src/store.rs`](../src/store.rs). It can use styles from other packs, but on a computer without that pack they will be plain ones. An easy way to make a look: set it up in Settings, save it, save it to a file, and copy the values from there.

### Match the look

The boot screen and alerts can be set to "Match the look". `[[match]]` says when one of yours is the match:

```toml
[[match]]
boot = "hello-count"      # or alert = "hello-slip"
order = 200               # rules are tried from the lowest; the first that fits wins
when = [{ keyStyle = "hello-tab" }, { bgStyle = "hello-bubbles", grain = { min = 30 } }]
```

A rule fits when any table in `when` fits. A table fits when everything in it is true: a value, one of a list (`["a", "b"]`), or a number that is at least `min`.

## style.css

It's added to the page after Phosphor's own style sheet. The look on screen is in attributes on `<html>`:

| | |
|---|---|
| `data-keys`, `data-bg`, `data-readout` | the key, background and number style |
| `data-press` | invert, flash, sink or none |
| `data-light="on"` | a light screen colour |
| `data-saver="on"` | the battery saver: hold still |

The frame is a class on the box around the keys: `.device.frame-<name>`. The fader style is a class on fader keys: `.fs-<name>`. `var(--u)` is the size of one key and `var(--pad)` the room around the keys, as a share of it.

Useful variables: `--accent` and `--accent2` (main and highlight colours), `--on-accent` (text on the accent), `--bg` (screen), `--key` (keys), `--ktx` (key text, when it has a colour of its own), `--r` (corner radius), `--glow`, `--scan`, `--grain` and `--fringe` (0 to 1), `--kfont`, `--nfont` and `--sfont` (key, number and status line fonts), `--mono`.

Keys are `.key`, with `.blank` for empty ones, `.on` when lit and `.down` under a finger. To draw your key style in the small pictures in Settings, style `.pk-mini.pk-<keyStyle>` and `.pk-mini.pk-bg-<bgStyle>`. Their colours are `--pb` (screen), `--pk` (keys), `--pa`, `--pa2` and `--pt` (text).

Pictures: `url("star.svg")` is relative to the pack. Start class and animation names with something of your own, since every pack is on the same page.

Phosphor stops the usual animations with the battery saver on and for devices that ask for less motion. Check yours do too.

## pack.js

```js
export default function pack({ h, background, boot, alert }) {
  background('hello-bubbles', { … });
}
```

It gets everything it can use as an argument and imports nothing from Phosphor. It runs once when the page loads, or when the pack is turned on.

### Drawing styles

| call | |
|---|---|
| `background(name, { every, setup, draw })` | `setup(ctx, width, height)` returns anything you want to keep. `draw(ctx, width, height, theme, kept)` runs every `every` ms (80 if left out). It holds still when it should by itself |
| `boot(name, (facts) => ({ body, steps, clear }))` | `body`: elements to show, in a `div.boot-<name>`. `steps`: `[[ms to wait, fn], …]`, then it's over. `clear()` runs at the end, or when it's skipped. Keep it to a few seconds |
| `alert(name, draw)` | size 1 and 2: `draw(alert, onDismiss)`. Size 3 and edges: `draw(list, onDismiss)` with every alert waiting; show the first. Returns an element |
| `press(name, (key, event) => …)` | runs when a key is pressed. Use `pressLayer` |
| `readout(name, { draw, flips })` | `draw(element, text, before)` draws a number in place of its text. With `flips: true`, `before` is what it said last |
| `idle(name, ({ still }) => ({ behind, above, start }))` | elements behind and above the clock; `start()` runs when they're on screen |
| `dancer(name, () => element)` | |
| `vars((theme) => ({ '--x': … }))` | CSS variables worked out from the theme |

If one of them fails, Phosphor shows a plain one instead.

An alert has `id`, `title`, `detail`, `value` (a short readout, may be empty), `level` (`warn` or `done`), and maybe `image` and `buttons`. Titles come from outside (a stream's title, for example): put them in as text, never as HTML, and let long ones wrap.

`facts` for a boot screen has `version`, `host`, `plugins` (names that work) and `bad` (names that don't).

### Tools

| | |
|---|---|
| `h('div.box', { onClick, style, title }, ...children)` | makes an element |
| `file('star.svg')` | the address of a file in the pack |
| `theme()`, `deck()` | the theme on screen, and the whole deck |
| `calm()` | true when things should hold still |
| `hexColor(v)` | the colour if it's a valid `#rrggbb` |
| `lum('#rrggbb')` | how bright a colour is, 0 to 1 |
| `hhmm()` | the time |
| `pressLayer(name, key, event, { rounded, inside, ms })` | an `i.fx.fx-<name>` over the key, with the finger's place in `--fx-x` and `--fx-y`. `rounded`: with the key's corners. `inside`: cut off at its edges. Gone after `ms` (700) |
| `units(facts)`, `LOGO` | the plugins as `[name, works]`, and the logo in block letters |
| `btnRow(alert, onDismiss, class)` | an alert's own buttons and Dismiss, in a row |
| `acts(alert, onDismiss, tag)`, `dismissBtn(alert, onDismiss, tag, text)` | the same, one by one |
| `pfp(alert, class)` | its picture, or nothing |
| `kicker(alert)`, `countOf(list)` | "Timer", "Twitch"…, and "1 of 3" |
| `banner`, `full`, `cells`, `kindOf` | Phosphor's own banner and full-screen alert, the wall of warning cells, and an alert's id without the preview part |

Every alert needs a way to dismiss it, and its own buttons.

## While you work on one

Copy or link the folder into `data/themepacks/`. After a change, press **Rescan** in Settings → Look → Theme packs: open decks load the new version. A mistake in `pack.toml` is shown in that list; one in `pack.js` is in Phosphor's log and the browser's console.

Then look at it with a light screen colour, the battery saver, a phone and big text, and try every alert: Settings → Debugging → Previews shows them.
