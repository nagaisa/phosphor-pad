//! Persistent configuration: deck size, pages, keys, theme, PIN and plugin settings.
//!
//! Everything lives in one JSON file (data/config.json), written atomically. The deck is kept as
//! plain JSON (the web app owns its shape); `normalize_deck` makes whatever comes in safe to store.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Map, Value};

pub const CONFIG_VERSION: u64 = 1;
pub const PRESETS: &[(&str, i64, i64)] = &[("mini", 3, 2), ("standard", 5, 3), ("xl", 8, 4), ("wide", 10, 4)];
const MAX_LOOKS: usize = 48;
const MAX_FOLDERS: usize = 16;

/// Theme fields that make up a saved look. Must match LOOK_KEYS in web/js/looks.js.
pub const LOOK_KEYS: &[&str] = &[
    "accent", "keyColor", "background", "frame", "frameSize", "margin", "gap", "radius", "keyStyle", "press", "bgStyle",
    "brightness", "titleFont", "textScale", "iconScale", "titleFit", "scanlines", "glow", "curvature", "flicker",
    "artStyle", "caps", "numberFont", "statusFont", "offlineStyle", "offlineColor",
    "offlineClosed", "offlinePower", "offlineSleep", "bootStyle",
    "accent2", "textColor", "fringe", "grain", "rollbar", "mask", "pressFx",
    "readout", "beatGlow", "artColor", "faderStyle", "strips",
];

/// Look settings newer than some saved looks. Must match ADDED_LATER in web/js/looks.js.
const ADDED_LATER: &[&str] = &["accent2", "textColor", "fringe", "grain", "rollbar", "mask", "pressFx", "readout", "beatGlow", "artColor", "faderStyle", "strips"];

/// Every theme setting with the value it has when a deck or saved look doesn't say.
/// What a new deck looks like is starting_theme().
pub fn default_theme() -> Value {
    json!({
        "accent": "#33ff66",     // phosphor colour
        "accent2": "",           // highlight colour: lit keys, the frame's tag ("" = the phosphor colour)
        "textColor": "",         // key text ("" = a lighter phosphor colour)
        "keyColor": "#061008",
        "background": "#020503",
        "frame": "terminal",     // terminal | none | a theme pack's
        "frameSize": 24,         // monitor bezel thickness, % of a key
        "margin": 14,            // px of space around the deck
        "keyShape": "square",    // square | fill (keys stretch to use the whole screen)
        "maxKey": 0,             // px, the biggest a key may get (0 = no limit)
        "deckAlign": "center",   // center | top: where the deck sits when there's room to spare
        "barPos": "top",         // top | bottom: the bar with the layout tabs
        "nightLook": "",         // a saved look for the night hours ("" = none)
        "nightDim": false,       // dim and warm the screen at night
        "nightFrom": "21:00",
        "nightTo": "07:00",
        "gap": 8,
        "radius": 3,
        "keyStyle": "box",       // box | plain | a theme pack's
        "press": "invert",       // invert | flash | sink | none
        "pressFx": "none",       // and an effect on top: none | a theme pack's
        "faderStyle": "console", // console (desk slider with a cap) | stripes | a theme pack's
        "strips": "off", // light strips around the deck: off | press (presses and alerts) | music (also pulse to the beat)
        "readout": "plain",      // big numbers drawn as: plain | a theme pack's
        "beatGlow": false,       // glow and background pulse with the music
        "artColor": "off",       // colours from the album art: off | accent | both
        "bgStyle": "grid",       // grid | dots | solid | ambient | a theme pack's
        "brightness": 100,
        "titleFont": "mono",     // mono | typewriter | narrow | sans | rounded | condensed | serif | system | custom:<id> | local:<family>
        "numberFont": "same",    // big numbers (clocks, meters, counters): "same" as titleFont, or any font value
        "statusFont": "mono",    // the status line at the bottom
        "fonts": [],             // uploaded fonts: [{id, name, url}]
        "statusShow": ["presses"], // status line, in order: presses | media | notify | stats | date | custom ([] = just the prompt)
        "statusMulti": "row",    // several things: row (side by side) | cycle (take turns)
        "statusCycle": 6,        // seconds each when taking turns
        "statusPrompt": "",      // the prompt name ("" = page name); {page} is replaced by it
        "statusClock": true,
        "statusPresses": true,   // with another statusShow, a press still shows for a few seconds
        "statusText": "",        // statusShow = custom
        "textScale": 100,
        "iconScale": 100,
        "titleFit": "shrink",    // shrink | scroll | wrap
        "scrollSpeed": "normal", // slow | normal | fast
        "scanlines": 35,         // 0–100
        "glow": 55,              // 0–100 phosphor bloom
        "curvature": true,       // CRT vignette and rounded glass
        "flicker": false,
        "fringe": 0,             // 0–100 colour fringing (red and blue edges)
        "grain": 0,              // 0–100 film grain
        "rollbar": false,        // a faint bar rolling down the screen
        "mask": "none",          // none | grille (aperture grille) | dots (shadow mask) | lcd (pixel grid)
        "artStyle": "dither",    // dither (colour pixels) | mono | tint | color: how cover art is drawn
        "caps": true,            // UPPERCASE titles
        "layoutTabs": true,
        "offscreen": "layout",   // which live keys keep updating: layout (layouts on some screen) | page (keys on screen) | all
        "boot": true,            // boot sequence when the deck opens
        "bootStyle": "auto",     // auto (fits the look) | terminal | quick | a theme pack's
        "offlineStyle": "alert",    // when the deck loses Phosphor: alert | caution | simple
        "offlineColor": "warning",  // warning (orange and red) | theme
        // a screen of its own when it's known why: auto | alert | caution | terminate | standby | simple
        "offlineClosed": "auto",    // Phosphor was closed
        "offlinePower": "auto",     // shut down, restarted or logged out
        "offlineSleep": "auto",
        "restartPause": 10,      // seconds between stopping and starting again
        "haptics": true,
        "showBar": true,         // the top bar (and with it the status line)
        "statusLine": true,      // the command line at the bottom
    })
}

/// How a new deck looks: plain and dark, with no tiles, effects or status line. It only uses Phosphor's own
/// styles, so it works with every theme pack off. It's also a look, themepacks/classic/plain-dark.
fn starting_theme() -> Value {
    let mut t = default_theme();
    let plain = json!({
        "accent": "#e4e6ea", "accent2": "#6ea8fe", "textColor": "#f2f3f5", "keyColor": "#121315", "background": "#121315",
        "frame": "none", "keyStyle": "plain", "bgStyle": "solid", "press": "sink", "radius": 10,
        "scanlines": 0, "glow": 0, "curvature": false, "artStyle": "color", "titleFont": "system", "statusFont": "system", "caps": false,
        "boot": false, "bootStyle": "quick", "offlineStyle": "simple", "offlineColor": "theme", "statusLine": false,
    });
    for (k, v) in plain.as_object().into_iter().flatten() {
        t[k] = v.clone();
    }
    t
}

pub fn uid(prefix: &str) -> String {
    const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let bytes: [u8; 10] = rand::random();
    let s: String = bytes.iter().map(|b| ALPHA[(*b as usize) % ALPHA.len()] as char).collect();
    format!("{prefix}{s}")
}

/// A key for the starter deck. Many arguments, so the deck below reads as a table.
#[allow(clippy::too_many_arguments)]
fn key(x: i64, y: i64, action: &str, settings: Value, w: i64, h: i64, title: &str, icon: &str) -> Value {
    json!({"id": uid("k_"), "x": x, "y": y, "w": w, "h": h, "action": action, "settings": settings,
           "title": title, "icon": icon, "style": {}})
}
fn k(x: i64, y: i64, action: &str, settings: Value) -> Value {
    key(x, y, action, settings, 1, 1, "", "")
}

pub fn default_deck() -> Value {
    let apps = uid("p_");
    let mut pages = Map::new();
    pages.insert("main".into(), json!({"id": "main", "name": "Main", "parent": null, "keys": [
        key(0, 0, "media.now-playing", json!({}), 2, 2, "", ""),
        k(2, 0, "media.previous", json!({})),
        k(3, 0, "media.play-pause", json!({})),
        k(4, 0, "media.next", json!({})),
        k(5, 0, "system.volume", json!({"mode": "down", "step": 5})),
        k(6, 0, "system.volume", json!({"mode": "up", "step": 5})),
        k(7, 0, "system.volume", json!({"mode": "mute"})),
        k(2, 1, "widgets.clock", json!({"format": "time"})),
        k(3, 1, "widgets.stat", json!({"stat": "cpu"})),
        k(4, 1, "widgets.stat", json!({"stat": "memory"})),
        k(5, 1, "system.mic-mute", json!({})),
        k(6, 1, "media.seek", json!({"seconds": -10})),
        k(7, 1, "media.seek", json!({"seconds": 10})),
        key(0, 2, "core.folder", json!({"page": apps}), 1, 1, "Apps", ""),
        key(1, 2, "system.open", json!({"target": "~"}), 1, 1, "Home", "i:folder"),
        key(2, 2, "core.open-url", json!({"url": "https://music.youtube.com", "where": "computer"}), 1, 1, "YT Music", ""),
        k(3, 2, "widgets.timer", json!({})),
        k(4, 2, "widgets.counter", json!({})),
        key(0, 3, "core.toast", json!({"message": "Hello from Phosphor"}), 1, 1, "Hello", "i:message"),
        key(1, 3, "visualizer.spectrum", json!({"style": "bars"}), 4, 1, "", ""),
        key(7, 2, "system.volume-fader", json!({}), 1, 2, "", ""),
    ]}));
    pages.insert(apps.clone(), json!({"id": apps, "name": "Apps", "parent": "main", "keys": [
        k(0, 0, "core.back", json!({})),
        key(1, 0, "system.run", json!({"command": "konsole"}), 1, 1, "Terminal", "i:terminal"),
        key(2, 0, "system.run", json!({"command": "firefox"}), 1, 1, "Firefox", "i:globe"),
        key(3, 0, "system.hotkey", json!({"keys": "print"}), 1, 1, "Screenshot", "i:camera"),
    ]}));
    json!({"cols": 8, "rows": 4, "preset": "xl", "home": "main", "theme": starting_theme(), "pages": pages})
}

fn random_pin() -> String {
    format!("{:06}", rand::random::<u32>() % 1_000_000)
}
fn random_secret() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

pub fn default_config() -> Value {
    json!({
        "version": CONFIG_VERSION,
        "auth": {"pin": random_pin(), "secret": random_secret(), "trust_local": true},
        "deck": default_deck(),
        "plugins": {},
        "welcome": "new", // the first-start guide: new | started (on some device); gone once it's done
    })
}

/// Once, after the Govee Lights and Light Show plugins were replaced by the new Govee Lights ("lights"):
/// takes their keys off the deck, and keeps which lights and how many segments for the new one.
fn drop_old_lights(data: &mut Value) {
    let old = ["govee", "lightshow"];
    if !old.iter().any(|p| data["plugins"].get(*p).is_some()) {
        return;
    }
    let was = data["plugins"]["govee"]["settings"].clone();
    for k in ["lights", "segments", "flip", "blend"] {
        if !was[k].is_null() && data["plugins"]["lights"]["settings"][k].is_null() {
            data["plugins"]["lights"]["settings"][k] = was[k].clone();
        }
    }
    if let Some(m) = data["plugins"].as_object_mut() {
        for p in old {
            m.remove(p);
        }
    }
    let gone = |k: &Value| k["action"].as_str().is_some_and(|a| a.starts_with("govee.") || a.starts_with("lightshow."));
    if let Some(pages) = data["deck"]["pages"].as_object_mut() {
        for page in pages.values_mut() {
            if let Some(keys) = page["keys"].as_array_mut() {
                keys.retain(|k| !gone(k));
            }
        }
    }
}

// ───────────────────────── normalisation ─────────────────────────

fn int(v: Option<&Value>, default: i64, lo: i64, hi: i64) -> i64 {
    let n = match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    n.unwrap_or(default).clamp(lo, hi)
}

fn s(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

fn clip(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

fn obj(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(Value::as_object).cloned().unwrap_or_default()
}

/// A second action on a key (long press / double tap): {action, settings} or null.
fn sub_action(v: Option<&Value>) -> Value {
    match s(v.and_then(|v| v.get("action"))) {
        Some(a) if !a.is_empty() => json!({"action": a, "settings": obj(v.and_then(|v| v.get("settings")))}),
        _ => Value::Null,
    }
}

/// A toggle key: how it looks while on, and an optional action that turns it off. null = not a toggle.
fn toggle(v: Option<&Value>) -> Value {
    let Some(t) = v.and_then(Value::as_object) else { return Value::Null };
    let txt = |k: &str, n: usize| clip(s(t.get(k)).unwrap_or(""), n);
    let off = sub_action(v);
    json!({"title": txt("title", 80), "icon": txt("icon", 500), "bg": txt("bg", 40), "fg": txt("fg", 40),
           "action": off["action"], "settings": off.get("settings").cloned().unwrap_or(json!({}))})
}

fn str_or(v: Option<&Value>, fallback: &str, n: usize) -> String {
    match v {
        Some(Value::String(t)) if !t.is_empty() => clip(t, n),
        Some(Value::Number(x)) => clip(&x.to_string(), n),
        _ => fallback.to_string(),
    }
}

fn theme(t: Option<&Value>) -> Value {
    let mut out = default_theme().as_object().cloned().unwrap();
    for (k, v) in obj(t) {
        out.insert(k, v);
    }
    Value::Object(out)
}

/// Saved looks, in order: a look {id, name, theme} or a folder {id, name, folder: true, looks: [...]}.
fn looks(raw: Option<&Value>) -> Value {
    let mut seen = HashSet::new();
    let (mut n_looks, mut n_folders) = (0usize, 0usize);
    let ok_id = |x: &Map<String, Value>, seen: &mut HashSet<String>| -> Option<String> {
        let id = clip(s(x.get("id"))?, 40);
        if id.is_empty() || !seen.insert(id.clone()) {
            return None;
        }
        Some(id)
    };
    let look = |v: &Value, seen: &mut HashSet<String>, n_looks: &mut usize| -> Option<Value> {
        let lk = v.as_object()?;
        if lk.get("folder").and_then(Value::as_bool).unwrap_or(false) || *n_looks >= MAX_LOOKS {
            return None;
        }
        let id = ok_id(lk, seen)?;
        *n_looks += 1;
        let th = obj(lk.get("theme"));
        let theme: Map<String, Value> = LOOK_KEYS.iter().filter_map(|k| th.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        Some(json!({"id": id, "name": str_or(lk.get("name"), "Look", 40), "theme": theme}))
    };
    let mut out = vec![];
    for item in raw.and_then(Value::as_array).cloned().unwrap_or_default() {
        let is_folder = item.get("folder").and_then(Value::as_bool).unwrap_or(false);
        if is_folder {
            let Some(o) = item.as_object() else { continue };
            if n_folders >= MAX_FOLDERS {
                continue;
            }
            let Some(id) = ok_id(o, &mut seen) else { continue };
            n_folders += 1;
            let inner: Vec<Value> = o.get("looks").and_then(Value::as_array).cloned().unwrap_or_default()
                .iter().filter_map(|x| look(x, &mut seen, &mut n_looks)).collect();
            out.push(json!({"id": id, "name": str_or(o.get("name"), "Folder", 40), "folder": true, "looks": inner}));
        } else if let Some(x) = look(&item, &mut seen, &mut n_looks) {
            out.push(x);
        }
    }
    Value::Array(out)
}

const UNSAVED: &str = "Unsaved changes";

/// Every look, folders flattened.
pub fn all_looks(deck: &Value) -> Vec<&Value> {
    deck["looks"].as_array().into_iter().flatten()
        .flat_map(|e| if e["folder"] == true { e["looks"].as_array().into_iter().flatten().collect() } else { vec![e] }).collect()
}

fn switch_look(deck: &mut Value, id: &str) -> anyhow::Result<bool> {
    let Some(target) = all_looks(deck).into_iter().find(|l| l["id"] == id).cloned() else { anyhow::bail!("That look doesn't exist any more") };
    let same = |a: &Value, b: &Value| a == b || a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| x == y);
    let wears = |l: &Value| l["theme"].as_object().into_iter().flatten().all(|(k, v)| same(&deck["theme"][k], v));
    // already wearing it, or coming from a look that's saved: nothing to lose
    let lose = !all_looks(deck).into_iter().any(wears);
    if lose {
        let theme: Map<String, Value> = LOOK_KEYS.iter().filter_map(|k| Some((k.to_string(), deck["theme"].get(*k)?.clone()))).collect();
        let n = all_looks(deck).len();
        let top = deck["looks"].as_array_mut().ok_or_else(|| anyhow::anyhow!("There are no looks"))?;
        match top.iter_mut().find(|l| l["name"] == UNSAVED && l["folder"] != true && l["id"] != id) {
            Some(l) => l["theme"] = Value::Object(theme),
            None if n >= MAX_LOOKS => anyhow::bail!("The look on screen isn't saved, and there's no room to keep it. Save it or delete a look first."),
            None => top.push(json!({"id": uid("look_"), "name": UNSAVED, "theme": theme})),
        }
    }
    // looks saved before these settings existed: plain values, not what the last look had
    let defaults = default_theme();
    for k in ADDED_LATER {
        if target["theme"].get(*k).is_none() {
            deck["theme"][*k] = defaults[*k].clone();
        }
    }
    for (k, v) in target["theme"].as_object().into_iter().flatten() {
        deck["theme"][k] = v.clone();
    }
    deck["activeLook"] = json!(id);
    Ok(lose)
}

fn look_ids(looks: &Value) -> HashSet<String> {
    let mut ids = HashSet::new();
    for item in looks.as_array().into_iter().flatten() {
        let list: Vec<&Value> = if item.get("folder").is_some() {
            item.get("looks").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default()
        } else {
            vec![item]
        };
        for l in list {
            if let Some(id) = s(l.get("id")) {
                ids.insert(id.to_string());
            }
        }
    }
    ids
}

/// Layout tabs, in order: a page id, or a folder {id, name, folder: true, pages: [ids]}. Only top-level
/// pages are layouts; layouts missing from the list are added at the end. Must match web/js/tabs.js.
fn tabs(raw: Option<&Value>, pages: &Map<String, Value>) -> Value {
    let tops: Vec<String> = pages.iter().filter(|(_, p)| p.get("parent").is_none_or(Value::is_null)).map(|(k, _)| k.clone()).collect();
    let mut seen = HashSet::new();
    let mut fids = HashSet::new();
    let mut out = vec![];
    for item in raw.and_then(Value::as_array).cloned().unwrap_or_default() {
        match &item {
            Value::String(pid) => {
                if tops.contains(pid) && seen.insert(pid.clone()) {
                    out.push(item.clone());
                }
            }
            Value::Object(o) if o.get("folder").and_then(Value::as_bool).unwrap_or(false) => {
                let Some(id) = s(o.get("id")) else { continue };
                if fids.len() >= MAX_FOLDERS || !fids.insert(id.to_string()) {
                    continue;
                }
                let inner: Vec<Value> = o.get("pages").and_then(Value::as_array).cloned().unwrap_or_default().into_iter()
                    .filter_map(|p| p.as_str().map(String::from))
                    .filter(|p| tops.contains(p) && seen.insert(p.clone()))
                    .map(Value::String).collect();
                out.push(json!({"id": clip(id, 40), "name": str_or(o.get("name"), "Folder", 40), "folder": true, "pages": inner}));
            }
            _ => {}
        }
    }
    for p in tops {
        if !seen.contains(&p) {
            out.push(Value::String(p));
        }
    }
    Value::Array(out)
}

/// Make an incoming deck safe to store: right shapes, keys inside the grid, no overlaps.
pub fn normalize_deck(deck: &Value) -> Value {
    let d = obj(Some(deck));
    let cols = int(d.get("cols"), 8, 1, 16);
    let rows = int(d.get("rows"), 4, 1, 12);
    let preset = match s(d.get("preset")) {
        Some(p) if PRESETS.iter().any(|(id, ..)| *id == p) => p.to_string(),
        _ => "custom".into(),
    };
    // Each layout (top-level page) may have its own grid size; its sub-pages use the same size.
    // Layouts without one use the deck's cols × rows.
    let raw = obj(d.get("pages"));
    let parent_of = |pid: &str| raw.get(pid).and_then(|p| p.get("parent")).and_then(Value::as_str).filter(|par| raw.contains_key(*par)).map(String::from);
    let root_of = |pid: &str| {
        let mut cur = pid.to_string();
        for _ in 0..32 {
            match parent_of(&cur) {
                Some(par) => cur = par,
                None => return cur,
            }
        }
        pid.to_string() // a loop of parents: treat the page as its own layout
    };
    let own_size = |pid: &str| -> Option<(i64, i64)> {
        let p = raw.get(pid)?.as_object()?;
        let (c, r) = (p.get("cols")?.as_i64()?, p.get("rows")?.as_i64()?);
        Some((c.clamp(1, 16), r.clamp(1, 12)))
    };
    let mut pages_out = Map::new();
    for (pid, p) in &raw {
        let Some(p) = p.as_object() else { continue };
        let is_root = root_of(pid) == *pid;
        let own = if is_root { own_size(pid) } else { None };
        let (cols, rows) = own_size(&root_of(pid)).unwrap_or((cols, rows));
        let mut taken = HashSet::new();
        let mut keys = vec![];
        for kv in p.get("keys").and_then(Value::as_array).cloned().unwrap_or_default() {
            let Some(kk) = kv.as_object() else { continue };
            // a half key fills the top or bottom half of its row (so two can share one cell)
            let half = s(kk.get("half")).filter(|h| *h == "top" || *h == "bottom");
            let w = int(kk.get("w"), 1, 1, cols);
            let h = if half.is_some() { 1 } else { int(kk.get("h"), 1, 1, rows) };
            let x = int(kk.get("x"), 0, 0, cols - 1);
            let y = int(kk.get("y"), 0, 0, rows - 1);
            if x + w > cols || y + h > rows {
                continue; // doesn't fit any more (deck got smaller)
            }
            // taken spots are half cells: (x, y, 0 = top / 1 = bottom)
            let parts: &[i64] = match half { Some("top") => &[0], Some(_) => &[1], None => &[0, 1] };
            let cells: Vec<(i64, i64, i64)> = (x..x + w)
                .flat_map(|cx| (y..y + h).flat_map(move |cy| parts.iter().map(move |pt| (cx, cy, *pt))))
                .collect();
            if cells.iter().any(|c| taken.contains(c)) {
                continue;
            }
            taken.extend(cells);
            let id = match s(kk.get("id")) {
                Some(id) if !id.is_empty() => id.to_string(),
                _ => uid("k_"),
            };
            keys.push(json!({
                "id": id, "x": x, "y": y, "w": w, "h": h,
                "action": s(kk.get("action")),
                "settings": obj(kk.get("settings")),
                "title": clip(s(kk.get("title")).unwrap_or(""), 80),
                "icon": clip(s(kk.get("icon")).unwrap_or(""), 500),
                "style": obj(kk.get("style")),
                "half": half,
                "hold": sub_action(kk.get("hold")),
                "double": sub_action(kk.get("double")),
                "toggle": toggle(kk.get("toggle")),
            }));
        }
        pages_out.insert(pid.clone(), json!({
            "id": pid,
            "name": str_or(p.get("name"), "Page", 60),
            "parent": s(p.get("parent")),
            "cols": own.map(|o| o.0), "rows": own.map(|o| o.1),
            "look": s(p.get("look")), // a layout can wear its own saved look (checked below)
            "keys": keys,
        }));
    }
    if pages_out.is_empty() {
        pages_out.insert("main".into(), json!({"id": "main", "name": "Main", "parent": null, "keys": []}));
    }
    let ids: HashSet<String> = pages_out.keys().cloned().collect();
    for p in pages_out.values_mut() {
        let orphan = s(p.get("parent")).is_some_and(|par| !ids.contains(par));
        if orphan {
            p["parent"] = Value::Null;
        }
    }
    let home = match s(d.get("home")) {
        Some(h) if ids.contains(h) => h.to_string(),
        _ => pages_out.keys().next().cloned().unwrap(),
    };
    let looks = looks(d.get("looks"));
    let known = look_ids(&looks);
    let active = s(d.get("activeLook")).filter(|a| known.contains(*a)).map(String::from);
    for p in pages_out.values_mut() {
        let keep = p["parent"].is_null() && s(p.get("look")).is_some_and(|l| known.contains(l));
        if !keep {
            p["look"] = Value::Null;
        }
    }
    let mut theme = theme(d.get("theme"));
    if s(theme.get("nightLook")).is_some_and(|l| !known.contains(l)) {
        theme["nightLook"] = json!("");
    }
    let tabs = tabs(d.get("tabs"), &pages_out);
    json!({
        "cols": cols, "rows": rows, "preset": preset, "home": home,
        "theme": theme,
        "pages": pages_out,
        "looks": looks, "activeLook": active, "tabs": tabs,
    })
}

// ───────────────────────── store ─────────────────────────

pub struct Store {
    pub file: PathBuf,
    pub data: Mutex<Value>,
    save_gen: Mutex<u64>,
}

impl Store {
    pub fn load(data_dir: &Path) -> anyhow::Result<Arc<Store>> {
        std::fs::create_dir_all(data_dir)?;
        let file = data_dir.join("config.json");
        let mut data: Option<Value> = None;
        if file.exists() {
            match std::fs::read_to_string(&file).map_err(anyhow::Error::from).and_then(|t| Ok(serde_json::from_str::<Value>(&t)?)) {
                Ok(v) if v.is_object() => data = Some(v),
                Ok(_) | Err(_) => {
                    let backup = data_dir.join(format!("config.corrupt-{}.json", chrono::Utc::now().timestamp()));
                    let _ = std::fs::copy(&file, &backup);
                    eprintln!("[config] config.json could not be read. Saved a copy to {} and started fresh.", backup.display());
                }
            }
        }
        let defaults = default_config();
        let mut data = data.unwrap_or_else(|| defaults.clone());
        data["version"] = json!(CONFIG_VERSION);
        let mut auth = defaults["auth"].as_object().cloned().unwrap();
        for (k, v) in obj(data.get("auth")) {
            auth.insert(k, v);
        }
        data["auth"] = Value::Object(auth);
        if !data["plugins"].is_object() {
            data["plugins"] = json!({});
        }
        drop_old_lights(&mut data);
        let deck = if data["deck"].is_object() { data["deck"].clone() } else { defaults["deck"].clone() };
        data["deck"] = normalize_deck(&deck);
        let store = Arc::new(Store { file, data: Mutex::new(data), save_gen: Mutex::new(0) });
        store.save_now();
        Ok(store)
    }

    pub fn deck(&self) -> Value {
        self.data.lock()["deck"].clone()
    }

    pub fn set_deck(self: &Arc<Self>, deck: &Value) -> Value {
        let d = normalize_deck(deck);
        self.data.lock()["deck"] = d.clone();
        self.save();
        d
    }

    pub fn active_look(&self) -> Option<String> {
        self.data.lock()["deck"]["activeLook"].as_str().map(String::from)
    }

    /// Switches to a saved look. If the one on screen isn't saved anywhere it's kept as "Unsaved changes",
    /// because a key press can't stop to ask. Says whether that happened.
    pub fn switch_look(self: &Arc<Self>, id: &str) -> anyhow::Result<bool> {
        let mut deck = self.deck();
        let kept = switch_look(&mut deck, id)?;
        self.set_deck(&deck);
        Ok(kept)
    }

    /// Settings → Connect → secure address: {"on": bool, "port": n}. Takes effect on restart.
    pub fn https(&self) -> (bool, u16) {
        let d = self.data.lock();
        (d["https"]["on"].as_bool().unwrap_or(false), d["https"]["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(7443))
    }
    pub fn set_https(self: &Arc<Self>, on: bool, port: u16) {
        self.data.lock()["https"] = json!({"on": on, "port": port});
        self.save();
    }

    pub fn auth(&self) -> Value {
        self.data.lock()["auth"].clone()
    }

    /// {"enabled": bool, "settings": {...}} for a plugin (created on first use).
    pub fn plugin_config(&self, pid: &str) -> Value {
        let mut data = self.data.lock();
        let plugins = data["plugins"].as_object_mut().unwrap();
        let pc = plugins.entry(pid.to_string()).or_insert_with(|| json!({"enabled": true, "settings": {}}));
        if !pc["settings"].is_object() {
            pc["settings"] = json!({});
        }
        pc.clone()
    }

    pub fn update_plugin_config(self: &Arc<Self>, pid: &str, f: impl FnOnce(&mut Value)) {
        self.plugin_config(pid);
        {
            let mut data = self.data.lock();
            f(&mut data["plugins"][pid]);
        }
        self.save();
    }

    pub fn find_key(&self, key_id: &str) -> Option<(Value, Value)> {
        let data = self.data.lock();
        for page in data["deck"]["pages"].as_object()?.values() {
            for k in page["keys"].as_array()? {
                if k["id"] == key_id {
                    return Some((page.clone(), k.clone()));
                }
            }
        }
        None
    }

    /// Save soon (coalesces bursts of edits).
    pub fn save(self: &Arc<Self>) {
        let generation = {
            let mut g = self.save_gen.lock();
            *g += 1;
            *g
        };
        let me = self.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if *me.save_gen.lock() == generation {
                        me.save_now();
                    }
                });
            }
            Err(_) => self.save_now(),
        }
    }

    pub fn save_now(&self) {
        let text = serde_json::to_string_pretty(&*self.data.lock()).unwrap_or_default();
        let tmp = self.file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &self.file)).is_err() {
            tracing::error!("could not save {}", self.file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_deck_gets_the_welcome_guide() {
        let dir = std::env::temp_dir().join(format!("phosphor-welcome-{}", std::process::id()));
        let welcome = || Store::load(&dir).unwrap().data.lock().get("welcome").cloned();
        assert_eq!(welcome(), Some(json!("new")));
        std::fs::write(dir.join("config.json"), "{}").unwrap(); // one from before there was a guide
        assert_eq!(welcome(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn switching_looks_keeps_unsaved_changes() {
        let mut d = json!({"theme": {"accent": "#111111", "glow": 1, "caps": true}, "activeLook": "a", "looks": [
            {"id": "a", "name": "A", "theme": {"accent": "#111111", "glow": 1.0}},
            {"id": "f", "name": "F", "folder": true, "looks": [{"id": "b", "name": "B", "theme": {"accent": "#222222"}}]}]});
        assert!(!switch_look(&mut d, "b").unwrap()); // "a" was saved as it is
        assert_eq!((&d["theme"]["accent"], &d["theme"]["caps"], &d["activeLook"]), (&json!("#222222"), &json!(true), &json!("b")));
        d["theme"]["accent"] = json!("#333333");
        assert!(switch_look(&mut d, "a").unwrap());
        let kept = all_looks(&d).into_iter().find(|l| l["name"] == UNSAVED).unwrap().clone();
        assert_eq!((kept["theme"]["accent"].clone(), d["theme"]["accent"].clone()), (json!("#333333"), json!("#111111")));
        d["theme"]["accent"] = json!("#444444");
        assert!(switch_look(&mut d, "b").unwrap());
        assert_eq!(all_looks(&d).len(), 3); // the same spot is used again
        assert!(switch_look(&mut d, "gone").is_err());
    }

    #[test]
    fn older_looks_get_plain_values_for_newer_settings() {
        let mut d = json!({"theme": {"accent": "#111111", "accent2": "#ff0000", "grain": 40, "mask": "lcd"}, "activeLook": "n", "looks": [
            {"id": "n", "name": "New", "theme": {"accent": "#111111", "accent2": "#ff0000", "grain": 40, "mask": "lcd"}},
            {"id": "o", "name": "Old", "theme": {"accent": "#222222"}}]});
        switch_look(&mut d, "o").unwrap();
        assert_eq!((&d["theme"]["accent2"], &d["theme"]["grain"], &d["theme"]["mask"]), (&json!(""), &json!(0), &json!("none")));
        switch_look(&mut d, "n").unwrap();
        assert_eq!((&d["theme"]["accent2"], &d["theme"]["grain"]), (&json!("#ff0000"), &json!(40)));
    }

    #[test]
    fn layouts_keep_only_looks_that_exist() {
        let d = normalize_deck(&json!({
            "pages": {"main": {"name": "Main", "look": "a"}, "sub": {"name": "Sub", "parent": "main", "look": "a"}, "x": {"name": "X", "look": "gone"}},
            "looks": [{"id": "a", "name": "A", "theme": {"accent": "#fff"}}],
            "theme": {"nightLook": "gone"}
        }));
        assert_eq!(d["pages"]["main"]["look"], json!("a"));
        assert_eq!(d["pages"]["sub"]["look"], Value::Null); // sub-pages follow their layout
        assert_eq!(d["pages"]["x"]["look"], Value::Null);
        assert_eq!(d["theme"]["nightLook"], json!(""));
    }

    #[test]
    fn old_light_keys_go_once() {
        let mut d = json!({"plugins": {"govee": {"enabled": true, "settings": {"lights": "", "segments": 14, "alerts": "flash"}}, "lightshow": {"enabled": true}, "media": {"enabled": true}},
            "deck": {"pages": {"a": {"keys": [{"id": "1", "action": "govee.power"}, {"id": "2", "action": "lightshow.show"}, {"id": "3", "action": "media.play"}]}}}});
        drop_old_lights(&mut d);
        assert_eq!(d["deck"]["pages"]["a"]["keys"], json!([{"id": "3", "action": "media.play"}]));
        assert!(d["plugins"].get("govee").is_none() && d["plugins"].get("lightshow").is_none() && d["plugins"]["media"]["enabled"] == true);
        assert_eq!(d["plugins"]["lights"]["settings"], json!({"lights": "", "segments": 14}));
        // nothing old left: nothing changes
        let before = d.clone();
        drop_old_lights(&mut d);
        assert_eq!(d, before);
    }

    #[test]
    fn normalizes_tabs_and_keys() {
        let d = normalize_deck(&json!({
            "cols": 3, "rows": 2,
            "pages": {"main": {"name": "Main", "keys": [
                {"id": "a", "x": 0, "y": 0, "w": 2}, {"id": "b", "x": 1, "y": 0}, {"id": "c", "x": 2, "y": 1, "w": 5}]},
                "sub": {"name": "Sub", "parent": "main"}, "x": {"name": "X", "parent": "gone"}},
            "tabs": ["x", {"id": "f", "folder": true, "name": "F", "pages": ["sub", "main", "x"]}, "nope"],
            "looks": [{"id": "l1", "theme": {"accent": "#fff", "junk": 1}}, {"id": "l1"}], "activeLook": "l1"
        }));
        assert_eq!(d["pages"]["main"]["keys"].as_array().unwrap().len(), 1);
        assert_eq!(d["pages"]["x"]["parent"], Value::Null);
        assert_eq!(d["tabs"], json!(["x", {"id": "f", "name": "F", "folder": true, "pages": ["main"]}]));
        assert_eq!(d["looks"], json!([{"id": "l1", "name": "Look", "theme": {"accent": "#fff"}}]));
        assert_eq!(d["activeLook"], "l1");
        assert_eq!(d["theme"]["frame"], "terminal");
    }

    #[test]
    fn layouts_have_their_own_grid_size() {
        let d = normalize_deck(&json!({
            "cols": 3, "rows": 2,
            "pages": {
                // a 10×4 layout: a key at x=8 fits here though the deck default is only 3 wide
                "big": {"name": "Big", "cols": 10, "rows": 4, "keys": [{"id": "a", "x": 8, "y": 3}]},
                // its sub-page uses the layout's size, and can't have its own
                "sub": {"name": "Sub", "parent": "big", "cols": 2, "rows": 2, "keys": [{"id": "b", "x": 9, "y": 0}]},
                // no size: the deck default (3 wide), so x=5 is pulled back inside
                "small": {"name": "Small", "keys": [{"id": "c", "x": 5, "y": 0}]},
                "huge": {"name": "Huge", "cols": 99, "rows": 99},
            }
        }));
        assert_eq!(d["pages"]["big"]["keys"].as_array().unwrap().len(), 1);
        assert_eq!((d["pages"]["big"]["cols"].as_i64(), d["pages"]["big"]["rows"].as_i64()), (Some(10), Some(4)));
        assert_eq!(d["pages"]["sub"]["keys"].as_array().unwrap().len(), 1);
        assert_eq!(d["pages"]["sub"]["cols"], Value::Null);
        assert_eq!(d["pages"]["small"]["keys"][0]["x"], 2);
        assert_eq!(d["pages"]["small"]["cols"], Value::Null);
        assert_eq!((d["pages"]["huge"]["cols"].as_i64(), d["pages"]["huge"]["rows"].as_i64()), (Some(16), Some(12)));
    }

    #[test]
    fn keys_keep_hold_double_and_toggle() {
        let d = normalize_deck(&json!({"pages": {"main": {"name": "Main", "keys": [
            {"id": "a", "x": 0, "y": 0, "action": "obs.record",
             "hold": {"action": "system.run", "settings": {"command": "x"}},
             "double": {"action": ""},
             "toggle": {"title": "REC", "bg": "#f00", "action": "obs.stop", "junk": 1}},
            {"id": "b", "x": 1, "y": 0, "toggle": "yes"},
        ]}}}));
        let k = &d["pages"]["main"]["keys"][0];
        assert_eq!(k["hold"], json!({"action": "system.run", "settings": {"command": "x"}}));
        assert_eq!(k["double"], Value::Null);
        assert_eq!(k["toggle"], json!({"title": "REC", "icon": "", "bg": "#f00", "fg": "", "action": "obs.stop", "settings": {}}));
        assert_eq!(d["pages"]["main"]["keys"][1]["toggle"], Value::Null);
    }

    #[test]
    fn half_keys_share_a_cell() {
        let d = normalize_deck(&json!({"cols": 3, "rows": 2, "pages": {"main": {"name": "Main", "keys": [
            {"id": "cpu", "x": 0, "y": 0, "half": "top", "h": 2},
            {"id": "ram", "x": 0, "y": 0, "half": "bottom"},
            {"id": "clash", "x": 0, "y": 0},                  // the cell is full: dropped
            {"id": "wide", "x": 1, "y": 1, "w": 2, "half": "bottom"},
            {"id": "above", "x": 2, "y": 1, "half": "top"},   // fits over the wide one's right end
            {"id": "odd", "x": 1, "y": 0, "half": "middle"},  // not a half: a normal key
        ]}}}));
        let keys = d["pages"]["main"]["keys"].as_array().unwrap();
        let ids: Vec<&str> = keys.iter().map(|k| k["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["cpu", "ram", "wide", "above", "odd"]);
        assert_eq!((keys[0]["half"].as_str(), keys[0]["h"].as_i64()), (Some("top"), Some(1)));
        assert_eq!(keys[4]["half"], Value::Null);
    }
}
