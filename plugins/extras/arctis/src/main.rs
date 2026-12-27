//! Arctis Sound Manager: channel faders, ChatMix, headset battery, noise control and headset settings.
//!
//! Volumes are ordinary PipeWire volumes, set and read with pactl. Once a change settles, the app's own
//! `asm-cli` is asked to remember it, because the app restores channel levels whenever it rebuilds them.
//! Everything about the headset itself goes over the app's D-Bus service.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{watch, Notify};
use tokio::time::{sleep, timeout, Instant};

use phosphor_sdk::alerts::{self, Alert};
use phosphor_sdk::{num, run_cmd, Action, Ctx, PluginApi};

const BUS: &str = "name.giacomofurlan.ArctisManager.Next";
const PATH: &str = "/name/giacomofurlan/ArctisManager/Next";
/// (channel, label, sink). Aux is optional in the app; its sink is missing while it's off.
const CHANNELS: [(&str, &str, &str); 4] =
    [("game", "Game", "Arctis_Game"), ("chat", "Chat", "Arctis_Chat"), ("media", "Media", "Arctis_Media"), ("aux", "Aux", "Arctis_Aux")];
const OUTPUT_SINK: &str = "effect_input.sonar-output-eq"; // the app's "Output" channel: another device

// ───────────── audio (pactl) ─────────────

/// A sink, or a stream playing into one.
#[derive(Debug, Clone, Default, PartialEq)]
struct Node {
    index: u32,
    sink: u32, // streams only
    name: String,
    app: String,
    binary: String,
    volume: Vec<u32>, // per channel; 65536 is 100%
    muted: bool,
}

impl Node {
    fn percent(&self) -> i64 {
        percent(self.volume.iter().copied().max().unwrap_or(0) as f64)
    }
    fn is_app(&self, want: &str) -> bool {
        let w = want.trim();
        !w.is_empty() && !self.app.is_empty() && (self.app.eq_ignore_ascii_case(w) || self.binary.eq_ignore_ascii_case(w))
    }
}

fn percent(raw: f64) -> i64 {
    (raw / 655.36).round() as i64
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Audio {
    sinks: Vec<Node>,
    streams: Vec<Node>,
}

/// Reads `pactl list sinks` or `pactl list sink-inputs`. (pactl's JSON breaks on non-ASCII names.)
fn parse_nodes(text: &str) -> Vec<Node> {
    let mut out: Vec<Node> = vec![];
    let unquote = |v: &str| v.trim().trim_matches('"').to_string();
    for line in text.lines() {
        if let Some(n) = line.strip_prefix("Sink Input #").or_else(|| line.strip_prefix("Sink #")) {
            out.push(Node { index: n.trim().parse().unwrap_or(0), ..Default::default() });
            continue;
        }
        let (t, Some(n)) = (line.trim(), out.last_mut()) else { continue };
        if let Some(v) = t.strip_prefix("Name:") {
            n.name = v.trim().into();
        } else if let Some(v) = t.strip_prefix("Sink:") {
            n.sink = v.trim().parse().unwrap_or(u32::MAX);
        } else if let Some(v) = t.strip_prefix("Mute:") {
            n.muted = v.trim() == "yes";
        } else if let Some(v) = t.strip_prefix("Volume:") {
            n.volume = v.split(',').filter_map(|c| c.split('/').next()?.rsplit(':').next()?.trim().parse().ok()).collect();
        } else if let Some(v) = t.strip_prefix("node.name =") {
            n.name = unquote(v);
        } else if let Some(v) = t.strip_prefix("application.name =") {
            n.app = unquote(v);
        } else if let Some(v) = t.strip_prefix("application.process.binary =") {
            n.binary = unquote(v);
        }
    }
    out
}

async fn pactl(args: &[&str]) -> Result<String> {
    run_cmd(&[&["env", "LC_ALL=C", "pactl"], args].concat()).await
}

async fn read_audio() -> Result<Audio> {
    let (a, b) = tokio::try_join!(pactl(&["list", "sinks"]), pactl(&["list", "sink-inputs"]))?;
    Ok(Audio { sinks: parse_nodes(&a), streams: parse_nodes(&b) })
}

fn sink_of(channel: &str) -> &str {
    CHANNELS.iter().find(|c| c.0 == channel).map(|c| c.2).unwrap_or(OUTPUT_SINK)
}

fn label_of(channel: &str) -> &'static str {
    CHANNELS.iter().find(|c| c.0 == channel).map(|c| c.1).unwrap_or(if channel == "master" { "Headset" } else { "Output" })
}

// ───────────── ChatMix ─────────────
// The balance sits on the channels' inner streams, so it leaves the channel faders alone. Same scale as
// the app and the headset's dial: 0 = only the game side, 50 = both in full, 100 = only chat.

/// Level (0–100) → stream volume.
fn mix_to_raw(level: f64) -> u32 {
    let x = (level / 100.0).clamp(0.0, 1.0);
    ((x / (2.0 - x)).cbrt() * 65536.0).round() as u32
}
fn raw_to_mix(raw: u32) -> f64 {
    let gain = (raw as f64 / 65536.0).clamp(0.0, 1.0).powi(3);
    (200.0 * gain / (1.0 + gain)).round()
}
/// Position → (game side, chat) levels.
fn mix_levels(pos: f64) -> (f64, f64) {
    ((200.0 - pos * 2.0).clamp(0.0, 100.0), (pos * 2.0).clamp(0.0, 100.0))
}
fn mix_position(game: f64, chat: f64) -> f64 {
    if chat <= game { (chat / 2.0).round() } else { (100.0 - game / 2.0).round() }
}

// ───────────── shared state ─────────────

struct Arctis {
    api: Arc<PluginApi>,
    audio: watch::Sender<Audio>,
    status: watch::Sender<Value>,   // Null while the app isn't running
    settings: watch::Sender<Value>, // as GetSettings returns it
    users: watch::Sender<usize>,    // live keys; nothing is polled without any
    recheck: Notify,
    moved: Mutex<HashMap<String, u64>>, // channel → its latest volume change
}

struct User(Arc<Arctis>);
impl Drop for User {
    fn drop(&mut self) {
        self.0.users.send_modify(|n| *n -= 1);
    }
}

impl Arctis {
    async fn refresh_audio(&self) -> Result<()> {
        let now = read_audio().await?;
        self.audio.send_if_modified(|a| { let new = *a != now; if new { *a = now; } new });
        Ok(())
    }

    /// Follows volume changes made anywhere, while a key shows them.
    async fn watch_audio(self: Arc<Self>) {
        let mut users = self.users.subscribe();
        loop {
            if users.wait_for(|n| *n > 0).await.is_err() { return; }
            let _ = self.refresh_audio().await;
            let child = phosphor_sdk::helper("pactl").arg("subscribe").env("LC_ALL", "C")
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn();
            let Ok(mut child) = child else { sleep(Duration::from_secs(10)).await; continue };
            let Some(out) = child.stdout.take() else { continue };
            let mut lines = BufReader::new(out).lines();
            let mut due = Instant::now();
            loop {
                tokio::select! {
                    line = lines.next_line() => match line {
                        Ok(Some(l)) if l.contains("sink") => due = due.min(Instant::now() + Duration::from_millis(60)),
                        Ok(Some(_)) => {}
                        _ => break, // the sound server restarted
                    },
                    _ = tokio::time::sleep_until(due) => {
                        let _ = self.refresh_audio().await;
                        due = Instant::now() + Duration::from_secs(10);
                    }
                    _ = async { let _ = users.wait_for(|n| *n == 0).await; } => break,
                }
            }
            drop(child);
            sleep(Duration::from_millis(500)).await;
        }
    }

    async fn call(conn: &zbus::Connection, part: &str, method: &str) -> Value {
        let ask = async {
            let p = zbus::Proxy::new(conn, BUS, format!("{PATH}/{part}"), format!("{BUS}.{part}")).await.ok()?;
            let text: String = p.call(method, &()).await.ok()?;
            serde_json::from_str::<Value>(&text).ok()
        };
        timeout(Duration::from_secs(5), ask).await.ok().flatten().unwrap_or(Value::Null)
    }

    fn put(to: &watch::Sender<Value>, v: Value) {
        to.send_if_modified(|old| { let new = *old != v; if new { *old = v; } new });
    }

    /// Follows the headset. The app announces status changes; settings have to be asked for.
    async fn watch_headset(self: Arc<Self>) {
        loop {
            let _ = self.follow().await;
            Self::put(&self.status, Value::Null);
            Self::put(&self.settings, Value::Null);
            sleep(Duration::from_secs(5)).await;
        }
    }

    async fn follow(&self) -> zbus::Result<()> {
        let conn = zbus::Connection::session().await?;
        let status = zbus::Proxy::new(&conn, BUS, format!("{PATH}/Status"), format!("{BUS}.Status")).await?;
        let mut changes = status.receive_signal("StatusChanged").await?;
        let mut owner = status.receive_owner_changed().await?;
        let mut users = self.users.subscribe();
        let mut ticks = 0u32;
        loop {
            if ticks.is_multiple_of(12) {
                Self::put(&self.status, Self::call(&conn, "Status", "GetStatus").await);
            }
            if *users.borrow_and_update() > 0 || ticks == 0 {
                Self::put(&self.settings, Self::call(&conn, "Settings", "GetSettings").await);
            }
            tokio::select! {
                m = changes.next() => {
                    let Some(m) = m else { return Ok(()) };
                    if let Some(v) = m.body().deserialize::<String>().ok().and_then(|s| serde_json::from_str(&s).ok()) {
                        Self::put(&self.status, v);
                    }
                    ticks = 1;
                }
                o = owner.next() => {
                    if o.is_none() { return Ok(()); }
                    sleep(Duration::from_millis(500)).await; // it answers a moment after it appears
                    ticks = 0;
                }
                _ = self.recheck.notified() => { sleep(Duration::from_millis(1500)).await; ticks = 0; }
                _ = users.changed() => ticks = 0,
                _ = sleep(Duration::from_secs(5)) => ticks = ticks.wrapping_add(1),
            }
        }
    }

    // ── what's known about the headset ──

    fn running(&self) -> bool {
        !self.settings.borrow().is_null()
    }
    fn status_of(&self, group: &str, name: &str) -> Value {
        self.status.borrow()[group][name]["value"].clone()
    }
    fn headset_off(&self) -> bool {
        matches!(self.status_of("headset", "headset_power_status").as_str(), Some("offline" | "off"))
    }
    /// Which part of the settings holds this one. None when this headset doesn't have it.
    fn home_of(s: &Value, name: &str) -> Option<&'static str> {
        ["device", "general"].into_iter().find(|p| !s[*p][name].is_null())
    }
    fn setting(&self, name: &str) -> Option<i64> {
        let s = self.settings.borrow();
        let v = &s[Self::home_of(&s, name)?][name];
        v.as_i64().or_else(|| v.as_bool().map(i64::from))
    }
    fn config(&self, name: &str) -> Value {
        let s = self.settings.borrow();
        ["settings_config", "dac_settings_config"].iter().map(|c| s[*c][name].clone()).find(|c| !c.is_null()).unwrap_or(Value::Null)
    }

    async fn change(&self, name: &str, value: i64) -> Result<()> {
        if !self.running() {
            bail!("Arctis Sound Manager isn't running");
        }
        let Some(part) = Self::home_of(&self.settings.borrow(), name) else { bail!("This headset doesn't have that setting") };
        if part == "device" && self.headset_off() {
            bail!("The headset is off");
        }
        let conn = zbus::Connection::session().await?;
        let p = zbus::Proxy::new(&conn, BUS, format!("{PATH}/Settings"), format!("{BUS}.Settings")).await?;
        let ok: bool = timeout(Duration::from_secs(5), p.call("SetSetting", &(name, value.to_string()))).await
            .map_err(|_| anyhow!("Arctis Sound Manager didn't answer"))??;
        if !ok {
            bail!("Arctis Sound Manager didn't accept the change");
        }
        self.settings.send_modify(|s| s[part][name] = json!(value));
        self.recheck.notify_one();
        Ok(())
    }

    // ── volumes ──

    /// The headset's own output, behind all the channels.
    fn master_sink(&self, audio: &Audio) -> Option<String> {
        let named = self.settings.borrow()["physical_out"].as_str().unwrap_or("").to_string();
        audio.sinks.iter().find(|s| s.name == named)
            .or_else(|| audio.sinks.iter().find(|s| s.name.starts_with("alsa_output") && s.name.contains("SteelSeries_Arctis")))
            .map(|s| s.name.clone())
    }
    fn sink(&self, audio: &Audio, channel: &str) -> Option<Node> {
        let name = if channel == "master" { self.master_sink(audio)? } else { sink_of(channel).to_string() };
        audio.sinks.iter().find(|s| s.name == name).cloned()
    }
    /// The app's left/right balance, which sits on the headset's own volume.
    fn balance(&self) -> Option<(f64, f64)> {
        let s = self.settings.borrow();
        let g = &s["general"];
        let side = |k: &str| num(&g[k]).unwrap_or(100.0).clamp(0.0, 100.0) / 100.0;
        (g["output_balance_enabled"] == true).then(|| (side("output_volume_left"), side("output_volume_right")))
    }
    fn level(&self, channel: &str, n: &Node) -> i64 {
        match self.balance().filter(|b| channel == "master" && b.0.max(b.1) > 0.0) {
            Some((l, r)) => ((n.percent() as f64 / l.max(r)).round() as i64).min(100),
            None => n.percent(),
        }
    }

    async fn set_level(self: &Arc<Self>, channel: &str, pct: f64) -> Result<()> {
        let pct = pct.clamp(0.0, 100.0);
        let sink = self.sink(&self.audio.borrow(), channel).ok_or_else(|| self.missing(channel))?;
        let one = |f: f64| format!("{}%", (pct * f).round());
        match self.balance().filter(|_| channel == "master" && sink.volume.len() == 2) {
            Some((l, r)) => pactl(&["set-sink-volume", &sink.name, &one(l), &one(r)]).await?,
            None => pactl(&["set-sink-volume", &sink.name, &one(1.0)]).await?,
        };
        if channel != "master" {
            self.remember(channel);
        }
        Ok(())
    }

    fn missing(&self, channel: &str) -> anyhow::Error {
        if channel == "aux" { anyhow!("The Aux channel is off in Arctis Sound Manager") } else { anyhow!("{} isn't there. Is Arctis Sound Manager running?", label_of(channel)) }
    }

    /// Has the app save the channel's level, once it has stopped moving ("+0" saves it as it is).
    fn remember(self: &Arc<Self>, channel: &str) {
        let turn = { let mut m = self.moved.lock(); let n = m.entry(channel.into()).or_default(); *n += 1; *n };
        let (me, channel) = (self.clone(), channel.to_string());
        tokio::spawn(async move {
            sleep(Duration::from_millis(800)).await;
            if me.moved.lock().get(&channel) == Some(&turn)
                && let Err(e) = run_cmd(&["asm-cli", "volume", &channel, "+0"]).await {
                    tracing::debug!("arctis: couldn't save the {channel} level: {e:#}");
                }
        });
    }

    fn mix_sides(&self) -> Vec<String> {
        let list: Vec<String> = self.settings.borrow()["general"]["chatmix_channels"].as_array().into_iter().flatten()
            .filter_map(|v| v.as_str().map(String::from)).collect();
        if list.is_empty() { vec!["game".into()] } else { list }
    }
    fn mix(&self) -> Option<f64> {
        let audio = self.audio.borrow();
        let level = |ch: &str| { let n = format!("{}_sink_out", sink_of(ch)); audio.streams.iter().find(|s| s.name == n).map(|s| raw_to_mix(s.volume.iter().copied().max().unwrap_or(0))) };
        let sides: Vec<f64> = self.mix_sides().iter().filter_map(|c| level(c)).collect();
        if sides.is_empty() { return None; }
        Some(mix_position((sides.iter().sum::<f64>() / sides.len() as f64).round(), level("chat")?))
    }
    async fn set_mix(&self, pos: f64) -> Result<()> {
        let (game, chat) = mix_levels(pos);
        let sides = self.mix_sides();
        let streams = self.audio.borrow().streams.clone();
        let mut found = false;
        for (ch, _, sink) in CHANNELS {
            let want = mix_to_raw(if ch == "chat" { chat } else if sides.iter().any(|s| s == ch) { game } else { 100.0 });
            let name = format!("{sink}_sink_out");
            for s in streams.iter().filter(|s| s.name == name) {
                found = true;
                if s.volume.iter().any(|v| v.abs_diff(want) > 1) {
                    pactl(&["set-sink-input-volume", &s.index.to_string(), &want.to_string()]).await?;
                }
            }
        }
        if !found {
            bail!("The Arctis channels aren't there. Is Arctis Sound Manager running?");
        }
        Ok(())
    }

    /// For scenes. Nothing when the app isn't running.
    async fn capture(&self) -> Vec<Value> {
        let mut parts = vec![];
        if !self.running() || self.refresh_audio().await.is_err() {
            return parts;
        }
        let audio = self.audio.borrow().clone();
        let level = |ch: &str| self.sink(&audio, ch).map(|n| (ch.to_string(), self.level(ch, &n), n.muted));
        let part = |id: &str, label: &str, list: Vec<(String, i64, bool)>| json!({"id": id, "label": label, "on": true,
            "detail": list.iter().map(|(c, l, m)| format!("{} {l}%{}", label_of(c), if *m { " (muted)" } else { "" })).collect::<Vec<_>>().join(", "),
            "steps": list.iter().map(|(c, l, m)| json!({"action": "arctis.channel", "settings": {"channel": c, "mode": if *m { "mute_on" } else { "set_on" }, "level": l}})).collect::<Vec<_>>()});
        let channels: Vec<_> = CHANNELS.iter().filter_map(|c| level(c.0)).collect();
        if !channels.is_empty() {
            parts.push(part("arctis", "Arctis channels", channels));
        }
        if let Some(master) = level("master") {
            parts.push(part("arctis-headset", "Headset volume", vec![master]));
        }
        if let Some(pos) = self.mix() {
            parts.push(json!({"id": "chatmix", "label": "ChatMix", "on": true, "detail": if pos == 50.0 { "Even".into() } else if pos < 50.0 { format!("Game +{:.0}", 100.0 - pos * 2.0) } else { format!("Chat +{:.0}", pos * 2.0 - 100.0) },
                "steps": [{"action": "arctis.chatmix", "settings": {}, "value": pos}]}));
        }
        if let Some(n) = self.setting("noise_cancelling").and_then(|_| noise_now(self)).and_then(|n| NOISE.iter().find(|x| x.1 == n)) {
            parts.push(json!({"id": "noise", "label": "Noise control", "on": true, "detail": match n.0 { "on" => "Noise cancelling (ANC)", "transparent" => "Transparent", _ => "Off" },
                "steps": [{"action": "arctis.noise", "settings": {"mode": n.0}}]}));
        }
        parts
    }

    /// Keeps a key painted until it goes away.
    async fn live(self: Arc<Self>, ctx: Ctx, paint: impl Fn(&Arctis, &Ctx) -> Value) -> Result<()> {
        let (mut a, mut s, mut g) = (self.audio.subscribe(), self.status.subscribe(), self.settings.subscribe());
        self.users.send_modify(|n| *n += 1);
        let _user = User(self.clone());
        loop {
            ctx.set(paint(&self, &ctx));
            tokio::select! { r = a.changed() => r?, r = s.changed() => r?, r = g.changed() => r? }
        }
    }
}

/// The key's own title wins over the automatic one.
fn titled(ctx: &Ctx, auto: &str) -> Value {
    if ctx.key["title"].as_str().is_some_and(|t| !t.is_empty()) { Value::Null } else { json!(auto) }
}

// ───────────── keys ─────────────

fn channel(ctx: &Ctx) -> String {
    let c = ctx.str("channel");
    if c.is_empty() { "game".into() } else { c }
}

fn paint_fader(me: &Arctis, ctx: &Ctx) -> Value {
    let ch = channel(ctx);
    let icon = match ch.as_str() { "game" => "i:gamepad", "chat" => "i:message", "media" => "i:music", "master" => "i:headphones", _ => "i:sliders" };
    let title = titled(ctx, label_of(&ch));
    match me.sink(&me.audio.borrow(), &ch) {
        Some(n) => json!({"value": me.level(&ch, &n), "sub": if n.muted { "MUTED".into() } else { format!("{}%", me.level(&ch, &n)) }, "title": title, "icon": icon}),
        None => json!({"value": 0, "sub": "OFF", "title": title, "icon": icon}),
    }
}

fn paint_channel(me: &Arctis, ctx: &Ctx) -> Value {
    let ch = channel(ctx);
    let mode = ctx.str("mode");
    let n = me.sink(&me.audio.borrow(), &ch);
    let muted = n.as_ref().is_some_and(|n| n.muted);
    let icon = match mode.as_str() { "up" => "i:volume-2", "down" => "i:volume-1", "set" => "i:sliders", _ => if muted { "i:volume-x" } else { "i:volume-2" } };
    json!({"icon": icon, "title": titled(ctx, label_of(&ch)),
           "active": if muted { json!(true) } else { Value::Null },
           "sub": match &n { None => "OFF".into(), Some(_) if muted => "MUTED".into(), Some(n) => format!("{}%", me.level(&ch, n)) }})
}

fn paint_mix(me: &Arctis, ctx: &Ctx) -> Value {
    let pos = me.mix();
    let sub = match pos {
        None => "OFF".into(),
        Some(p) if (p - 50.0).abs() < 1.0 => "EVEN".into(),
        Some(p) if p < 50.0 => format!("GAME +{}", (100.0 - p * 2.0).round()),
        Some(p) => format!("CHAT +{}", (p * 2.0 - 100.0).round()),
    };
    json!({"value": pos.unwrap_or(50.0), "sub": sub, "title": titled(ctx, "ChatMix")})
}

fn paint_status(me: &Arctis, ctx: &Ctx) -> Value {
    let show = ctx.str("show");
    let base = |v: Value| {
        let mut out = json!({"view": null, "big": null, "value": null, "alert": null, "icon": null, "sub": null, "title": null});
        for (k, x) in v.as_object().into_iter().flatten() { out[k] = x.clone(); }
        out
    };
    let blank = |why: &str, name: &str| base(json!({"view": "text", "big": "–", "sub": why, "title": titled(ctx, name)}));
    let meter = |name: &str, v: f64, alert: bool| base(json!({"view": "meter", "big": format!("{v:.0}%"), "value": v, "sub": name.to_uppercase(), "alert": if alert { json!(true) } else { Value::Null }}));
    let name = match show.as_str() { "spare" => "Spare battery", "mic" => "Headset mic", "wheel" => "Dial", _ => "Headset" };
    if me.status.borrow().is_null() {
        return blank("NOT RUNNING", name);
    }
    let low = num(&me.api.settings()["low"]).unwrap_or(15.0);
    match show.as_str() {
        "mic" => {
            if me.headset_off() { return blank("OFF", name); }
            match me.status_of("mic", "mic_status").as_str() {
                Some(s) => {
                    let muted = s == "muted";
                    base(json!({"icon": if muted { "i:mic-off" } else { "i:mic" }, "sub": if muted { "MUTED" } else { "LIVE" }, "title": titled(ctx, name), "alert": if muted { json!(true) } else { Value::Null }}))
                }
                None => blank("UNKNOWN", name),
            }
        }
        "spare" => match num(&me.status_of("gamedac", "charge_slot_battery_charge")) {
            Some(v) if v > 0.0 => meter(name, v, false),
            _ => blank("EMPTY SLOT", name), // the base reports 0 without one
        },
        "wheel" => num(&me.status_of("gamedac", "station_volume")).map_or_else(|| blank("UNKNOWN", name), |v| meter(name, v, false)),
        _ => {
            if me.headset_off() { return blank("OFF", name); }
            let charging = charging(me);
            match num(&me.status_of("headset", "headset_battery_charge")) {
                Some(v) => meter(if charging { "Charging" } else { name }, v, !charging && v <= low),
                None => blank("ON", name),
            }
        }
    }
}

fn charging(me: &Arctis) -> bool {
    me.status_of("headset", "charging_status").as_str().is_some_and(|s| s.contains("charging") && s != "discharging")
}

const NOISE: [(&str, i64, &str); 3] = [("off", 0, "OFF"), ("transparent", 1, "TRANSPARENT"), ("on", 2, "ANC")];

fn noise_now(me: &Arctis) -> Option<i64> {
    let s = me.status_of("headset", "noise_cancelling");
    NOISE.iter().find(|n| s == n.0).map(|n| n.1).or_else(|| me.setting("noise_cancelling"))
}

fn paint_noise(me: &Arctis, ctx: &Ctx) -> Value {
    let now = if me.setting("noise_cancelling").is_some() { noise_now(me) } else { None };
    let fixed = NOISE.iter().find(|n| n.0 == ctx.str("mode"));
    let name = match fixed.map(|f| f.0) { Some("on") => "ANC", Some("transparent") => "Transparent", Some("off") => "ANC off", _ => "Noise" };
    let on = match (now, fixed) { (Some(n), Some(f)) => n == f.1, (Some(n), None) => n != 0, _ => false };
    let sub = if !me.running() { "NOT RUNNING" } else if me.headset_off() { "OFF" } else { now.and_then(|n| NOISE.iter().find(|x| x.1 == n)).map_or("N/A", |n| n.2) };
    json!({"title": titled(ctx, name), "active": if on && !me.headset_off() { json!(true) } else { Value::Null }, "sub": if fixed.is_some() { Value::Null } else { json!(sub) }})
}

/// Sliders: (setting, label)
const LEVELS: [(&str, &str); 6] = [("mic_side_tone", "Sidetone"), ("mic_sidetone_ear", "Sidetone (ear mic)"), ("mic_volume", "Headset mic volume"),
    ("transparent_level", "Transparency level"), ("mic_led_brightness", "Mic light brightness"), ("oled_brightness", "Base station screen brightness")];
/// Choices: (setting, label)
const CHOICES: [(&str, &str); 8] = [("mic_noise_reduction", "Mic noise reduction"), ("equalizer_mic", "Mic sound"), ("equalizer_bluetooth", "Bluetooth sound"),
    ("anc_level", "ANC strength"), ("volume_limiter", "Volume limiter"), ("bluetooth_auto_mute", "Game audio during calls"),
    ("line_out", "Line out"), ("pm_shutdown", "Turn off when idle")];

fn pick(ctx: &Ctx, from: &[(&'static str, &'static str)]) -> (&'static str, &'static str) {
    let want = ctx.str("setting");
    from.iter().find(|s| s.0 == want).copied().unwrap_or(from[0])
}

fn range(me: &Arctis, name: &str) -> (f64, f64) {
    let c = me.config(name);
    let (lo, hi) = (num(&c["min"]).unwrap_or(0.0), num(&c["max"]).unwrap_or(10.0));
    (lo, hi.max(lo + 1.0))
}

fn paint_level(me: &Arctis, ctx: &Ctx) -> Value {
    let (name, label) = pick(ctx, &LEVELS);
    let (lo, hi) = range(me, name);
    let icon = match name { "mic_volume" | "mic_led_brightness" => "i:mic", "oled_brightness" => "i:sun", _ => "i:headphones" };
    let v = me.setting(name);
    json!({"title": titled(ctx, label), "icon": icon, "value": v.map_or(0.0, |v| ((v as f64 - lo) / (hi - lo) * 100.0).round()),
           "sub": match v { _ if !me.running() => "NOT RUNNING".into(), None => "N/A".into(), Some(0) => "OFF".into(), Some(v) => format!("{v}/{hi:.0}") }})
}

/// A setting's values and names, in order.
fn choices(me: &Arctis, name: &str) -> Vec<(i64, String)> {
    if name == "anc_level" { // the app keeps these names to itself
        return vec![(1, "Low".into()), (2, "Medium".into()), (3, "High".into())];
    }
    let c = me.config(name);
    if c["type"] == "toggle" {
        let v = &c["values"];
        let one = |k: &str| Some((v[k].as_i64()?, tidy(v[format!("{k}_label")].as_str().unwrap_or(k))));
        return [one("off"), one("on")].into_iter().flatten().collect();
    }
    let mut out: Vec<(i64, String)> = c["values_mapping"].as_object().into_iter().flatten()
        .filter_map(|(k, v)| Some((k.parse().ok()?, tidy(v.as_str()?)))).collect();
    out.sort_by_key(|x| x.0);
    out
}

/// "broadcast_high_pitch" → "Broadcast high pitch"
fn tidy(s: &str) -> String {
    let s = s.replace('_', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn paint_choice(me: &Arctis, ctx: &Ctx) -> Value {
    let (name, label) = pick(ctx, &CHOICES);
    let now = me.setting(name);
    let list = choices(me, name);
    let text = list.iter().find(|c| Some(c.0) == now).map(|c| c.1.clone());
    let want = ctx.str("value");
    let icon = match name { "mic_noise_reduction" | "equalizer_mic" => "i:mic", "pm_shutdown" => "i:power", "volume_limiter" | "line_out" => "i:volume-2", _ => "i:headphones" };
    json!({"view": "text", "icon": icon, "title": titled(ctx, label),
           "big": if !me.running() { "–".into() } else { text.clone().unwrap_or_else(|| "N/A".into()) },
           "active": if !want.is_empty() && text.is_some_and(|t| t.eq_ignore_ascii_case(want.trim())) { json!(true) } else { Value::Null }})
}

/// The channel an app plays into.
fn app_channel(audio: &Audio, app: &str) -> Option<&'static str> {
    let s = audio.streams.iter().find(|s| s.is_app(app))?;
    let sink = audio.sinks.iter().find(|k| k.index == s.sink)?;
    CHANNELS.iter().find(|c| c.2 == sink.name).map(|c| c.0).or((sink.name == OUTPUT_SINK).then_some("output")).or(Some(""))
}

fn paint_route(me: &Arctis, ctx: &Ctx) -> Value {
    let (app, want) = (ctx.str("app"), ctx.str("channel"));
    let now = app_channel(&me.audio.borrow(), &app);
    let fixed = !want.is_empty() && want != "next";
    json!({"title": titled(ctx, &app), "active": if fixed && now == Some(want.as_str()) { json!(true) } else { Value::Null },
           "sub": match now { _ if app.trim().is_empty() => "PICK APP".into(), None => "NOT PLAYING".into(), Some("") => "OTHER".into(), Some(c) => label_of(c).to_uppercase() }})
}

async fn route(me: Arc<Arctis>, ctx: Ctx) -> Result<()> {
    let app = ctx.str("app");
    if app.trim().is_empty() {
        bail!("No app set");
    }
    let audio = read_audio().await?;
    let there = |c: &str| audio.sinks.iter().any(|s| s.name == sink_of(c));
    let mine: Vec<&Node> = audio.streams.iter().filter(|s| s.is_app(&app)).collect();
    if mine.is_empty() {
        bail!("{app} isn't playing sound");
    }
    let mut to = ctx.str("channel");
    if to.is_empty() || to == "next" {
        let list: Vec<&str> = CHANNELS.iter().map(|c| c.0).filter(|c| there(c)).collect();
        let at = app_channel(&audio, &app).and_then(|n| list.iter().position(|c| *c == n));
        to = at.map(|i| list[(i + 1) % list.len()]).or(list.first().copied()).ok_or_else(|| me.missing("game"))?.to_string();
    }
    if !there(&to) {
        return Err(me.missing(&to));
    }
    for s in mine {
        pactl(&["move-sink-input", &s.index.to_string(), sink_of(&to)]).await?;
    }
    me.refresh_audio().await
}

/// Raises an alert when the headset is running low.
async fn battery_alert(me: Arc<Arctis>) {
    let (mut status, mut cfg) = (me.status.subscribe(), me.api.watch_settings());
    const ID: &str = "arctis:battery";
    loop {
        {
            let app = me.api.clone();
            let low = num(&cfg.borrow_and_update()["low"]).unwrap_or(15.0);
            status.borrow_and_update();
            let level = num(&me.status_of("headset", "headset_battery_charge")).filter(|_| !me.headset_off() && !charging(&me));
            match level {
                Some(v) if low > 0.0 && (v <= low || (alerts::raised(&app, ID) && v <= low + 3.0)) => {
                    let name = me.settings.borrow()["device_name"].as_str().unwrap_or("Headset").to_string();
                    let style = me.api.setting_str("style");
                    alerts::raise(&app, Alert { id: ID, title: "Battery low", detail: &name, value: &format!("{v:.0}%"), level: "warn", style: if style.is_empty() { "banner" } else { &style }, ..Default::default() });
                }
                _ => alerts::clear(&app, ID),
            }
        }
        tokio::select! { r = status.changed() => if r.is_err() { return }, r = cfg.changed() => if r.is_err() { return } }
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let me = Arc::new(Arctis {
        api: api.clone(), audio: watch::channel(Audio::default()).0, status: watch::channel(Value::Null).0,
        settings: watch::channel(Value::Null).0, users: watch::channel(0).0, recheck: Notify::new(), moved: Mutex::default(),
    });
    if cfg!(target_os = "linux") {
        api.task(me.clone().watch_audio());
        api.task(me.clone().watch_headset());
        api.task(battery_alert(me.clone()));
        let m = me.clone();
        api.on_capture(move || { let me = m.clone(); async move { me.capture().await } });
    }
    let options = |list: &[(&str, &str)]| Value::Array(list.iter().map(|(v, l)| json!({"value": v, "label": l})).collect());
    let vol_channels = options(&[("game", "Game"), ("chat", "Chat"), ("media", "Media"), ("aux", "Aux"), ("master", "Headset (everything)")]);
    let channel_field = json!({"key": "channel", "label": "Channel", "type": "select", "default": "game", "options": vol_channels});
    let live = |a: Action, paint: fn(&Arctis, &Ctx) -> Value| { let me = me.clone(); a.on_mount(move |ctx| me.clone().live(ctx, paint)) };
    let (m1, m2, m3, m4, m5, m6, m7, m8) = (me.clone(), me.clone(), me.clone(), me.clone(), me.clone(), me.clone(), me.clone(), me.clone());
    vec![
        live(Action::new("volume", "Channel Fader").icon("i:sliders").size(1, 2)
            .desc("A fader for the Game, Chat, Media or Aux channel, or the whole headset.").fields(json!([channel_field.clone()]))
            .on_value(move |ctx| { let me = m1.clone(); async move { if ctx.quiet { me.refresh_audio().await?; } me.set_level(&channel(&ctx), ctx.value.unwrap_or(0.0).round()).await } }), paint_fader),
        live(Action::new("channel", "Channel Volume").icon("i:volume-2").desc("Mutes a channel, steps its volume, or sets it to a level. Lights up while muted.")
            .fields(json!([channel_field,
                {"key": "mode", "label": "When pressed", "type": "select", "default": "mute",
                 "options": options(&[("mute", "Mute / unmute"), ("mute_on", "Mute"), ("mute_off", "Unmute"), ("up", "Volume up"), ("down", "Volume down"), ("set", "Set to a level"), ("set_on", "Set to a level and unmute")])},
                {"key": "step", "label": "Step (%)", "type": "number", "default": 5, "min": 1, "max": 50, "only": {"mode": ["up", "down"]}},
                {"key": "level", "label": "Level (%)", "type": "range", "default": 50, "min": 0, "max": 100, "unit": "%", "only": {"mode": ["set", "set_on"]}}]))
            .on_press(move |ctx| { let me = m2.clone(); async move {
                let ch = channel(&ctx);
                me.refresh_audio().await?;
                let n = me.sink(&me.audio.borrow(), &ch).ok_or_else(|| me.missing(&ch))?;
                let (now, step) = (me.level(&ch, &n) as f64, ctx.f64("step", 5.0));
                match ctx.str("mode").as_str() {
                    "up" => me.set_level(&ch, now + step).await?,
                    "down" => me.set_level(&ch, now - step).await?,
                    "set" => me.set_level(&ch, ctx.f64("level", 50.0)).await?,
                    "set_on" => {
                        me.set_level(&ch, ctx.f64("level", 50.0)).await?;
                        pactl(&["set-sink-mute", &n.name, "0"]).await?;
                    }
                    mode => {
                        let mute = match mode { "mute_on" => true, "mute_off" => false, _ => !n.muted };
                        pactl(&["set-sink-mute", &n.name, if mute { "1" } else { "0" }]).await?;
                    }
                }
                me.refresh_audio().await
            } }), paint_channel),
        live(Action::new("chatmix", "ChatMix").icon("i:sliders").size(2, 1)
            .desc("Balances game audio against chat, like the dial on the headset. The middle plays both in full.")
            .on_value(move |ctx| { let me = m3.clone(); async move {
                let v = ctx.value.unwrap_or(50.0);
                if ctx.quiet { // no key may be following the levels
                    me.refresh_audio().await?;
                }
                me.set_mix(if (v - 50.0).abs() <= 3.0 { 50.0 } else { v.round() }).await?; // easy to find the middle
                me.refresh_audio().await?;
                ctx.set(paint_mix(&me, &ctx));
                Ok(())
            } }), paint_mix),
        live(Action::new("status", "Headset Status").icon("i:headphones").desc("Battery, spare battery, headset mic (red while muted) or the base station's volume dial.")
            .fields(json!([{"key": "show", "label": "Show", "type": "select", "default": "battery",
                "options": options(&[("battery", "Headset battery"), ("spare", "Spare battery in the base station"), ("mic", "Headset mic"), ("wheel", "Volume dial")])}])), paint_status),
        live(Action::new("noise", "Noise Control").icon("i:headphones").desc("Switches between noise cancelling, transparency and off.")
            .fields(json!([{"key": "mode", "label": "When pressed", "type": "select", "default": "cycle",
                "options": options(&[("cycle", "Next of all three"), ("swap", "ANC / transparent"), ("on", "Noise cancelling (ANC)"), ("transparent", "Transparent"), ("off", "Off")])}]))
            .on_press(move |ctx| { let me = m4.clone(); async move {
                let now = noise_now(&me).unwrap_or(0);
                let mode = ctx.str("mode");
                let to = NOISE.iter().find(|n| n.0 == mode).map(|n| n.1).unwrap_or(if mode == "swap" { if now == 2 { 1 } else { 2 } } else { (now + 1) % 3 });
                me.change("noise_cancelling", to).await?;
                me.status.send_modify(|s| if !s["headset"]["noise_cancelling"].is_null() { s["headset"]["noise_cancelling"]["value"] = json!(NOISE[to as usize].0) });
                Ok(())
            } }), paint_noise),
        live(Action::new("level", "Headset Level").icon("i:headphones").size(1, 2).desc("A fader for sidetone, mic volume, transparency and more. What's there depends on the headset.")
            .fields(json!([{"key": "setting", "label": "Setting", "type": "select", "default": LEVELS[0].0, "options": options(&LEVELS)}]))
            .on_value(move |ctx| { let me = m5.clone(); async move {
                let (name, _) = pick(&ctx, &LEVELS);
                let (lo, hi) = range(&me, name);
                let v = (lo + ctx.value.unwrap_or(0.0) / 100.0 * (hi - lo)).round() as i64;
                if me.setting(name) != Some(v) {
                    me.change(name, v).await?;
                }
                ctx.set(paint_level(&me, &ctx)); // rest on the nearest step
                Ok(())
            } }), paint_level),
        {
            let mut a = live(Action::new("setting", "Headset Setting").icon("i:settings").desc("Shows a headset setting. Press for the next choice, or for one you pick.")
                .fields(json!([{"key": "setting", "label": "Setting", "type": "select", "default": CHOICES[0].0, "options": options(&CHOICES)},
                    {"key": "value", "label": "Set to", "type": "text", "suggest": true, "placeholder": "Next choice", "help": "Leave empty to go through them one by one."}]))
                .on_press(move |ctx| { let me = m6.clone(); async move {
                    let (name, _) = pick(&ctx, &CHOICES);
                    let list = choices(&me, name);
                    let want = ctx.str("value");
                    let to = if want.trim().is_empty() {
                        let at = list.iter().position(|c| Some(c.0) == me.setting(name));
                        list.get(at.map_or(0, |i| (i + 1) % list.len())).map(|c| c.0)
                    } else {
                        list.iter().find(|c| c.1.eq_ignore_ascii_case(want.trim())).map(|c| c.0)
                    };
                    match to {
                        Some(v) => me.change(name, v).await,
                        None if !me.running() => bail!("Arctis Sound Manager isn't running"),
                        None if list.is_empty() => bail!("This headset doesn't have that setting"),
                        None => bail!("“{want}” isn't one of the choices"),
                    }
                } }), paint_choice);
            a = a.on_suggest(move |field, settings| {
                let name = settings["setting"].as_str().unwrap_or(CHOICES[0].0);
                if field == "value" { choices(&m7, name).into_iter().map(|c| json!(c.1)).collect() } else { vec![] }
            });
            a
        },
        live(Action::new("route", "App to Channel").icon("i:layers").desc("Moves an app to a channel while it's playing sound. Arctis Sound Manager remembers it for next time.")
            .fields(json!([{"key": "app", "label": "App", "type": "text", "suggest": true, "placeholder": "e.g. Firefox", "help": "Pick from the list while the app is playing sound."},
                {"key": "channel", "label": "Move to", "type": "select", "default": "next",
                 "options": options(&[("next", "The next channel"), ("game", "Game"), ("chat", "Chat"), ("media", "Media"), ("aux", "Aux"), ("output", "Output (the other device)")])}]))
            .on_press(move |ctx| route(m8.clone(), ctx)), paint_route)
            .on_suggest_async(|field, _| async move {
                if field != "app" { return vec![]; }
                let mut names: Vec<String> = read_audio().await.unwrap_or_default().streams.into_iter().map(|s| s.app).filter(|a| !a.is_empty()).collect();
                names.sort_by_key(|n| n.to_lowercase());
                names.dedup();
                names.into_iter().map(Value::String).collect()
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sinks_and_streams() {
        let s = parse_nodes("Sink #399\n\tState: IDLE\n\tName: Arctis_Game\n\tMute: yes\n\tVolume: front-left: 45875 /  70% / -9.29 dB,   front-right: 32768 /  50% / -18.06 dB\n\t        balance -0.29\n\tBase Volume: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tnode.name = \"Arctis_Game\"\n");
        assert_eq!((s.len(), s[0].index, s[0].name.as_str(), s[0].volume.clone(), s[0].percent(), s[0].muted), (1, 399, "Arctis_Game", vec![45875, 32768], 70, true));
        let i = parse_nodes("Sink Input #7\n\tSink: 4294967295\n\tMute: no\n\tVolume: mono: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tapplication.name = \"Spöt ify\"\n\t\tnode.name = \"x\"\n\nSink Input #8\n\tSink: 399\n");
        assert_eq!((i.len(), i[0].sink, i[1].sink), (2, u32::MAX, 399));
        assert!(i[0].is_app("SPöT ify") && !i[0].is_app("") && !i[1].is_app(""));
    }

    #[test]
    fn chatmix_matches_the_app() {
        assert_eq!(mix_levels(50.0), (100.0, 100.0));
        assert_eq!(mix_levels(0.0), (100.0, 0.0));
        assert_eq!(mix_levels(75.0), (50.0, 100.0));
        assert_eq!((mix_to_raw(100.0), mix_to_raw(0.0)), (65536, 0));
        for pos in 0..=100 {
            let (g, c) = mix_levels(pos as f64);
            assert_eq!(mix_position(raw_to_mix(mix_to_raw(g)), raw_to_mix(mix_to_raw(c))), pos as f64);
        }
    }
}
