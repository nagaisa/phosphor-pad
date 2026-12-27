//! Monitors on KDE Plasma: brightness, HDR and switching between arrangements.
//!
//! Brightness goes through Plasma's own service (the same one as the slider in the system tray), which also
//! reports changes made elsewhere. HDR and arrangements use `kscreen-doctor`, which applies a whole
//! arrangement in one go. KWin writes its settings file on every change, so that file says when to look again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};
use tokio::time::{sleep, timeout};

use phosphor_sdk::{num, run_cmd, Action, Ctx, PluginApi, RouteResponse};

/// A screen as the system reports it, with what the deck's layout says about it.
type Paired<'a> = (&'a Output, &'a Value);

const BUS: &str = "org.kde.ScreenBrightness";
const ROOT: &str = "/org/kde/ScreenBrightness";
const QUIETLY: u32 = 1; // don't show the on-screen brightness bar

/// A monitor whose brightness can be changed.
#[derive(Debug, Clone, PartialEq)]
struct Screen {
    id: String, // display0…; changes when monitors are plugged in and out
    name: String,
    label: String,
    level: i32,
    max: i32,
}

impl Screen {
    fn percent(&self) -> f64 {
        (self.level as f64 / self.max.max(1) as f64 * 100.0).round()
    }
}

/// A connected monitor as kscreen-doctor describes it, with the name it calls itself.
#[derive(Debug, Clone, PartialEq)]
struct Output {
    name: String,
    raw: Value,
}

impl Output {
    fn port(&self) -> &str {
        self.raw["name"].as_str().unwrap_or("")
    }
    fn on(&self) -> bool {
        self.raw["enabled"] == true
    }
    /// None when the monitor can't do HDR.
    fn hdr(&self) -> Option<bool> {
        self.raw["hdr"].as_bool()
    }
    fn mode(&self) -> &Value {
        self.raw["modes"].as_array().into_iter().flatten().find(|m| m["id"] == self.raw["currentModeId"]).unwrap_or(&Value::Null)
    }
}

/// The name in a monitor's EDID, e.g. "Odyssey G5".
fn edid_name(b: &[u8]) -> Option<String> {
    (54..=108).step_by(18).filter_map(|i| b.get(i..i + 18)).find(|d| d[..4] == [0, 0, 0, 0xfc])
        .map(|d| String::from_utf8_lossy(&d[5..]).trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string()).filter(|n| !n.is_empty())
}

fn name_of_port(port: &str) -> Option<String> {
    let ending = format!("-{port}");
    std::fs::read_dir("/sys/class/drm").ok()?.flatten()
        .filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.strip_suffix(&ending).is_some_and(|c| c.starts_with("card") && !c.contains('-')) })
        .find_map(|e| edid_name(&std::fs::read(e.path().join("edid")).ok()?))
}

/// Two of the same monitor need their port to tell them apart.
fn tell_apart(list: &mut [Output]) {
    let names: Vec<String> = list.iter().map(|o| o.name.to_lowercase()).collect();
    for (i, o) in list.iter_mut().enumerate() {
        if names.iter().filter(|n| **n == names[i]).count() > 1 {
            o.name = format!("{} ({})", o.name, o.port());
        }
    }
}

async fn read_outputs() -> Result<Vec<Output>> {
    let text = run_cmd(&["kscreen-doctor", "-j"]).await?;
    let v: Value = serde_json::from_str(text.get(text.find('{').unwrap_or(0)..).unwrap_or("")).map_err(|_| anyhow!("kscreen-doctor's answer couldn't be read"))?;
    let mut list: Vec<Output> = v["outputs"].as_array().into_iter().flatten().filter(|o| o["connected"] == true && o["name"].is_string())
        .map(|o| { let port = o["name"].as_str().unwrap_or(""); Output { name: name_of_port(port).unwrap_or_else(|| port.into()), raw: o.clone() } }).collect();
    tell_apart(&mut list);
    Ok(list)
}

fn wants(want: &str, name: &str, other: &str) -> bool {
    let w = want.trim();
    w.is_empty() || name.eq_ignore_ascii_case(w) || other.eq_ignore_ascii_case(w)
}

// ───────────── arrangements ─────────────

fn rotation_word(n: i64) -> &'static str {
    match n { 2 => "left", 4 => "inverted", 8 => "right", 16 => "flipped", 32 => "flipped90", 64 => "flipped180", 128 => "flipped270", _ => "none" }
}

/// How the monitors are set up, to put back later.
fn snapshot(list: &[Output]) -> Result<Value> {
    if list.iter().any(|o| o.raw["replicationSource"].as_i64().unwrap_or(0) > 0) {
        bail!("One monitor mirrors another, and mirroring can't be saved");
    }
    let outputs: Vec<Value> = list.iter().map(|o| {
        if !o.on() {
            return json!({"port": o.port(), "name": o.name, "on": false});
        }
        let (m, r) = (o.mode(), &o.raw);
        json!({"port": o.port(), "name": o.name, "on": true, "w": m["size"]["width"], "h": m["size"]["height"], "hz": m["refreshRate"],
               "x": r["pos"]["x"], "y": r["pos"]["y"], "scale": r["scale"], "rotation": r["rotation"], "priority": r["priority"], "hdr": r["hdr"], "wcg": r["wcg"]})
    }).collect();
    if !outputs.iter().any(|o| o["on"] == true) {
        bail!("No monitor is on");
    }
    Ok(json!({"outputs": outputs, "summary": summary(&outputs)}))
}

fn summary(outputs: &[Value]) -> String {
    let first = outputs.iter().filter(|o| o["on"] == true).filter_map(|o| o["priority"].as_i64()).min();
    outputs.iter().map(|o| {
        let name = o["name"].as_str().unwrap_or("?");
        if o["on"] != true {
            return format!("{name}: off");
        }
        let mut s = format!("{name}: {}×{} at {:.0} Hz", o["w"], o["h"], num(&o["hz"]).unwrap_or(0.0));
        if o["rotation"].as_i64().unwrap_or(1) != 1 { s += ", rotated"; }
        if o["hdr"] == true { s += ", HDR"; }
        if o["priority"].as_i64() == first { s += ", main"; }
        s
    }).collect::<Vec<_>>().join("\n")
}

/// The monitor a saved one refers to: same port and name, or the same name on another port.
fn find<'a>(list: &'a [Output], saved: &Value) -> Option<&'a Output> {
    let (port, name) = (saved["port"].as_str()?, saved["name"].as_str()?);
    list.iter().find(|o| o.port() == port && o.name == name).or_else(|| list.iter().find(|o| o.name == name))
}

/// Pairs each saved monitor with a connected one, leaving out any that's gone.
fn matched<'a>(list: &'a [Output], saved: &'a Value) -> Vec<(&'a Output, &'a Value)> {
    saved["outputs"].as_array().into_iter().flatten().filter_map(|s| Some((find(list, s)?, s))).collect()
}

/// Is this how the monitors are now? Positions are compared relative to each other.
fn same(list: &[Output], saved: &Value, hdr: bool) -> bool {
    let pairs = matched(list, saved);
    if pairs.is_empty() || pairs.len() != saved["outputs"].as_array().map_or(0, Vec::len) {
        return false;
    }
    let corner = |f: &dyn Fn(&Paired) -> (f64, f64)| pairs.iter().filter(|p| p.1["on"] == true).map(f)
        .fold((f64::MAX, f64::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
    let is = |o: &Output| (num(&o.raw["pos"]["x"]).unwrap_or(0.0), num(&o.raw["pos"]["y"]).unwrap_or(0.0));
    let was = |s: &Value| (num(&s["x"]).unwrap_or(0.0), num(&s["y"]).unwrap_or(0.0));
    let (ci, cw) = (corner(&|p| is(p.0)), corner(&|p| was(p.1)));
    // who comes first, not the exact numbers: KWin renumbers them when a monitor is off
    let order = |f: &dyn Fn(&(&Output, &Value)) -> Option<i64>| { let mut v: Vec<(Option<i64>, &str)> = pairs.iter().filter(|p| p.1["on"] == true).map(|p| (f(p), p.0.port())).collect(); v.sort(); v.into_iter().map(|x| x.1.to_string()).collect::<Vec<_>>() };
    order(&|p| p.0.raw["priority"].as_i64()) == order(&|p| p.1["priority"].as_i64()) && pairs.iter().all(|(o, s)| {
        let on = s["on"] == true;
        if o.on() != on || !on {
            return o.on() == on;
        }
        let near = |a: &Value, b: &Value, by: f64| (num(a).unwrap_or(0.0) - num(b).unwrap_or(0.0)).abs() <= by;
        let (m, i, w) = (o.mode(), is(o), was(s));
        near(&m["size"]["width"], &s["w"], 0.0) && near(&m["size"]["height"], &s["h"], 0.0) && near(&m["refreshRate"], &s["hz"], 0.6)
            && near(&o.raw["scale"], &s["scale"], 0.01) && o.raw["rotation"] == s["rotation"]
            && ((i.0 - ci.0) - (w.0 - cw.0)).abs() <= 1.0 && ((i.1 - ci.1) - (w.1 - cw.1)).abs() <= 1.0
            && (!hdr || s["hdr"].is_null() || o.raw["hdr"] == s["hdr"])
    })
}

/// What kscreen-doctor has to be told. Never leaves every monitor off.
fn commands(list: &[Output], saved: &Value, hdr: bool) -> Result<Vec<String>> {
    let pairs = matched(list, saved);
    if !pairs.iter().any(|p| p.1["on"] == true) {
        bail!("None of the monitors this arrangement turns on is connected");
    }
    // numbered from 1 in their saved order, so the main monitor is the same one again
    let mut order: Vec<(i64, &str)> = pairs.iter().filter(|p| p.1["on"] == true).map(|(o, s)| (s["priority"].as_i64().unwrap_or(99), o.port())).collect();
    order.sort();
    let mut out = vec![];
    for (o, s) in pairs {
        let p = format!("output.{}", o.port());
        if s["on"] != true {
            out.push(format!("{p}.disable"));
            continue;
        }
        let hz = num(&s["hz"]).unwrap_or(60.0);
        let modes = || o.raw["modes"].as_array().into_iter().flatten();
        let mode = modes().filter(|m| m["size"]["width"] == s["w"] && m["size"]["height"] == s["h"])
            .min_by_key(|m| ((num(&m["refreshRate"]).unwrap_or(0.0) - hz).abs() * 1000.0) as i64)
            .ok_or_else(|| anyhow!("{} no longer offers {}×{}", o.name, s["w"], s["h"]))?;
        out.push(format!("{p}.enable"));
        out.push(format!("{p}.mode.{}", mode["id"].as_str().unwrap_or("")));
        out.push(format!("{p}.position.{},{}", num(&s["x"]).unwrap_or(0.0) as i64, num(&s["y"]).unwrap_or(0.0) as i64));
        out.push(format!("{p}.scale.{}", num(&s["scale"]).unwrap_or(1.0)));
        out.push(format!("{p}.rotation.{}", rotation_word(s["rotation"].as_i64().unwrap_or(1))));
        out.push(format!("{p}.priority.{}", order.iter().position(|x| x.1 == o.port()).unwrap_or(0) + 1));
        if hdr && o.hdr().is_some() {
            out.extend(s["hdr"].as_bool().into_iter().flat_map(|on| set_hdr(o, on, s["wcg"].as_bool().unwrap_or(on))));
        }
    }
    Ok(out)
}

/// HDR comes with wide colour, like the switch in System Settings.
fn set_hdr(o: &Output, on: bool, wide: bool) -> Vec<String> {
    let word = |b| if b { "enable" } else { "disable" };
    let mut v = vec![format!("output.{}.hdr.{}", o.port(), word(on))];
    if o.raw["wcg"].is_boolean() {
        v.push(format!("output.{}.wcg.{}", o.port(), word(wide)));
    }
    v
}

// ───────────── shared state ─────────────

struct Displays {
    api: Arc<PluginApi>,
    screens: watch::Sender<Vec<Screen>>,
    outputs: watch::Sender<Vec<Output>>,
    users: watch::Sender<usize>, // live keys; nothing is watched without any
    recheck: Notify,
    applying: tokio::sync::Mutex<()>,
}

struct User(Arc<Displays>);
impl Drop for User {
    fn drop(&mut self) {
        self.0.users.send_modify(|n| *n -= 1);
    }
}

fn put<T: PartialEq>(to: &watch::Sender<T>, v: T) {
    to.send_if_modified(|old| { let new = *old != v; if new { *old = v; } new });
}

impl Displays {
    async fn read_screens(&self, conn: &zbus::Connection) -> Result<()> {
        let ask = async {
            let root = zbus::Proxy::new(conn, BUS, ROOT, BUS).await?;
            let ids: Vec<String> = root.get_property("DisplaysDBusNames").await?;
            if self.outputs.borrow().is_empty() {
                put(&self.outputs, read_outputs().await.unwrap_or_default()); // for the short names
            }
            let mut out = vec![];
            for id in ids {
                let p = zbus::Proxy::new(conn, BUS, format!("{ROOT}/{id}"), format!("{BUS}.Display")).await?;
                let label: String = p.get_property("Label").await.unwrap_or_default();
                let name = short(&label, &self.outputs.borrow()).unwrap_or_else(|| if label.is_empty() { id.clone() } else { label.clone() });
                out.push(Screen { level: p.get_property("Brightness").await?, max: p.get_property("MaxBrightness").await?, id, name, label });
            }
            anyhow::Ok(out)
        };
        let list = timeout(Duration::from_secs(5), ask).await.map_err(|_| anyhow!("Plasma's brightness service didn't answer"))??;
        put(&self.screens, list);
        Ok(())
    }

    async fn watch_screens(self: Arc<Self>) {
        let mut users = self.users.subscribe();
        loop {
            if users.wait_for(|n| *n > 0).await.is_err() { return; }
            if self.follow_screens().await.is_err() {
                put(&self.screens, vec![]);
            }
            sleep(Duration::from_secs(5)).await;
        }
    }

    async fn follow_screens(&self) -> Result<()> {
        let conn = zbus::Connection::session().await?;
        let root = zbus::Proxy::new(&conn, BUS, ROOT, BUS).await?;
        let mut signals = root.receive_all_signals().await?;
        let mut owner = root.receive_owner_changed().await?;
        let mut users = self.users.subscribe();
        self.read_screens(&conn).await?;
        loop {
            tokio::select! {
                m = signals.next() => {
                    let Some(m) = m else { return Ok(()) };
                    let change = m.body().deserialize::<(String, i32, String, String)>().ok().filter(|_| m.header().member().is_some_and(|n| n.as_str() == "BrightnessChanged"));
                    match change {
                        Some((id, level, _, _)) => { self.screens.send_if_modified(|l| l.iter_mut().find(|s| s.id == id && s.level != level).map(|s| s.level = level).is_some()); }
                        None => { // a monitor came or went
                            sleep(Duration::from_millis(300)).await;
                            put(&self.outputs, read_outputs().await.unwrap_or_default());
                            self.read_screens(&conn).await?;
                        }
                    }
                }
                _ = owner.next() => return Err(anyhow!("restarted")),
                r = async { users.wait_for(|n| *n == 0).await.map(|_| ()) } => { r?; return Ok(()); }
            }
        }
    }

    async fn watch_outputs(self: Arc<Self>) {
        let dir = std::env::var("XDG_CONFIG_HOME").ok().filter(|d| d.starts_with('/')).unwrap_or_else(|| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
        let file = std::path::Path::new(&dir).join("kwinoutputconfig.json");
        let stamp = || std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        let mut users = self.users.subscribe();
        loop {
            if users.wait_for(|n| *n > 0).await.is_err() { return; }
            let seen = stamp();
            put(&self.outputs, read_outputs().await.unwrap_or_default());
            for _ in 0..30 {
                tokio::select! { _ = sleep(Duration::from_secs(1)) => {}, _ = self.recheck.notified() => break }
                if stamp() != seen { break; }
            }
        }
    }

    async fn set_level(&self, want: &str, level: impl Fn(f64) -> f64) -> Result<()> {
        let conn = zbus::Connection::session().await?;
        if self.screens.borrow().is_empty() || *self.users.borrow() == 0 {
            self.read_screens(&conn).await.map_err(|_| anyhow!("Brightness needs KDE Plasma 6.2 or newer"))?;
        }
        let list: Vec<Screen> = self.screens.borrow().iter().filter(|s| wants(want, &s.name, &s.label)).cloned().collect();
        if list.is_empty() {
            bail!("{}", if want.trim().is_empty() { "No monitor lets its brightness be changed".into() } else { format!("{want} isn't connected, or can't be dimmed") });
        }
        for s in list {
            let to = (level(s.percent()).clamp(0.0, 100.0) / 100.0 * s.max as f64).round() as i32;
            let p = zbus::Proxy::new(&conn, BUS, format!("{ROOT}/{}", s.id), format!("{BUS}.Display")).await?;
            let _: () = timeout(Duration::from_secs(5), p.call("SetBrightness", &(to, QUIETLY))).await.map_err(|_| anyhow!("Plasma's brightness service didn't answer"))??;
            self.screens.send_if_modified(|l| l.iter_mut().find(|x| x.id == s.id && x.level != to).map(|x| x.level = to).is_some());
        }
        Ok(())
    }

    /// Runs kscreen-doctor, then waits until the monitors are as they should be.
    async fn change(&self, args: Vec<String>, done: impl Fn(&[Output]) -> bool) -> Result<()> {
        let all: Vec<&str> = std::iter::once("kscreen-doctor").chain(args.iter().map(String::as_str)).collect();
        run_cmd(&all).await?;
        for _ in 0..12 {
            let list = read_outputs().await?;
            let ok = done(&list);
            put(&self.outputs, list);
            if ok {
                self.recheck.notify_one();
                return Ok(());
            }
            sleep(Duration::from_millis(400)).await;
        }
        bail!("KDE didn't apply that completely")
    }

    async fn hdr(&self, want: &str, mode: &str) -> Result<()> {
        let _one = self.applying.lock().await;
        let now = read_outputs().await?;
        let list: Vec<&Output> = now.iter().filter(|o| o.on() && o.hdr().is_some() && wants(want, &o.name, o.port())).collect();
        if list.is_empty() {
            bail!("{}", if want.trim().is_empty() { "No connected monitor can do HDR".into() } else { format!("{want} isn't on, or can't do HDR") });
        }
        let to = match mode { "on" => true, "off" => false, _ => list.iter().any(|o| o.hdr() == Some(false)) };
        let args: Vec<String> = list.iter().filter(|o| o.hdr() != Some(to)).flat_map(|o| set_hdr(o, to, to)).collect();
        if args.is_empty() {
            return Ok(());
        }
        let ports: Vec<String> = list.iter().map(|o| o.port().to_string()).collect();
        self.change(args, |l| l.iter().filter(|o| ports.iter().any(|p| p == o.port())).all(|o| o.hdr() == Some(to))).await
    }

    /// `back`: if it's already like this, return to how it was before.
    async fn arrange(&self, saved: &Value, hdr: bool, back: bool) -> Result<()> {
        if !saved["outputs"].is_array() {
            bail!("No arrangement saved yet. Set your monitors up in System Settings, then press “Use the current arrangement” in this key's settings.");
        }
        let _one = self.applying.lock().await;
        let now = read_outputs().await?;
        let mut target = saved.clone();
        let mut hdr = hdr;
        if same(&now, saved, hdr) {
            let before = self.api.storage.get("before");
            if !back || before.is_null() || same(&now, &before, true) {
                return Ok(());
            }
            (target, hdr) = (before, true);
        }
        let args = commands(&now, &target, hdr)?;
        let complete = matched(&now, &target).len() == target["outputs"].as_array().map_or(0, Vec::len);
        if let Ok(s) = snapshot(&now) {
            self.api.storage.set("before", s);
        }
        self.change(args, |l| if complete { same(l, &target, hdr) } else { matched(l, &target).iter().all(|(o, s)| o.on() == (s["on"] == true)) }).await
    }

    /// Keeps a key painted until it goes away.
    async fn live(self: Arc<Self>, ctx: Ctx, paint: fn(&Displays, &Ctx) -> Value) -> Result<()> {
        let (mut s, mut o) = (self.screens.subscribe(), self.outputs.subscribe());
        self.users.send_modify(|n| *n += 1);
        let _user = User(self.clone());
        loop {
            ctx.set(paint(&self, &ctx));
            tokio::select! { r = s.changed() => r?, r = o.changed() => r? }
        }
    }

    /// For scenes.
    async fn capture(&self) -> Vec<Value> {
        let mut parts = vec![];
        let outputs = read_outputs().await.unwrap_or_default();
        if let Ok(s) = snapshot(&outputs) {
            parts.push(json!({"id": "arrangement", "label": "Monitor arrangement", "detail": s["summary"], "on": true,
                "steps": [{"action": "displays.arrange", "settings": {"layout": s, "hdr": false, "again": "stay"}}]}));
        }
        put(&self.outputs, outputs.clone());
        let hdr: Vec<&Output> = outputs.iter().filter(|o| o.on() && o.hdr().is_some()).collect();
        if !hdr.is_empty() {
            let word = |o: &Output| if o.hdr() == Some(true) { "on" } else { "off" };
            parts.push(json!({"id": "hdr", "label": "HDR", "on": true,
                "detail": hdr.iter().map(|o| format!("{}: {}", o.name, word(o))).collect::<Vec<_>>().join(", "),
                "steps": hdr.iter().map(|o| json!({"action": "displays.hdr", "settings": {"monitor": o.name, "mode": word(o)}})).collect::<Vec<_>>()}));
        }
        if let Ok(conn) = zbus::Connection::session().await
            && self.read_screens(&conn).await.is_ok() && !self.screens.borrow().is_empty() {
                let list = self.screens.borrow().clone();
                parts.push(json!({"id": "brightness", "label": "Monitor brightness", "on": true,
                    "detail": list.iter().map(|s| format!("{}: {}%", s.name, s.percent())).collect::<Vec<_>>().join(", "),
                    "steps": list.iter().map(|s| json!({"action": "displays.brightness", "settings": {"monitor": s.name}, "value": s.percent()})).collect::<Vec<_>>()}));
            }
        parts
    }
}

/// Plasma's "Dell Inc. DELL E207WFP" → the monitor's own "DELL E207WFP".
fn short(label: &str, outputs: &[Output]) -> Option<String> {
    let l = label.to_lowercase();
    outputs.iter().map(|o| &o.name).filter(|n| l.contains(&n.to_lowercase())).max_by_key(|n| n.len()).cloned()
}

/// The key's own title wins over the automatic one.
fn titled(ctx: &Ctx, auto: &str) -> Value {
    if ctx.key["title"].as_str().is_some_and(|t| !t.is_empty()) { Value::Null } else { json!(auto) }
}

fn lit(on: bool) -> Value {
    if on { json!(true) } else { Value::Null }
}

fn level_of(me: &Displays, ctx: &Ctx) -> (Option<f64>, String) {
    let want = ctx.str("monitor");
    let list = me.screens.borrow();
    let mine: Vec<&Screen> = list.iter().filter(|s| wants(&want, &s.name, &s.label)).collect();
    let name = match (want.trim(), mine.first()) { ("", _) => "Brightness".to_string(), (_, Some(s)) => s.name.clone(), (w, None) => w.to_string() };
    ((!mine.is_empty()).then(|| (mine.iter().map(|s| s.percent()).sum::<f64>() / mine.len() as f64).round()), name)
}

fn paint_brightness(me: &Displays, ctx: &Ctx) -> Value {
    let (level, name) = level_of(me, ctx);
    json!({"title": titled(ctx, &name), "icon": "i:sun", "value": level.unwrap_or(0.0), "sub": level.map_or("N/A".into(), |v| format!("{v}%"))})
}

fn paint_step(me: &Displays, ctx: &Ctx) -> Value {
    let (level, name) = level_of(me, ctx);
    let on = ctx.str("mode") == "set" && level.is_some_and(|l| (l - ctx.f64("level", 50.0)).abs() < 1.0);
    json!({"title": titled(ctx, &name), "icon": if ctx.str("mode") == "down" { "i:moon" } else { "i:sun" }, "active": lit(on), "sub": level.map_or("N/A".into(), |v| format!("{v}%"))})
}

fn paint_hdr(me: &Displays, ctx: &Ctx) -> Value {
    let want = ctx.str("monitor");
    let list = me.outputs.borrow();
    let mine: Vec<bool> = list.iter().filter(|o| o.on() && wants(&want, &o.name, o.port())).filter_map(Output::hdr).collect();
    let on = mine.iter().filter(|h| **h).count();
    json!({"title": titled(ctx, "HDR"), "active": lit(on > 0 && on == mine.len()),
           "sub": if mine.is_empty() { "N/A".into() } else if on == 0 { "OFF".into() } else if on == mine.len() { "ON".into() } else { format!("{on} OF {}", mine.len()) }})
}

fn paint_arrange(me: &Displays, ctx: &Ctx) -> Value {
    let saved = &ctx.settings["layout"];
    let n = saved["outputs"].as_array().map_or(0, |l| l.iter().filter(|o| o["on"] == true).count());
    json!({"title": titled(ctx, "Monitors"), "active": lit(same(&me.outputs.borrow(), saved, ctx.bool("hdr", true))),
           "sub": if n == 0 { "NOT SET".into() } else { format!("{n} SCREEN{}", if n == 1 { "" } else { "S" }) }})
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let me = Arc::new(Displays { api: api.clone(), screens: watch::channel(vec![]).0, outputs: watch::channel(vec![]).0, users: watch::channel(0).0,
        recheck: Notify::new(), applying: tokio::sync::Mutex::new(()) });
    if cfg!(target_os = "linux") {
        api.task(me.clone().watch_screens());
        api.task(me.clone().watch_outputs());
        let m = me.clone();
        api.on_capture(move || { let me = m.clone(); async move { me.capture().await } });
    }
    api.route("current", |_q: HashMap<String, String>| async move {
        let body = match read_outputs().await.and_then(|l| snapshot(&l)) { Ok(s) => s, Err(e) => json!({"error": format!("{e:#}")}) };
        Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&body)?, cache: Some("no-store".into()) })
    });
    let live = |a: Action, paint: fn(&Displays, &Ctx) -> Value| { let me = me.clone(); a.on_mount(move |ctx| me.clone().live(ctx, paint)) };
    // monitors to choose from: those that can be dimmed, or those with HDR
    let names = |a: Action, dim: bool| { let me = me.clone(); a.on_suggest_async(move |field, _| { let me = me.clone(); async move {
        if field != "monitor" { return vec![]; }
        if dim {
            if let Ok(conn) = zbus::Connection::session().await { let _ = me.read_screens(&conn).await; }
            me.screens.borrow().iter().map(|s| json!(s.name)).collect()
        } else {
            read_outputs().await.unwrap_or_default().iter().filter(|o| o.hdr().is_some()).map(|o| json!(o.name)).collect()
        }
    } }) };
    let monitor = |all: &str| json!({"key": "monitor", "label": "Monitor", "type": "text", "suggest": true, "placeholder": all});
    let (m1, m2, m3, m4) = (me.clone(), me.clone(), me.clone(), me.clone());
    vec![
        names(live(Action::new("brightness", "Brightness Fader").icon("i:sun").size(1, 2)
            .desc("A fader for one monitor's brightness, or all of them together.").fields(json!([monitor("All monitors")]))
            .on_value(move |ctx| { let me = m1.clone(); async move { let v = ctx.value.unwrap_or(50.0).round(); me.set_level(&ctx.str("monitor"), |_| v).await } }), paint_brightness), true),
        names(live(Action::new("dim", "Brightness").icon("i:sun").desc("Steps a monitor's brightness up or down, or sets it to a level.")
            .fields(json!([monitor("All monitors"),
                {"key": "mode", "label": "When pressed", "type": "select", "default": "up",
                 "options": [{"value": "up", "label": "Brighter"}, {"value": "down", "label": "Dimmer"}, {"value": "set", "label": "Set to a level"}]},
                {"key": "step", "label": "Step (%)", "type": "number", "default": 10, "min": 1, "max": 100, "only": {"mode": ["up", "down"]}},
                {"key": "level", "label": "Level (%)", "type": "range", "default": 50, "min": 0, "max": 100, "unit": "%", "only": {"mode": ["set"]}}]))
            .on_press(move |ctx| { let me = m2.clone(); async move {
                let (mode, step, level) = (ctx.str("mode"), ctx.f64("step", 10.0), ctx.f64("level", 50.0));
                me.set_level(&ctx.str("monitor"), |now| match mode.as_str() { "set" => level, "down" => now - step, _ => now + step }).await
            } }), paint_step), true),
        names(live(Action::new("hdr", "HDR").icon("i:monitor").desc("Switches HDR on or off. Lights up while it's on.")
            .fields(json!([monitor("Every monitor with HDR"),
                {"key": "mode", "label": "When pressed", "type": "select", "default": "toggle",
                 "options": [{"value": "toggle", "label": "On / off"}, {"value": "on", "label": "Turn on"}, {"value": "off", "label": "Turn off"}]}]))
            .on_press(move |ctx| { let me = m3.clone(); async move { me.hdr(&ctx.str("monitor"), &ctx.str("mode")).await } }), paint_hdr), false),
        live(Action::new("arrange", "Monitor Arrangement").icon("i:monitor")
            .desc("Switches to a saved arrangement: which monitors are on, where they are, and their resolution and rotation. Lights up while it's in use.")
            .fields(json!([
                {"key": "layout", "label": "Arrangement", "type": "capture", "from": "/p/displays/current", "button": "Use the current arrangement",
                 "help": "Set your monitors up in System Settings first, then press this. Change them back afterwards if you like."},
                {"key": "hdr", "label": "Switch HDR too", "type": "toggle", "default": true},
                {"key": "again", "label": "Pressing it again", "type": "select", "default": "back", "solo": true,
                 "options": [{"value": "back", "label": "Goes back to how it was"}, {"value": "stay", "label": "Does nothing"}]}]))
            .on_press(move |ctx| { let me = m4.clone(); async move {
                me.arrange(&ctx.settings["layout"], ctx.bool("hdr", true), !ctx.quiet && ctx.str("again") != "stay").await
            } }), paint_arrange),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(port: &str, on: bool, x: i64, hdr: Option<bool>) -> Output {
        let mut raw = json!({"name": port, "connected": true, "enabled": on, "currentModeId": "1", "pos": {"x": x, "y": 0}, "scale": 1, "rotation": 1, "priority": if on { 1 + x } else { 0 }, "replicationSource": 0,
            "modes": [{"id": "1", "refreshRate": 239.97, "size": {"width": 2560, "height": 1440}}, {"id": "2", "refreshRate": 60, "size": {"width": 2560, "height": 1440}}]});
        if let Some(h) = hdr { raw["hdr"] = json!(h); raw["wcg"] = json!(h); }
        Output { name: format!("Mon {port}"), raw }
    }

    #[test]
    fn puts_an_arrangement_back() {
        let both = [out("DP-1", true, 0, Some(true)), out("DP-2", true, 5, None)];
        let saved = snapshot(&both).unwrap();
        assert!(same(&both, &saved, true));
        let one = [out("DP-1", true, 0, Some(false)), out("DP-2", false, 0, None)];
        assert!(!same(&one, &saved, true));
        assert_eq!(commands(&one, &saved, true).unwrap().join(" "),
            "output.DP-1.enable output.DP-1.mode.1 output.DP-1.position.0,0 output.DP-1.scale.1 output.DP-1.rotation.none output.DP-1.priority.1 output.DP-1.hdr.enable output.DP-1.wcg.enable \
             output.DP-2.enable output.DP-2.mode.1 output.DP-2.position.5,0 output.DP-2.scale.1 output.DP-2.rotation.none output.DP-2.priority.2");
        let solo = snapshot(&one).unwrap();
        assert!(commands(&both, &solo, false).unwrap().contains(&"output.DP-2.disable".to_string()));
        // only the monitor it turns off is connected: never go dark
        assert!(commands(&both[1..], &solo, false).is_err());
        // moved to another port
        let mut moved = out("DP-9", true, 0, None);
        moved.name = "Mon DP-1".into();
        assert_eq!(commands(&[moved], &solo, false).unwrap()[0], "output.DP-9.enable");
        // everything shifted by the same amount is the same arrangement
        assert!(same(&[out("DP-1", true, 100, Some(true)), out("DP-2", true, 105, None)], &saved, true));
    }

    #[test]
    fn names_monitors() {
        let mut e = vec![0u8; 128];
        e[72..90].copy_from_slice(b"\0\0\0\xfc\0Odyssey G5\n  ");
        assert_eq!(edid_name(&e).as_deref(), Some("Odyssey G5"));
        assert_eq!(edid_name(&[]), None);
        let mut two = [out("DP-1", true, 0, None), out("DP-2", true, 0, None)];
        two[0].name = "DELL".into();
        two[1].name = "DELL".into();
        tell_apart(&mut two);
        assert_eq!((two[0].name.as_str(), two[1].name.as_str()), ("DELL (DP-1)", "DELL (DP-2)"));
        two[0].name = "DELL E207WFP".into();
        assert_eq!(short("Dell Inc. DELL E207WFP", &two).as_deref(), Some("DELL E207WFP"));
    }
}
