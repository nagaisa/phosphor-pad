//! Programs, files, keyboard, volume and microphone.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};

mod keyboard;
mod keys;
#[cfg(target_os = "linux")]
mod uinput;

use keys as K;
use keyboard::Keyboard;
use phosphor_sdk::open_on_computer;
use phosphor_sdk::{run_cmd, Action, PluginApi};

const LINUX: bool = cfg!(target_os = "linux");

fn which(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

fn expand(p: &str) -> String {
    let p = p.trim();
    if let Some(rest) = p.strip_prefix('~') {
        format!("{}{rest}", std::env::var("HOME").unwrap_or_default())
    } else {
        p.to_string()
    }
}

fn key_tool(api: &PluginApi) -> String {
    let choice = api.setting_str("key_tool");
    if !choice.is_empty() && choice != "auto" {
        return choice;
    }
    #[cfg(target_os = "linux")]
    let own = uinput::allowed();
    #[cfg(not(target_os = "linux"))]
    let own = false;
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        if which("wtype") && ["sway", "hypr", "river", "wlroots"].iter().any(|d| desktop.contains(d)) {
            return "wtype".into();
        }
        if own {
            return "builtin".into();
        }
        if which("ydotool") {
            return "ydotool".into();
        }
        if which("wtype") {
            return "wtype".into();
        }
    }
    if own && !which("xdotool") { "builtin".into() } else { "xdotool".into() }
}

fn audio_tool() -> Result<&'static str> {
    if which("wpctl") {
        Ok("wpctl")
    } else if which("pactl") {
        Ok("pactl")
    } else {
        bail!("Volume control needs PipeWire (wpctl) or PulseAudio (pactl)")
    }
}

fn first_number(s: &str) -> Option<f64> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let rest = &s[start..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

async fn get_volume() -> Result<Option<(i64, bool)>> {
    if LINUX {
        if audio_tool()? == "wpctl" {
            let out = run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).await?;
            return Ok(Some(((first_number(&out).unwrap_or(0.0) * 100.0).round() as i64, out.contains("MUTED"))));
        }
        let out = run_cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"]).await?;
        let mute = run_cmd(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"]).await?;
        let pct = out.split('%').next().and_then(|s| s.rsplit(|c: char| !c.is_ascii_digit()).next()).and_then(|s| s.parse().ok()).unwrap_or(0);
        return Ok(Some((pct, mute.contains("yes"))));
    }
    if cfg!(target_os = "macos") {
        let out = run_cmd(&["osascript", "-e", "set s to get volume settings\nreturn (output volume of s as text) & \",\" & (output muted of s as text)"]).await?;
        let (v, m) = out.trim().split_once(',').unwrap_or(("0", "false"));
        return Ok(Some((v.parse().unwrap_or(0), m == "true")));
    }
    Ok(None)
}

async fn set_volume(pct: f64) -> Result<()> {
    let v = pct.round().clamp(0.0, 100.0) as i64;
    if LINUX {
        if audio_tool()? == "wpctl" {
            run_cmd(&["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{v}%")]).await?;
        } else {
            run_cmd(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{v}%")]).await?;
        }
    } else if cfg!(target_os = "macos") {
        run_cmd(&["osascript", "-e", &format!("set volume output volume {v}")]).await?;
    } else {
        let cmd = format!("$w=New-Object -ComObject WScript.Shell; 1..50|%{{$w.SendKeys([char]174)}}; 1..{}|%{{$w.SendKeys([char]175)}}", (v / 2).max(1));
        run_cmd(&["powershell", "-NoProfile", "-Command", &cmd]).await?;
    }
    Ok(())
}

async fn mic_muted() -> Result<Option<bool>> {
    if !LINUX {
        return Ok(None);
    }
    Ok(Some(if audio_tool()? == "wpctl" {
        run_cmd(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"]).await?.contains("MUTED")
    } else {
        run_cmd(&["pactl", "get-source-mute", "@DEFAULT_SOURCE@"]).await?.contains("yes")
    }))
}

/// For scenes: the volume and the microphone.
async fn capture() -> Vec<Value> {
    let mut parts = vec![];
    // on an Arctis headset the default output is one of its channels, which are captured by themselves
    let channel = run_cmd(&["pactl", "get-default-sink"]).await.is_ok_and(|s| s.starts_with("Arctis_"));
    if let (false, Ok(Some((vol, muted)))) = (channel, get_volume().await) {
        parts.push(json!({"id": "volume", "label": "Volume", "detail": format!("{vol}%{}", if muted { ", muted" } else { "" }), "on": true, "steps": [
            {"action": "system.volume", "settings": {"mode": "set", "step": vol}}, {"action": "system.volume", "settings": {"mode": if muted { "mute_on" } else { "mute_off" }}}]}));
    }
    if let Ok(Some(muted)) = mic_muted().await {
        // never ticked by itself: a scene shouldn't turn a microphone on without being asked to
        parts.push(json!({"id": "mic", "label": "Microphone", "detail": if muted { "Muted" } else { "On" }, "on": false,
            "steps": [{"action": "system.mic-mute", "settings": {"mode": if muted { "on" } else { "off" }}}]}));
    }
    parts
}

/// Keys showing the volume: key id → "fader" | "mute" | "level".
type VolumeKeys = Arc<Mutex<HashMap<String, &'static str>>>;

async fn refresh_volume(api: &PluginApi, keys: &VolumeKeys) {
    let Ok(Some((vol, muted))) = get_volume().await else { return };
    let list: Vec<(String, &str)> = keys.lock().iter().map(|(k, v)| (k.clone(), *v)).collect();
    for (kid, kind) in list {
        let patch = match kind {
            "fader" => json!({"value": vol, "sub": if muted { "MUTED".to_string() } else { format!("{vol}%") }}),
            "mute" => json!({"active": if muted { json!(true) } else { Value::Null }, "icon": if muted { "i:volume-x" } else { "i:volume-2" },
                             "sub": if muted { json!("MUTED") } else { Value::Null }}),
            _ => json!({"sub": format!("{vol}%")}),
        };
        api.set_key(&kid, patch);
    }
}

// ───────────── per-app volume (PulseAudio / PipeWire-Pulse) ─────────────

#[derive(Debug, Clone, PartialEq)]
struct Stream {
    index: u32,
    app: String,
    binary: String,
    volume: i64,
    muted: bool,
}

/// Reads `pactl list sink-inputs`. The text form is used because pactl's JSON
/// output breaks on non-ASCII stream names. Streams without an application
/// name (filters, virtual devices) are left out.
fn parse_sink_inputs(text: &str) -> Vec<Stream> {
    let mut out = Vec::new();
    let mut cur: Option<Stream> = None;
    let unquote = |v: &str| v.trim().trim_matches('"').to_string();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Sink Input #") {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = rest.trim().parse().ok().map(|index| Stream { index, app: String::new(), binary: String::new(), volume: 0, muted: false });
            continue;
        }
        let Some(s) = cur.as_mut() else { continue };
        if let Some(v) = t.strip_prefix("Mute:") {
            s.muted = v.trim() == "yes";
        } else if let Some(v) = t.strip_prefix("Volume:") {
            // "front-left: 65536 /  100% / 0.00 dB, front-right: …" → the loudest channel
            s.volume = v.split('/').filter_map(|p| p.trim().strip_suffix('%')).filter_map(|n| n.trim().parse::<i64>().ok()).max().unwrap_or(0);
        } else if let Some(v) = t.strip_prefix("application.name =") {
            s.app = unquote(v);
        } else if let Some(v) = t.strip_prefix("application.process.binary =") {
            s.binary = unquote(v);
        }
    }
    out.extend(cur);
    out.retain(|s| !s.app.is_empty());
    out
}

async fn app_streams() -> Result<Vec<Stream>> {
    if !LINUX || !which("pactl") {
        bail!("Per-app volume needs pactl (PulseAudio or PipeWire)");
    }
    Ok(parse_sink_inputs(&run_cmd(&["pactl", "list", "sink-inputs"]).await?))
}

fn app_matches(s: &Stream, want: &str) -> bool {
    let w = want.trim();
    !w.is_empty() && (s.app.eq_ignore_ascii_case(w) || s.binary.eq_ignore_ascii_case(w))
}

async fn app_names() -> Vec<Value> {
    let mut names: Vec<String> = app_streams().await.unwrap_or_default().into_iter().map(|s| s.app).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names.into_iter().map(Value::String).collect()
}

async fn app_suggest(field: String, _settings: Value) -> Vec<Value> {
    if field == "app" { app_names().await } else { vec![] }
}

/// Keys showing an app's volume: key id → (app name, "fader" | "mute").
type AppKeys = Arc<Mutex<HashMap<String, (String, &'static str)>>>;

async fn refresh_apps(api: &PluginApi, keys: &AppKeys) {
    let list: Vec<(String, String, &str)> = keys.lock().iter().map(|(k, (a, kind))| (k.clone(), a.clone(), *kind)).collect();
    if list.is_empty() {
        return;
    }
    let streams = app_streams().await.unwrap_or_default();
    for (kid, app, kind) in list {
        let mine: Vec<&Stream> = streams.iter().filter(|s| app_matches(s, &app)).collect();
        let running = !mine.is_empty();
        let vol = mine.iter().map(|s| s.volume).max().unwrap_or(0);
        let muted = running && mine.iter().all(|s| s.muted);
        let sub = if app.trim().is_empty() { "PICK APP".to_string() } else if !running { "NOT RUNNING".into() } else if muted { "MUTED".into() } else { format!("{vol}%") };
        let patch = match kind {
            "fader" => json!({"value": vol, "sub": sub}),
            _ => json!({"active": if muted { json!(true) } else { Value::Null }, "icon": if muted { "i:volume-x" } else { "i:volume-2" },
                        "sub": sub}),
        };
        api.set_key(&kid, patch);
    }
}

struct AppRegistered(AppKeys, String);
impl Drop for AppRegistered {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

struct Registered(VolumeKeys, String);
impl Drop for Registered {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

/// The finger on a key: which deck, which key.
fn who(ctx: &phosphor_sdk::Ctx) -> String {
    format!("{} {}", ctx.client.as_ref().map_or("", |c| &c.id), ctx.key_id)
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let vkeys: VolumeKeys = Arc::default();
    {
        let (api, vkeys) = (api.clone(), vkeys.clone());
        api.clone().task(async move {
            loop {
                api.rest().await;
                if !vkeys.lock().is_empty() {
                    refresh_volume(&api, &vkeys).await;
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        });
    }
    let akeys: AppKeys = Arc::default();
    if LINUX {
        let (api, akeys) = (api.clone(), akeys.clone());
        api.clone().task(async move {
            loop {
                api.rest().await;
                refresh_apps(&api, &akeys).await;
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
        });
    }
    let kb = Keyboard::new(api.clone());
    api.task(kb.clone().run());
    let (k_hot, k_type, k_mod, k_show) = (kb.clone(), kb.clone(), kb.clone(), kb);
    let (a_af, k_af, a_am, k_am, a_mm, k_mm) = (api.clone(), akeys.clone(), api.clone(), akeys.clone(), api.clone(), akeys.clone());
    api.on_capture(capture);
    let (a_vp, v_vp, a_vm, v_vm, a_fm, v_fm) = (api.clone(), vkeys.clone(), api.clone(), vkeys.clone(), api.clone(), vkeys.clone());
    vec![
        Action::new("run", "Open App / Command").icon("i:terminal").desc("Starts a program or runs a shell command on the host computer.")
            .fields(json!([
                {"key": "command", "label": "Command", "type": "textarea", "placeholder": "e.g. firefox --new-window"},
                {"key": "cwd", "label": "Folder", "type": "text", "placeholder": "~"},
                {"key": "show_output", "label": "Show output as a message", "type": "toggle", "default": false},
            ]))
            .on_press(|ctx| async move {
                let cmd = ctx.str("command").trim().to_string();
                if cmd.is_empty() {
                    bail!("No command set");
                }
                let cwd_s = ctx.str("cwd");
                let cwd = expand(if cwd_s.is_empty() { "~" } else { &cwd_s });
                let shell: (&str, &str) = if cfg!(target_os = "windows") { ("cmd", "/C") } else { ("sh", "-c") };
                if !ctx.bool("show_output", false) {
                    let mut c = std::process::Command::new(shell.0);
                    c.args([shell.1, &cmd]).current_dir(&cwd).stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::CommandExt;
                        c.process_group(0);
                    }
                    let mut child = c.spawn()?;
                    std::thread::spawn(move || { let _ = child.wait(); });
                    return Ok(());
                }
                let out = tokio::time::timeout(Duration::from_secs(60),
                    tokio::process::Command::new(shell.0).args([shell.1, &cmd]).current_dir(&cwd).kill_on_drop(true).output()).await
                    .map_err(|_| anyhow!("The command took longer than a minute"))??;
                let mut text = String::from_utf8_lossy(&out.stdout).to_string();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                let text: String = text.trim().chars().take(500).collect();
                let msg = if text.is_empty() { format!("Exited with {}", out.status.code().unwrap_or(-1)) } else { text };
                ctx.toast(&msg, if out.status.success() { "success" } else { "error" });
                Ok(())
            }),
        Action::new("open", "Open File / Folder").icon("i:folder-open").desc("Opens a file, folder or link with its default app.")
            .fields(json!([{"key": "target", "label": "Path", "type": "text", "placeholder": "~/Videos"}]))
            .on_press(|ctx| async move {
                let target = expand(&ctx.str("target"));
                if target.is_empty() {
                    bail!("Nothing to open");
                }
                let is_url = target.split_once("://").is_some_and(|(s, _)| s.chars().all(|c| c.is_ascii_lowercase()));
                if !is_url && !std::path::Path::new(&target).exists() {
                    bail!("{target} does not exist");
                }
                open_on_computer(&target)
            }),
        Action::new("hotkey", "Hotkey").icon("i:keyboard").desc("Presses a key combination on the host computer.")
            .fields(json!([{"key": "keys", "label": "Keys", "type": "hotkey", "placeholder": "ctrl+shift+m",
                            "help": "Join keys with +: ctrl, shift, alt, super, enter, esc, tab, space, up, f1…f24, print, kp0…kp9 (numpad)."},
                           {"key": "hold", "label": "Stay down while held", "type": "toggle", "default": false,
                            "help": "Like a key on a keyboard: down until you let go. It repeats, and works for push to talk. Not with wtype, macOS or Windows, or on a key with a long press, double tap or toggle."}]))
            .momentary_when("hold")
            .on_press(move |ctx| {
                let kb = k_hot.clone();
                async move {
                    let keys = ctx.str("keys");
                    match ctx.str("_press").as_str() {
                        "down" => kb.hold(&keys, &who(&ctx)).await,
                        "up" => kb.let_go(&who(&ctx)).await,
                        _ => kb.tap(&keys).await,
                    }
                }
            }),
        Action::new("modifier", "Modifier Key").icon("i:keyboard").desc("Ctrl, Shift, Alt or Super for your Hotkey keys: hold it, or tap it for the next one.")
            .fields(json!([
                {"key": "mod", "label": "Key", "type": "select", "default": "ctrl", "options": [
                    {"value": "ctrl", "label": "Ctrl"}, {"value": "shift", "label": "Shift"}, {"value": "alt", "label": "Alt"}, {"value": "super", "label": "Super (Windows key)"}]},
                {"key": "mode", "label": "Works", "type": "select", "default": "both", "options": [
                    {"value": "both", "label": "While held, or tap for the next key"}, {"value": "hold", "label": "Only while held"},
                    {"value": "next", "label": "Tap: for the next key"}, {"value": "lock", "label": "Tap: on until tapped again"}],
                 "help": "“The next key” is the next Hotkey pressed on a deck. While held or on, it also works with your real keyboard and mouse (not with wtype, macOS or Windows)."},
            ]))
            .momentary()
            .on_press(move |ctx| {
                let kb = k_mod.clone();
                async move {
                    let (m, mode, who) = (ctx.str("mod"), ctx.str("mode"), who(&ctx));
                    match ctx.str("_press").as_str() {
                        "down" => kb.mod_down(&m, &mode, &who).await,
                        "up" => kb.mod_up(&m, &mode, &who).await,
                        // no finger to follow (a Multi Action, a real keyboard)
                        _ => kb.mod_down(&m, if mode == "lock" { "lock" } else { "next" }, &who).await,
                    }
                }
            })
            .on_mount(move |ctx| {
                let kb = k_show.clone();
                async move {
                    struct Shown(Arc<Keyboard>, String);
                    impl Drop for Shown {
                        fn drop(&mut self) {
                            self.0.shown.lock().remove(&self.1);
                        }
                    }
                    let m = ctx.str("mod");
                    kb.shown.lock().insert(ctx.key_id.clone(), m.clone());
                    let _g = Shown(kb.clone(), ctx.key_id.clone());
                    ctx.set(kb.look(&m));
                    std::future::pending::<()>().await;
                    Ok(())
                }
            }),
        Action::new("type", "Text").icon("i:type").desc("Types text into whatever has focus.")
            .fields(json!([{"key": "text", "label": "Text", "type": "textarea"},
                           {"key": "enter", "label": "Press Enter after", "type": "toggle", "default": false}]))
            .on_press(move |ctx| {
                let kb = k_type.clone();
                async move {
                    let text = ctx.str("text");
                    if !text.is_empty() {
                        if cfg!(target_os = "macos") {
                            run_cmd(&["osascript", "-e", &format!("tell application \"System Events\" to keystroke \"{}\"", text.replace('"', "\\\""))]).await?;
                        } else if cfg!(target_os = "windows") {
                            let cmd = K::sendkeys(&K::win_escape(&text));
                            run_cmd(&cmd.iter().map(String::as_str).collect::<Vec<_>>()).await?;
                        } else {
                            kb.text(&text).await?;
                        }
                    }
                    if ctx.bool("enter", false) {
                        kb.tap("enter").await?;
                    }
                    Ok(())
                }
            }),
        Action::new("volume", "Volume").icon("i:volume-2").desc("Turns the volume up, down, or mutes it.")
            .fields(json!([
                {"key": "mode", "label": "Do", "type": "select", "default": "up", "options": [
                    {"value": "up", "label": "Volume up"}, {"value": "down", "label": "Volume down"},
                    {"value": "mute", "label": "Mute / unmute"}, {"value": "mute_on", "label": "Mute"}, {"value": "mute_off", "label": "Unmute"}, {"value": "set", "label": "Set to level"}]},
                {"key": "step", "label": "Amount (%)", "type": "number", "default": 5, "min": 0, "max": 100, "only": {"mode": ["up", "down", "set"]}},
            ]))
            .on_press(move |ctx| {
                let (api, vkeys) = (a_vp.clone(), v_vp.clone());
                async move {
                    let mode = ctx.str("mode");
                    let step = ctx.f64("step", 5.0);
                    if mode == "mute_on" || mode == "mute_off" {
                        let on = mode == "mute_on";
                        if cfg!(target_os = "macos") {
                            run_cmd(&["osascript", "-e", &format!("set volume output muted {on}")]).await?;
                        } else if !LINUX {
                            bail!("Windows can only switch mute on and off. Pick “Mute / unmute”.");
                        } else if audio_tool()? == "wpctl" {
                            run_cmd(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", if on { "1" } else { "0" }]).await?;
                        } else {
                            run_cmd(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", if on { "1" } else { "0" }]).await?;
                        }
                    } else if cfg!(target_os = "windows") && mode != "set" {
                        let code = match mode.as_str() { "down" => 174, "mute" => 173, _ => 175 };
                        let n = if mode == "mute" { 1 } else { ((step / 2.0).round() as i64).max(1) };
                        run_cmd(&["powershell", "-NoProfile", "-Command", &format!("$w=New-Object -ComObject WScript.Shell; 1..{n}|%{{$w.SendKeys([char]{code})}}")]).await?;
                    } else if mode == "set" {
                        set_volume(step).await?;
                    } else if mode == "mute" {
                        if cfg!(target_os = "macos") {
                            run_cmd(&["osascript", "-e", "set volume output muted not (output muted of (get volume settings))"]).await?;
                        } else if audio_tool()? == "wpctl" {
                            run_cmd(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).await?;
                        } else {
                            run_cmd(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", "toggle"]).await?;
                        }
                    } else if LINUX {
                        let sign = if mode == "down" { "-" } else { "+" };
                        if audio_tool()? == "wpctl" {
                            run_cmd(&["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &format!("{}%{sign}", step as i64)]).await?;
                        } else {
                            run_cmd(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{sign}{}%", step as i64)]).await?;
                        }
                    } else {
                        let cur = get_volume().await?.map_or(0, |v| v.0) as f64;
                        set_volume(cur + if mode == "down" { -step } else { step }).await?;
                    }
                    refresh_volume(&api, &vkeys).await;
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let (api, vkeys) = (a_vm.clone(), v_vm.clone());
                async move {
                    let mode = ctx.str("mode");
                    let icon = match mode.as_str() { "down" => "i:volume-1", "set" => "i:volume", _ => "i:volume-2" };
                    ctx.set(json!({"icon": icon}));
                    vkeys.lock().insert(ctx.key_id.clone(), if mode == "mute" { "mute" } else { "level" });
                    let _g = Registered(vkeys.clone(), ctx.key_id.clone());
                    refresh_volume(&api, &vkeys).await;
                    std::future::pending::<()>().await;
                    Ok(())
                }
            }),
        Action::new("volume-fader", "Volume Fader").icon("i:sliders")
            .desc("A fader for the system volume. Make the key tall or wide for a bigger slider.").size(1, 2)
            .on_value(|ctx| async move { set_volume(ctx.value.unwrap_or(0.0)).await })
            .on_mount(move |ctx| {
                let (api, vkeys) = (a_fm.clone(), v_fm.clone());
                async move {
                    vkeys.lock().insert(ctx.key_id.clone(), "fader");
                    let _g = Registered(vkeys.clone(), ctx.key_id.clone());
                    refresh_volume(&api, &vkeys).await;
                    std::future::pending::<()>().await;
                    Ok(())
                }
            }),
        {
            let a = Action::new("app-volume", "App Volume").icon("i:sliders").size(1, 2)
                .desc("A fader for one app's volume, like a mixer channel (Linux). Make the key tall or wide for a bigger slider.")
                .fields(json!([{"key": "app", "label": "App", "type": "text", "suggest": true, "placeholder": "e.g. Firefox",
             "help": "The app's audio name, or its program name. Pick from the list while the app is playing sound."}]))
                .on_value(move |ctx| {
                    let (api, keys) = (a_af.clone(), k_af.clone());
                    async move {
                        let app = ctx.str("app");
                        let v = ctx.value.unwrap_or(0.0).round().clamp(0.0, 100.0) as i64;
                        let streams = app_streams().await?;
                        let mine: Vec<&Stream> = streams.iter().filter(|s| app_matches(s, &app)).collect();
                        if mine.is_empty() {
                            bail!("{} isn't playing sound", if app.is_empty() { "No app set, so nothing" } else { &app });
                        }
                        for s in mine {
                            run_cmd(&["pactl", "set-sink-input-volume", &s.index.to_string(), &format!("{v}%")]).await?;
                        }
                        refresh_apps(&api, &keys).await;
                        Ok(())
                    }
                })
                .on_mount(move |ctx| {
                    let (api, keys) = (a_am.clone(), k_am.clone());
                    async move {
                        keys.lock().insert(ctx.key_id.clone(), (ctx.str("app"), "fader"));
                        let _g = AppRegistered(keys.clone(), ctx.key_id.clone());
                        refresh_apps(&api, &keys).await;
                        std::future::pending::<()>().await;
                        Ok(())
                    }
                });
            a.on_suggest_async(app_suggest)
        },
        {
            let (a_mp, k_mp) = (a_mm.clone(), k_mm.clone());
            let a = Action::new("app-mute", "App Mute").icon("i:volume-x")
                .desc("Mutes or unmutes one app (Linux). Lights up while muted.")
                .fields(json!([{"key": "app", "label": "App", "type": "text", "suggest": true, "placeholder": "e.g. Firefox",
             "help": "The app's audio name, or its program name. Pick from the list while the app is playing sound."}]))
                .on_press(move |ctx| {
                    let (api, keys) = (a_mp.clone(), k_mp.clone());
                    async move {
                        let app = ctx.str("app");
                        let streams = app_streams().await?;
                        let mine: Vec<&Stream> = streams.iter().filter(|s| app_matches(s, &app)).collect();
                        if mine.is_empty() {
                            bail!("{} isn't playing sound", if app.is_empty() { "No app set, so nothing" } else { &app });
                        }
                        let mute = if mine.iter().all(|s| s.muted) { "0" } else { "1" };
                        for s in mine {
                            run_cmd(&["pactl", "set-sink-input-mute", &s.index.to_string(), mute]).await?;
                        }
                        refresh_apps(&api, &keys).await;
                        Ok(())
                    }
                })
                .on_mount(move |ctx| {
                    let (api, keys) = (a_mm.clone(), k_mm.clone());
                    async move {
                        keys.lock().insert(ctx.key_id.clone(), (ctx.str("app"), "mute"));
                        let _g = AppRegistered(keys.clone(), ctx.key_id.clone());
                        refresh_apps(&api, &keys).await;
                        std::future::pending::<()>().await;
                        Ok(())
                    }
                });
            a.on_suggest_async(app_suggest)
        },
        Action::new("mic-mute", "Mic Mute").icon("i:mic").desc("Mutes or unmutes your default microphone. Lights up red while muted. (Linux)")
            .fields(json!([{"key": "mode", "label": "When pressed", "type": "select", "default": "toggle",
                "options": [{"value": "toggle", "label": "Mute / unmute"}, {"value": "on", "label": "Mute"}, {"value": "off", "label": "Unmute"}]}]))
            .on_press(|ctx| async move {
                if !LINUX {
                    bail!("Mic mute is Linux-only for now");
                }
                let to = match ctx.str("mode").as_str() { "on" => "1", "off" => "0", _ => "toggle" };
                if audio_tool()? == "wpctl" {
                    run_cmd(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", to]).await?;
                } else {
                    run_cmd(&["pactl", "set-source-mute", "@DEFAULT_SOURCE@", to]).await?;
                }
                paint_mic(&ctx).await;
                Ok(())
            })
            .on_mount(|ctx| async move {
                loop {
                    ctx.rest().await;
                    paint_mic(&ctx).await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_inputs_group_by_app() {
        let text = "Sink Input #10\n\tMute: no\n\tVolume: front-left: 45000 /  69% / -9 dB,   front-right: 45000 /  70% / -9 dB\n\tProperties:\n\t\tapplication.name = \"Firefox\"\n\t\tapplication.process.binary = \"firefox\"\n\n\
                    Sink Input #11\n\tMute: yes\n\tVolume: front-left: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tmedia.name = \"Sonar output\"\n\n\
                    Sink Input #12\n\tMute: yes\n\tVolume: mono: 32768 /  50% / -18 dB\n\tProperties:\n\t\tapplication.name = \"Spöt ify\"\n";
        let s = parse_sink_inputs(text);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].index, s[0].app.as_str(), s[0].volume, s[0].muted), (10, "Firefox", 70, false));
        assert_eq!((s[1].index, s[1].app.as_str(), s[1].volume, s[1].muted), (12, "Spöt ify", 50, true));
        assert!(app_matches(&s[0], "firefox") && app_matches(&s[0], "FIREFOX") && !app_matches(&s[0], ""));
    }
}

async fn paint_mic(ctx: &phosphor_sdk::Ctx) {
    match mic_muted().await.ok().flatten() {
        None => ctx.set(json!({"sub": "N/A"})),
        Some(m) => ctx.set(json!({"icon": if m { "i:mic-off" } else { "i:mic" }, "alert": if m { json!(true) } else { Value::Null },
                                  "sub": if m { "MUTED" } else { "LIVE" },
                                  "led": if m { Value::Null } else { json!("green") }})), // blinking "on air" light while live
    }
}
