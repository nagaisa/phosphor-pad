//! Soundboard: plays sound files into a virtual microphone ("Phosphor Mic"), so people in a
//! call or stream hear them along with your voice.
//!
//! Built from PulseAudio modules, which PipeWire (pipewire-pulse) supports too:
//!   phosphor_soundboard   a null sink: the mix (sounds + your voice)
//!   phosphor_mic          a virtual mic made from that mix; pick it in Discord, OBS…
//!   loopback              your real microphone (chosen in the settings) → the mix
//! Sounds are played with ffmpeg straight to the mix (and to your speakers so you hear them),
//! or with pw-play / paplay when ffmpeg isn't there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{oneshot, watch};

use phosphor_sdk::{run_cmd, Action, Ctx, Follow, PluginApi, RouteResponse};

const SINK: &str = "phosphor_soundboard";
const MIC: &str = "phosphor_mic";
/// A sound key's file choice meaning "the path typed in"
const PATH: &str = "__path";
const AUDIO_EXTS: [&str; 13] = ["mp3", "wav", "ogg", "oga", "opus", "flac", "m4a", "aac", "webm", "mka", "wma", "aif", "aiff"];
/// formats pw-play / paplay read without ffmpeg
const NATIVE_EXTS: [&str; 6] = ["wav", "ogg", "oga", "opus", "flac", "mp3"];

fn which(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

fn expand(p: &str) -> PathBuf {
    let p = p.trim();
    match p.strip_prefix('~') {
        Some(rest) => PathBuf::from(format!("{}{rest}", std::env::var("HOME").unwrap_or_default())),
        None => PathBuf::from(p),
    }
}

fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn pactl_sync(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("pactl").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `pactl list sources|sinks` → [(name, description)]
fn devices(kind: &str) -> Vec<(String, String)> {
    let text = pactl_sync(&["list", kind]).unwrap_or_default();
    let mut out = vec![];
    let mut name: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("Name:") {
            name = Some(n.trim().to_string());
        } else if let (Some(d), Some(n)) = (line.strip_prefix("Description:"), name.take()) {
            out.push((n, d.trim().to_string()));
        }
    }
    out.retain(|(n, _)| !n.starts_with("phosphor_") && !(kind == "sources" && n.ends_with(".monitor")));
    out
}

// ───────────── virtual devices ─────────────

/// The modules we loaded; unloaded (and the default mic put back) when the plugin stops.
#[derive(Default)]
struct Devices {
    sink: Option<u32>,
    remap: Option<u32>,
    loopback: Option<(u32, String)>, // module, real mic it carries
    prev_default: Option<String>,    // the default mic before we made Phosphor Mic the default
}

fn load_module(args: &[&str]) -> Result<u32> {
    let mut all = vec!["load-module"];
    all.extend_from_slice(args);
    let out = std::process::Command::new("pactl").args(&all).output()?;
    if !out.status.success() {
        bail!("pactl load-module {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().map_err(|_| anyhow!("pactl gave no module number"))
}

fn unload_module(id: u32) {
    let _ = pactl_sync(&["unload-module", &id.to_string()]);
}

/// Leftovers from a run that didn't shut down cleanly.
fn unload_stale() {
    for line in pactl_sync(&["list", "short", "modules"]).unwrap_or_default().lines() {
        let mut cols = line.split('\t');
        let (Some(id), Some(_name), args) = (cols.next(), cols.next(), cols.next().unwrap_or("")) else { continue };
        if args.contains(SINK) || args.contains(MIC) {
            let _ = pactl_sync(&["unload-module", id]);
        }
    }
}

impl Devices {
    /// Brings the devices in line with the settings. The mix and Phosphor Mic stay put (so apps
    /// using it don't lose it); only the loopback is swapped when the chosen mic changes.
    fn apply(&mut self, s: &Value, storage: &phosphor_sdk::Storage) -> Result<()> {
        if self.sink.is_none() {
            unload_stale();
            // a default left pointing at a Phosphor Mic that no longer exists (crash): put it back
            if let Some(prev) = storage.get("prev_default").as_str() {
                if pactl_sync(&["get-default-source"]).as_deref() != Some(prev) {
                    let _ = pactl_sync(&["set-default-source", prev]);
                }
                storage.set("prev_default", Value::Null);
            }
            self.sink = Some(load_module(&["module-null-sink", &format!("sink_name={SINK}"),
                "sink_properties=device.description=\"Phosphor Soundboard (mix)\""])?);
            self.remap = Some(load_module(&["module-remap-source", &format!("master={SINK}.monitor"), &format!("source_name={MIC}"),
                "source_properties=device.description=\"Phosphor Mic\""])?);
        }

        // which real mic to carry: never Phosphor Mic itself (that would feed back)
        let choice = s["mic"].as_str().unwrap_or("default").to_string();
        let real = match choice.as_str() {
            "none" => None,
            "default" => {
                let cur = pactl_sync(&["get-default-source"]).unwrap_or_default();
                if cur == MIC || cur.starts_with("phosphor_") {
                    self.prev_default.clone().or_else(|| storage.get("real_default").as_str().map(String::from))
                } else {
                    Some(cur)
                }
            }
            name => Some(name.to_string()),
        }.filter(|m| !m.is_empty() && !m.starts_with("phosphor_") && !m.starts_with(&format!("{SINK}.")));
        if let Some(r) = &real {
            storage.set("real_default", json!(r));
        }
        if self.loopback.as_ref().map(|l| &l.1) != real.as_ref() {
            if let Some((id, _)) = self.loopback.take() {
                unload_module(id);
            }
            if let Some(r) = real {
                let id = load_module(&["module-loopback", &format!("source={r}"), &format!("sink={SINK}"),
                    "latency_msec=20", "source_dont_move=true", "sink_dont_move=true"])?;
                self.loopback = Some((id, r));
            }
        }

        let want_default = s["make_default"].as_bool().unwrap_or(false);
        let cur = pactl_sync(&["get-default-source"]).unwrap_or_default();
        if want_default && cur != MIC {
            self.prev_default = Some(cur.clone());
            storage.set("prev_default", json!(cur));
            let _ = pactl_sync(&["set-default-source", MIC]);
        } else if !want_default {
            self.restore_default(storage);
        }
        Ok(())
    }

    fn restore_default(&mut self, storage: &phosphor_sdk::Storage) {
        if let Some(prev) = self.prev_default.take() {
            if pactl_sync(&["get-default-source"]).as_deref() == Some(MIC) {
                let _ = pactl_sync(&["set-default-source", &prev]);
            }
            storage.set("prev_default", Value::Null);
        }
    }
}

struct DeviceGuard(Arc<Board>);
impl Drop for DeviceGuard {
    fn drop(&mut self) {
        let mut d = self.0.devices.lock();
        d.restore_default(&self.0.api.storage);
        if let Some((id, _)) = d.loopback.take() {
            unload_module(id);
        }
        for id in [d.remap.take(), d.sink.take()].into_iter().flatten() {
            unload_module(id);
        }
        self.0.stop_all();
    }
}

// ───────────── playing ─────────────

struct Playing {
    generation: u64,
    started: Instant,
    length: Option<f64>,
    stop: Option<oneshot::Sender<()>>,
    /// Only on your speakers, not into Phosphor Mic
    preview: bool,
}

struct Board {
    api: Arc<PluginApi>,
    devices: Mutex<Devices>,
    ready: Mutex<Option<String>>, // None = mix is up; Some(why) = it isn't
    playing: Mutex<HashMap<String, Vec<Playing>>>,
    generation: AtomicU64,
    changed: watch::Sender<u64>,
    /// The sound files in the folder as last scanned, for the keys' dropdown
    sounds: Mutex<Sounds>,
    /// The sounds uploaded to Phosphor: [{url, name, file}]
    uploads: Follow,
}

/// One scan of the sounds folder. It's only scanned at start, when the folder setting changes and on Rescan.
#[derive(Default)]
struct Sounds {
    folder: PathBuf,
    files: Vec<String>,
    scanned: bool,
}

impl Board {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    fn folder(&self) -> PathBuf {
        let f = self.api.setting_str("folder");
        expand(if f.is_empty() { "~/Music/Soundboard" } else { &f })
    }

    /// Scans the folder again now; returns how many sounds it has.
    fn rescan(&self) -> usize {
        let folder = self.folder();
        let files = list_sounds(&folder);
        let n = files.len();
        *self.sounds.lock() = Sounds { folder, files, scanned: true };
        tracing::info!("soundboard: {n} sounds in the folder");
        self.emit();
        n
    }

    /// Scans if it never has, or the folder setting changed.
    fn scan_if_new_folder(&self) {
        let same = {
            let s = self.sounds.lock();
            s.scanned && s.folder == self.folder()
        };
        if !same {
            self.rescan();
        }
    }

    /// The dropdown's options: the sounds from the last scan.
    fn sound_options(&self) -> Vec<Value> {
        let s = self.sounds.lock();
        let mut out: Vec<Value> = s.files.iter().map(|f| json!({"value": f, "label": f})).collect();
        if out.is_empty() {
            out.push(json!({"value": "", "label": format!("No sounds in {} yet", s.folder.display())}));
        }
        // and the sounds uploaded for alarms and alerts
        out.extend(self.uploads.get().as_array().into_iter().flatten().map(|u| json!({"value": u["url"], "label": format!("{} (uploaded)", u["name"].as_str().unwrap_or(""))})));
        out.push(json!({"value": PATH, "label": "Another file (type its full path)"}));
        out
    }

    /// The file a key plays: one from the dropdown, or its own path.
    fn key_file(ctx: &Ctx) -> String {
        match ctx.str("file").as_str() {
            PATH => ctx.str("path"),
            f => f.to_string(),
        }
    }

    /// An uploaded sound ("/uploads/…"): what Phosphor says about it, or null.
    fn upload(&self, url: &str) -> Value {
        self.uploads.get().as_array().and_then(|all| all.iter().find(|u| u["url"] == url).cloned()).unwrap_or_default()
    }

    /// What a sound is called: its file name without the ending.
    fn name(&self, file: &str) -> String {
        let up = self.upload(file.trim());
        if up.is_null() && file.trim().starts_with("/uploads/") {
            return String::new(); // deleted
        }
        let name = up["name"].as_str().unwrap_or(file.trim());
        Path::new(name).file_stem().map(|s| s.to_string_lossy().replace(['_', '-'], " ")).unwrap_or_default()
    }

    fn resolve(&self, file: &str) -> Result<PathBuf> {
        let file = file.trim();
        if file.is_empty() {
            bail!("No sound file set");
        }
        let p = self.upload(file)["file"].as_str().map_or_else(|| expand(file), PathBuf::from);
        let p = if p.is_absolute() { p } else { self.folder().join(p) };
        if !p.is_file() {
            bail!("{} not found", p.display());
        }
        Ok(p)
    }

    fn stop_key(&self, key: &str) {
        if let Some(list) = self.playing.lock().get_mut(key) {
            for p in list.iter_mut() {
                if let Some(s) = p.stop.take() {
                    let _ = s.send(());
                }
            }
        }
    }

    fn stop_all(&self) {
        for list in self.playing.lock().values_mut() {
            for p in list.iter_mut() {
                if let Some(s) = p.stop.take() {
                    let _ = s.send(());
                }
            }
        }
    }

    fn is_playing(&self, key: &str) -> bool {
        self.playing.lock().get(key).is_some_and(|l| !l.is_empty())
    }

    /// The commands that play `file` into the mix (and the speakers).
    /// How to play `file`: into the mix and/or on the speakers; a preview only on the speakers (whatever
    /// "Also play sounds on my speakers" is set to).
    fn commands(&self, file: &Path, volume: f64, preview: bool) -> Result<Vec<Vec<String>>> {
        let s = self.api.settings();
        let to_mix = !preview && self.ready.lock().is_none();
        let monitor = preview || s["monitor"].as_bool().unwrap_or(true);
        let speakers = s["speakers"].as_str().filter(|d| !d.is_empty() && *d != "default").map(String::from);
        let mon_vol = volume * phosphor_sdk::num(&s["monitor_volume"]).unwrap_or(60.0) / 100.0;
        if !to_mix && !monitor {
            bail!("The soundboard mic isn't working: {}", self.ready.lock().clone().unwrap_or_default());
        }
        let path = file.to_string_lossy().to_string();
        let title = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if which("ffmpeg") {
            // one decoder feeding both outputs, so they stay in step
            let mut c: Vec<String> = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-vn", "-i", &path].map(String::from).to_vec();
            let out = |c: &mut Vec<String>, vol: f64, device: Option<&str>, what: &str| {
                // ffmpeg's pulse output throws away whatever is still buffered when the file ends (about 2 s by
                // default), so short sounds played nothing and longer ones lost their end. A small buffer plus
                // half a second of silence after the sound means only silence gets thrown away.
                c.extend(["-af".into(), format!("volume={vol:.3},apad=pad_dur=0.5"), "-f".into(), "pulse".into(), "-buffer_duration".into(), "150".into(),
                          "-name".into(), "Phosphor".into(),
                          "-stream_name".into(), format!("Soundboard: {title} ({what})")]);
                if let Some(d) = device {
                    c.extend(["-device".into(), d.into()]);
                }
                c.push(what.into());
            };
            if to_mix {
                out(&mut c, volume, Some(SINK), "mic");
            }
            if monitor {
                out(&mut c, mon_vol, speakers.as_deref(), "speakers");
            }
            return Ok(vec![c]);
        }
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !NATIVE_EXTS.contains(&ext.as_str()) {
            bail!("Install ffmpeg to play .{ext} files (WAV, OGG, FLAC and MP3 work without it)");
        }
        let one = |vol: f64, device: Option<&str>| -> Vec<String> {
            if which("pw-play") {
                let mut c = vec!["pw-play".to_string(), format!("--volume={vol:.3}")];
                if let Some(d) = device {
                    c.push(format!("--target={d}"));
                }
                c.push(path.clone());
                c
            } else {
                let mut c = vec!["paplay".to_string(), format!("--volume={}", (vol * 65536.0) as u32)];
                if let Some(d) = device {
                    c.push(format!("--device={d}"));
                }
                c.push(path.clone());
                c
            }
        };
        let mut cmds = vec![];
        if to_mix {
            cmds.push(one(volume, Some(SINK)));
        }
        if monitor {
            cmds.push(one(mon_vol, speakers.as_deref()));
        }
        Ok(cmds)
    }

    async fn play(self: &Arc<Self>, key: &str, file: &Path, volume: f64, preview: bool) -> Result<()> {
        let cmds = self.commands(file, volume, preview)?;
        let mut children = vec![];
        for c in &cmds {
            let child = phosphor_sdk::helper(&c[0]).args(&c[1..]).stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true).spawn()
                .map_err(|e| anyhow!("{}: {e}", c[0]))?;
            children.push(child);
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let (stop_tx, mut stop_rx) = oneshot::channel();
        self.playing.lock().entry(key.to_string()).or_default()
            .push(Playing { generation, started: Instant::now(), length: None, stop: Some(stop_tx), preview });
        self.emit();

        // how long it is, for the countdown on the key
        if which("ffprobe") {
            let (me, key, f) = (self.clone(), key.to_string(), file.to_string_lossy().to_string());
            tokio::spawn(async move {
                let out = run_cmd(&["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1", &f]).await;
                if let Some(len) = out.ok().and_then(|o| o.trim().parse::<f64>().ok()) {
                    if let Some(p) = me.playing.lock().get_mut(&key).and_then(|l| l.iter_mut().find(|p| p.generation == generation)) {
                        p.length = Some(len);
                    }
                    me.emit();
                }
            });
        }

        let (me, key) = (self.clone(), key.to_string());
        tokio::spawn(async move {
            let wait_all = async {
                let mut errors = vec![];
                for c in children.iter_mut() {
                    if let Ok(st) = c.wait().await
                        && !st.success() {
                            let mut text = String::new();
                            if let Some(mut e) = c.stderr.take() {
                                use tokio::io::AsyncReadExt;
                                let _ = e.read_to_string(&mut text).await;
                            }
                            errors.push(text.trim().lines().last().unwrap_or("").to_string());
                        }
                }
                errors
            };
            tokio::select! {
                errors = wait_all => {
                    if let Some(e) = errors.into_iter().find(|e| !e.is_empty()) {
                        tracing::warn!("soundboard: {e}");
                        me.api.notify(&format!("Soundboard: {e}"), "error");
                    }
                }
                _ = &mut stop_rx => {
                    for c in children.iter_mut() {
                        let _ = c.start_kill();
                    }
                }
            }
            if let Some(list) = me.playing.lock().get_mut(&key) {
                list.retain(|p| p.generation != generation);
            }
            me.emit();
        });
        Ok(())
    }
}

// ───────────── keeping Phosphor Mic connected ─────────────
// The session manager (WirePlumber) doesn't always honour an app asking for Phosphor Mic: Phosphor Mic is a
// remap module, which PipeWire marks as a filter, and a stream opened on it can end up on the default mic
// instead. Other tools can also move Phosphor Mic's own input onto another sink's monitor (music). So while
// the soundboard runs it looks at the graph every few seconds and puts back only what was asked for: Phosphor
// Mic fed by the mix, and each app that chose Phosphor Mic reading from it. Mutes and volumes are left alone.

/// One change to the graph: unlink or link two ports (PipeWire port ids).
#[derive(Debug, Clone, PartialEq)]
enum Fix {
    Unlink(u64, u64),
    Link(u64, u64),
}

struct Port {
    id: u64,
    node: u64,
    output: bool,
    monitor: bool,
    channel: String,
}

/// What to change in a `pw-dump` so Phosphor Mic carries the mix and every app that chose it hears it.
fn mic_fixes(dump: &Value) -> Vec<Fix> {
    let all = dump.as_array().map(Vec::as_slice).unwrap_or_default();
    fn of<'a>(all: &'a [Value], t: &'static str) -> impl Iterator<Item = &'a Value> {
        all.iter().filter(move |o| o["type"] == t)
    }
    let props = |o: &Value| o["info"]["props"].clone();
    let node_named = |name: &str| of(all, "PipeWire:Interface:Node").find(|o| props(o)["node.name"] == name).and_then(|o| o["id"].as_u64());
    let (Some(mix), Some(mic), Some(feeder)) = (node_named(SINK), node_named(MIC), node_named(&format!("input.{MIC}"))) else {
        return vec![];
    };
    let mic_serial = of(all, "PipeWire:Interface:Node").find(|o| o["id"] == mic).map(|o| props(o)["object.serial"].to_string()).unwrap_or_default();
    let ports: Vec<Port> = of(all, "PipeWire:Interface:Port").filter_map(|o| {
        let p = props(o);
        Some(Port {
            id: o["id"].as_u64()?,
            node: p["node.id"].as_u64()?,
            output: o["info"]["direction"] == "output",
            monitor: p["port.monitor"] == true,
            channel: p["audio.channel"].as_str().unwrap_or("").to_string(),
        })
    }).collect();
    let links: Vec<(u64, u64, u64, u64)> = of(all, "PipeWire:Interface:Link").filter_map(|o| {
        let i = &o["info"];
        Some((i["output-node-id"].as_u64()?, i["output-port-id"].as_u64()?, i["input-node-id"].as_u64()?, i["input-port-id"].as_u64()?))
    }).collect();
    let mut fixes = vec![];
    // `from`'s outputs (monitor ones or not) into `to`'s inputs, channel by channel (a mono input takes the left)
    let connect = |from: u64, monitor: bool, to: u64, fixes: &mut Vec<Fix>| {
        let outs: Vec<&Port> = ports.iter().filter(|p| p.node == from && p.output && p.monitor == monitor).collect();
        let wrong: Vec<Fix> = links.iter().filter(|l| l.2 == to && l.0 != from).map(|l| Fix::Unlink(l.1, l.3)).collect();
        let right = links.iter().any(|l| l.2 == to && l.0 == from);
        if right && wrong.is_empty() {
            return;
        }
        fixes.extend(wrong);
        if !right {
            for inp in ports.iter().filter(|p| p.node == to && !p.output) {
                let src = outs.iter().find(|o| o.channel == inp.channel)
                    .or_else(|| (inp.channel == "MONO").then(|| outs.iter().find(|o| o.channel == "FL")).flatten());
                if let Some(o) = src {
                    fixes.push(Fix::Link(o.id, inp.id));
                }
            }
        }
    };
    connect(mix, true, feeder, &mut fixes);
    for o in of(all, "PipeWire:Interface:Node") {
        let p = props(o);
        let target = p["target.object"].as_str().map(String::from).unwrap_or_else(|| p["target.object"].to_string());
        let Some(id) = o["id"].as_u64() else { continue };
        if p["media.class"] == "Stream/Input/Audio" && id != feeder && (target == MIC || (!mic_serial.is_empty() && mic_serial != "null" && target == mic_serial)) {
            connect(mic, false, id, &mut fixes);
        }
    }
    fixes
}

/// Looks at the graph and applies `mic_fixes`; how many changes it made.
async fn keep_mic_connected() -> usize {
    let Ok(out) = phosphor_sdk::helper("pw-dump").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().await else {
        return 0;
    };
    let Ok(dump) = serde_json::from_slice::<Value>(&out.stdout) else { return 0 };
    let fixes = mic_fixes(&dump);
    for f in &fixes {
        let args: Vec<String> = match f {
            Fix::Unlink(a, b) => vec!["-d".into(), a.to_string(), b.to_string()],
            Fix::Link(a, b) => vec![a.to_string(), b.to_string()],
        };
        let ok = phosphor_sdk::helper("pw-link").args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).status().await.is_ok_and(|s| s.success());
        tracing::info!("soundboard: Phosphor Mic connection {f:?} {}", if ok { "done" } else { "failed" });
    }
    fixes.len()
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0).ceil() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Sound files in the folder (relative paths), for the File field.
fn list_sounds(folder: &Path) -> Vec<String> {
    let mut out = vec![];
    let mut stack = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && depth < 3 {
                stack.push((p, depth + 1));
            } else if is_audio(&p)
                && let Ok(rel) = p.strip_prefix(folder) {
                    out.push(rel.to_string_lossy().to_string());
                }
            if out.len() >= 1000 {
                break;
            }
        }
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let board = Arc::new(Board { api: api.clone(), devices: Mutex::default(), ready: Mutex::new(Some("starting".into())),
        playing: Mutex::default(), generation: AtomicU64::new(1), changed: tx, sounds: Mutex::default(), uploads: api.follow("phosphor/sounds") });

    // the sounds list: scanned once now, then only when the folder setting changes or Rescan is pressed
    {
        let (b, mut rx) = (board.clone(), api.watch_settings());
        api.task(async move {
            loop {
                let b2 = b.clone();
                let _ = tokio::task::spawn_blocking(move || b2.scan_if_new_folder()).await;
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        });
    }
    {
        let b = board.clone();
        api.route("rescan", move |_q: HashMap<String, String>| {
            let b = b.clone();
            async move {
                let n = tokio::task::spawn_blocking(move || b.rescan()).await.unwrap_or(0);
                let body = json!({"ok": true, "count": n, "message": format!("Found {n} sound{}", if n == 1 { "" } else { "s" })});
                Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&body)?, cache: None })
            }
        });
    }

    // device lists for the settings
    api.route("devices", |q: HashMap<String, String>| async move {
        let out = q.get("kind").is_some_and(|k| k == "out");
        let list = tokio::task::spawn_blocking(move || devices(if out { "sinks" } else { "sources" })).await.unwrap_or_default();
        let mut opts = if out {
            vec![json!({"value": "default", "label": "Default output"})]
        } else {
            vec![json!({"value": "default", "label": "Default microphone"}), json!({"value": "none", "label": "None (only sounds)"})]
        };
        opts.extend(list.into_iter().map(|(n, d)| json!({"value": n, "label": d})));
        Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&json!({"options": opts}))?, cache: None })
    });

    // keep the virtual mic in line with the settings for as long as the plugin runs
    {
        let (b, mut rx) = (board.clone(), api.watch_settings());
        api.task(async move {
            if !cfg!(target_os = "linux") || !which("pactl") {
                *b.ready.lock() = Some("needs Linux with PipeWire or PulseAudio (pactl)".into());
                b.emit();
                std::future::pending::<()>().await;
            }
            let _ = std::fs::create_dir_all(b.folder());
            let _guard = DeviceGuard(b.clone()); // unloads everything when the plugin stops
            loop {
                let s = b.api.settings();
                let b2 = b.clone();
                let r = tokio::task::spawn_blocking(move || b2.devices.lock().apply(&s, &b2.api.storage)).await
                    .unwrap_or_else(|e| Err(anyhow!("{e}")));
                match r {
                    Ok(()) => {
                        *b.ready.lock() = None;
                        tracing::info!("soundboard: Phosphor Mic ready");
                    }
                    Err(e) => {
                        tracing::warn!("soundboard: {e:#}");
                        b.api.notify(&format!("Soundboard: couldn't set up Phosphor Mic ({e:#})"), "error");
                        *b.ready.lock() = Some(format!("{e:#}"));
                    }
                }
                b.emit();
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        });
    }

    // keep Phosphor Mic connected the way it was asked for (see keep_mic_connected)
    if cfg!(target_os = "linux") && which("pw-dump") && which("pw-link") {
        let b = board.clone();
        api.task(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                if b.ready.lock().is_none() && keep_mic_connected().await > 0 {
                    b.emit();
                }
            }
        });
    }

    let c = |x: &Arc<Board>| x.clone();
    let (p1, p2, p3, s1, s2) = (c(&board), c(&board), c(&board), c(&board), c(&board));
    vec![
        {
            let a = Action::new("play", "Play Sound").icon("i:volume-2")
                .desc("Plays a sound into Phosphor Mic (and on your speakers). Lights up while playing, with the time left.")
                .holds_when("hold_preview")
                .fields(json!([
                    {"key": "file", "label": "Sound file", "type": "select", "suggest": true, "rescan": "/p/soundboard/rescan",
                     "help": "The sounds in your sounds folder (Settings → Plugins → Soundboard), and the ones you uploaded (Settings → Sounds). MP3, WAV, OGG, FLAC, M4A…"},
                    {"key": "path", "label": "Full path", "type": "text", "placeholder": "~/Downloads/airhorn.mp3", "only": {"file": [PATH]}},
                    {"key": "volume", "label": "Volume", "type": "range", "default": 80, "min": 0, "max": 150, "unit": "%"},
                    {"key": "hold_preview", "label": "Hold to preview", "type": "toggle", "default": false,
                     "help": "A long press plays it only on your speakers, not into Phosphor Mic, so you can check it first. A tap still plays it to everyone."},
                    {"key": "again", "label": "Pressed while playing", "type": "select", "default": "stop", "options": [
                        {"value": "stop", "label": "Stop it"}, {"value": "restart", "label": "Start again"}, {"value": "overlap", "label": "Play another copy on top"}]},
                ]))
                .on_press(move |ctx| {
                    let b = p1.clone();
                    async move {
                        if !cfg!(target_os = "linux") {
                            bail!("The soundboard is Linux-only for now");
                        }
                        let key = ctx.key_id.clone();
                        if b.is_playing(&key) {
                            match ctx.str("again").as_str() {
                                "overlap" => {}
                                "restart" => b.stop_key(&key),
                                _ => {
                                    b.stop_key(&key);
                                    return Ok(());
                                }
                            }
                        }
                        let file = b.resolve(&Board::key_file(&ctx))?;
                        let preview = ctx.settings["_press"] == "hold" && ctx.settings["hold_preview"] == true;
                        b.play(&key, &file, ctx.f64("volume", 80.0) / 100.0, preview).await
                    }
                })
                .on_mount(move |ctx| {
                    let b = p2.clone();
                    async move { paint_play(&b, &ctx).await }
                });
            a.on_suggest(move |field, _settings| if field == "file" { p3.sound_options() } else { vec![] })
        },
        Action::new("stop", "Stop Sounds").icon("i:stop").desc("Stops every sound that's playing. Lights up while any is.")
            .on_press(move |_ctx| {
                let b = s1.clone();
                async move {
                    b.stop_all();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let b = s2.clone();
                async move {
                    let mut rx = b.changed.subscribe();
                    loop {
                        let n: usize = b.playing.lock().values().map(Vec::len).sum();
                        ctx.set(json!({"active": if n > 0 { json!(true) } else { Value::Null },
                                       "sub": if n > 0 { json!(format!("{n} PLAYING")) } else { Value::Null }}));
                        if rx.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                }
            }),
    ]
}

/// A sound key: its file name as the title (unless it has one), and while playing it lights
/// up with a red light and the time left.
async fn paint_play(b: &Arc<Board>, ctx: &Ctx) -> Result<()> {
    let mut rx = b.changed.subscribe();
    let file = Board::key_file(ctx);
    let titled = ctx.key["title"].as_str().is_some_and(|t| !t.is_empty());
    let mut uploads = b.uploads.watch();
    loop {
        let name = b.name(&file);
        let found = b.resolve(&file).is_ok();
        let now = b.playing.lock().get(&ctx.key_id).and_then(|l| l.last().map(|p| (p.started, p.length, p.preview)));
        let mut patch = match now {
            Some((t0, len, preview)) => {
                let el = t0.elapsed().as_secs_f64();
                let left = match len { Some(l) => clock(l - el), None => clock(el) };
                // a preview: only you hear it, so not the red "on air" light
                if preview {
                    json!({"active": true, "led": "blue", "sub": format!("PREVIEW {left}")})
                } else {
                    json!({"active": true, "led": "red", "sub": left})
                }
            }
            None => json!({"active": null, "led": null, "sub": if found { Value::Null } else if file.trim().is_empty() { json!("NO FILE") } else { json!("MISSING") }}),
        };
        patch["title"] = if titled || name.is_empty() { Value::Null } else { json!(name) };
        if let Some(why) = b.ready.lock().clone().filter(|w| w != "starting")
            && now.is_none() {
                patch["sub"] = json!("NO MIC");
                tracing::debug!("soundboard key {}: {why}", ctx.key_id);
            }
        ctx.set(patch);
        let tick = if now.is_some() { Duration::from_millis(250) } else { Duration::from_secs(5) }; // also notices new files
        tokio::select! {
            r = rx.changed() => if r.is_err() { std::future::pending::<()>().await },
            _ = uploads.changed() => {}
            _ = tokio::time::sleep(tick) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(clock(0.2), "0:01");
        assert_eq!(clock(75.0), "1:15");
        assert!(is_audio(Path::new("a/b/Air Horn.MP3")) && !is_audio(Path::new("notes.txt")));
        let dir = std::env::temp_dir().join(phosphor_sdk::uid("sb-test-"));
        std::fs::create_dir_all(dir.join("memes/deep")).unwrap();
        for f in ["b.wav", "memes/a.mp3", "memes/deep/c.ogg", "readme.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert_eq!(list_sounds(&dir), vec!["b.wav", "memes/a.mp3", "memes/deep/c.ogg"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A pw-dump with the given nodes (id, props), ports (id, node, output, monitor, channel) and links.
    fn dump(nodes: &[(u64, Value)], ports: &[(u64, u64, bool, bool, &str)], links: &[(u64, u64, u64, u64)]) -> Value {
        let mut out = vec![];
        for (id, p) in nodes {
            out.push(json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": p}}));
        }
        for (id, node, output, monitor, ch) in ports {
            out.push(json!({"id": id, "type": "PipeWire:Interface:Port", "info": {"direction": if *output { "output" } else { "input" },
                "props": {"node.id": node, "port.monitor": monitor, "audio.channel": ch}}}));
        }
        for (i, (on, op, inn, ip)) in links.iter().enumerate() {
            out.push(json!({"id": 9000 + i, "type": "PipeWire:Interface:Link", "info": {"output-node-id": on, "output-port-id": op, "input-node-id": inn, "input-port-id": ip}}));
        }
        Value::Array(out)
    }

    #[test]
    fn phosphor_mic_is_put_back_how_it_was_asked_for() {
        // as found: Phosphor Mic's input on the music (Arctis_Media), Discord (asking for Phosphor Mic) on the
        // default mic, and another app on the plain headset mic, which isn't ours to touch
        let nodes = [
            (310, json!({"node.name": "phosphor_soundboard", "media.class": "Audio/Sink"})),
            (309, json!({"node.name": "input.phosphor_mic", "media.class": "Stream/Input/Audio", "target.object": "phosphor_soundboard"})),
            (385, json!({"node.name": "phosphor_mic", "media.class": "Audio/Source", "object.serial": 32726})),
            (689, json!({"node.name": "Arctis_Media", "media.class": "Audio/Sink"})),
            (525, json!({"node.name": "effect_output.sonar-micro-eq", "media.class": "Audio/Source"})),
            (578, json!({"node.name": "vesktop", "media.class": "Stream/Input/Audio", "target.object": "phosphor_mic"})),
            (515, json!({"node.name": "vesktop", "media.class": "Stream/Input/Audio", "target.object": "alsa_input.headset"})),
            (600, json!({"node.name": "obs", "media.class": "Stream/Input/Audio", "target.object": "32726"})),
        ];
        let ports = [
            (285, 310, true, true, "FL"), (388, 310, true, true, "FR"),
            (1140, 309, false, false, "FL"), (1139, 309, false, false, "FR"),
            (338, 385, true, false, "FL"), (1141, 385, true, false, "FR"),
            (144, 689, true, true, "FL"), (162, 689, true, true, "FR"),
            (498, 525, true, false, "MONO"),
            (564, 578, false, false, "MONO"),
            (700, 515, false, false, "MONO"),
            (601, 600, false, false, "FL"), (602, 600, false, false, "FR"),
        ];
        let broken = [(689, 144, 309, 1140), (689, 162, 309, 1139), (525, 498, 578, 564), (525, 498, 515, 700)];
        let f = mic_fixes(&dump(&nodes, &ports, &broken));
        assert_eq!(f, vec![
            Fix::Unlink(144, 1140), Fix::Unlink(162, 1139), Fix::Link(285, 1140), Fix::Link(388, 1139),
            Fix::Unlink(498, 564), Fix::Link(338, 564),
            Fix::Link(338, 601), Fix::Link(1141, 602),
        ]);
        // once right, nothing to do
        let fixed = [(310, 285, 309, 1140), (310, 388, 309, 1139), (385, 338, 578, 564), (525, 498, 515, 700), (385, 338, 600, 601), (385, 1141, 600, 602)];
        assert_eq!(mic_fixes(&dump(&nodes, &ports, &fixed)), vec![]);
        // no Phosphor Mic (the soundboard isn't set up): nothing
        assert_eq!(mic_fixes(&dump(&nodes[3..], &ports, &broken)), vec![]);
    }
}
