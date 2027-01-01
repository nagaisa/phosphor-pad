//! Live keys that show information: clock, computer stats, counter and stopwatch.

mod fans;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

use serde_json::{json, Value};

use fans::{Controls, Fans, Which};
use phosphor_sensors as sensors;
use phosphor_sdk::{now_secs, num, Action, Ctx, PluginApi, RouteResponse, Storage};

fn uptime() -> Option<f64> {
    std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()
}

static LAST_CPU: Mutex<Option<(u64, u64)>> = Mutex::new(None);

/// CPU use since the last call (the status line asks every few seconds); measured over ¼ s the first time.
fn cpu_since_last() -> Option<f64> {
    let pct = |a: (u64, u64), b: (u64, u64)| (b.1 > a.1).then(|| 100.0 * (1.0 - (b.0.saturating_sub(a.0)) as f64 / (b.1 - a.1) as f64));
    let now = sensors::cpu_times()?;
    let prev = LAST_CPU.lock().replace(now);
    match prev {
        Some(p) if now.1 > p.1 => pct(p, now),
        _ => {
            std::thread::sleep(Duration::from_millis(250));
            let later = sensors::cpu_times()?;
            *LAST_CPU.lock() = Some(later);
            pct(now, later)
        }
    }
}

/// CPU, memory, temperature and uptime in one go, for the status line.
fn summary() -> Value {
    let r = |v: Option<f64>| v.map(|x| (x * 10.0).round() / 10.0);
    json!({"cpu": r(cpu_since_last()), "memory": r(sensors::memory()), "temp": r(sensors::temperature()), "uptime": uptime().map(f64::round)})
}

fn counter_name(settings: &Value, key_id: &str) -> String {
    match settings["name"].as_str() {
        Some(n) if !n.is_empty() => format!("count:{n}"),
        _ => format!("count:{key_id}"),
    }
}

fn paint_counters(api: &Arc<PluginApi>, name: &str) {
    let v = api.storage.get(name);
    let text = match num(&v) {
        Some(n) if n.fract() == 0.0 => format!("{}", n as i64),
        Some(n) => format!("{n}"),
        None => "0".into(),
    };
    for (_p, k) in api.keys_using("counter") {
        if counter_name(&k["settings"], k["id"].as_str().unwrap_or("")) == name {
            let sub = k["settings"]["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("COUNT").to_string();
            api.set_key(k["id"].as_str().unwrap_or(""), json!({"view": "text", "big": text, "sub": sub}));
        }
    }
}

fn timer_key(settings: &Value) -> String {
    format!("timer:{}", settings["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("default"))
}

/// One reading for a System Monitor key.
#[derive(Default)]
struct Reading {
    value: Option<f64>, // 0–100, for the bar
    big: String,
    sub: String,
    alert: bool,
}

async fn stat(ctx: Ctx, fans: Arc<Fans>) -> anyhow::Result<()> {
    let kind = ctx.str("stat");
    let path = ctx.str("path").trim().to_string();
    let home = std::env::var("HOME").unwrap_or("/".into());
    let folder = match path.strip_prefix('~') { _ if path.is_empty() => home.clone(), Some(rest) => format!("{home}{rest}"), None => path.clone() };
    // what to call the drive: its folder's name
    let drive = if path.is_empty() { "DISK".to_string() } else { std::path::Path::new(&folder).file_name().map_or("/".into(), |n| n.to_string_lossy().to_uppercase()) };
    let graph = matches!(kind.as_str(), "" | "cpu" | "gpu" | "net_down" | "net_up");
    let mut prev = sensors::cpu_times();
    let mut net = sensors::NetMeter::default();
    net.read();
    let mut history: Vec<f64> = vec![];
    let which = Which::of(&kind);
    let mut fans_changed = fans.watch();
    loop {
        ctx.rest().await; // nobody looking: no need to measure
        let mut wait = 3000;
        let mut r = Reading { big: "–".into(), ..Default::default() };
        let percent = |v: Option<f64>, sub: &str, limit: f64| Reading { value: v, big: v.map_or("–".into(), |v| format!("{v:.0}%")), sub: sub.into(), alert: v.is_some_and(|v| v > limit) };
        let degrees = |t: Option<f64>, sub: &str, limit: f64| Reading { value: t.map(|t| t.min(100.0)), big: t.map_or("–".into(), |t| format!("{t:.0}°")), sub: sub.into(), alert: t.is_some_and(|t| t > limit) };
        match kind.as_str() {
            "memory" => r = percent(sensors::memory(), "RAM", 90.0),
            "temp" => r = degrees(sensors::temperature(), "TEMP", 90.0),
            // a graphics card at full load is doing its job, so only heat and full memory are worth a warning
            "gpu" => { r = percent(sensors::gpu(true).await.and_then(|g| g.busy), "GPU", 101.0); wait = 0; }
            "gpu_temp" => r = degrees(sensors::gpu(false).await.and_then(|g| g.temp), "GPU TEMP", 90.0),
            "gpu_memory" => {
                let g = sensors::gpu(false).await.unwrap_or_default();
                r = percent(g.used.zip(g.total).filter(|x| x.1 > 0.0).map(|(u, t)| 100.0 * u / t), "VRAM", 95.0);
            }
            "gpu_power" => {
                r.sub = "GPU POWER".into();
                if let Some(w) = sensors::gpu(false).await.and_then(|g| g.watts) {
                    r.big = format!("{w:.0} W");
                }
            }
            "net" | "net_down" | "net_up" => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                wait = 0;
                let s = net.read();
                if s.is_none() && !net.online() {
                    r.sub = "OFFLINE".into();
                    history.clear();
                } else {
                    let (down, up) = s.unwrap_or_default();
                    (r.big, r.sub) = match kind.as_str() {
                        "net" => (format!("↓ {}", sensors::speed(down)), format!("↑ {}/s", sensors::speed(up))),
                        "net_up" => (sensors::speed(up), "↑ UP /s".into()),
                        _ => (sensors::speed(down), "↓ DOWN /s".into()),
                    };
                    r.value = Some(if kind == "net_up" { up } else { down });
                }
            }
            "disk" | "disk_free" => {
                wait = 10_000;
                r.sub = drive.clone();
                match sensors::storage(&folder).await {
                    sensors::Storage::Ok(s) => {
                        let free = kind == "disk_free";
                        r = Reading { value: Some(s.percent), big: if free { sensors::size(s.free) } else { format!("{:.0}%", s.percent) }, sub: if free { format!("{drive} FREE") } else { drive.clone() }, alert: s.percent > 90.0 };
                    }
                    sensors::Storage::Missing => r.big = "NOT CONNECTED".into(),
                    sensors::Storage::NoAnswer => r.big = "NO ANSWER".into(),
                }
            }
            "uptime" => {
                let s = uptime().unwrap_or(0.0) as u64;
                let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
                r.big = if d > 0 { format!("{d}d {h}h") } else { format!("{h}h {m}m") };
                r.sub = "UPTIME".into();
                wait = 30_000;
            }
            _ => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                wait = 0;
                let cur = sensors::cpu_times();
                let v = cur.zip(prev).filter(|(c, p)| c.1 > p.1).map(|(c, p)| 100.0 * (1.0 - c.0.saturating_sub(p.0) as f64 / (c.1 - p.1) as f64));
                prev = cur;
                r = percent(v, "CPU", 90.0);
            }
        }
        let full = which.and_then(|w| fans.left(w));
        if let Some(left) = full {
            r.sub = left.map_or("FANS MAX".into(), |s| format!("FANS {}:{:02}", s.ceil() as u64 / 60, s.ceil() as u64 % 60));
            wait = 1000;
        }
        if let Some(v) = r.value {
            history.push(v);
            if history.len() > 24 {
                history.remove(0);
            }
        }
        // network speed has no 100%: measure it against the fastest of the last half minute
        let top = if kind.starts_with("net") { history.iter().copied().fold(100_000.0, f64::max) } else { 100.0 };
        let scaled = |v: &f64| (v / top * 100.0).round() as i64;
        ctx.set(json!({
            // both directions need both lines, even on a key with its own title
            "view": if kind == "net" || kind == "gpu_power" { "text" } else { "meter" }, "big": r.big, "sub": r.sub, "value": r.value.as_ref().map(scaled),
            "history": if graph && r.value.is_some() { json!(history.iter().map(scaled).collect::<Vec<_>>()) } else { Value::Null },
            "alert": if r.alert { json!(true) } else { Value::Null },
            "active": if full.is_some() { json!(true) } else { Value::Null },
        }));
        if wait > 0 {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(wait)) => {}
                _ = fans_changed.changed(), if which.is_some() => {}
            }
        }
    }
}

/// A long press on a temperature key: its fans to full speed, or back. Taps do nothing.
async fn fans_pressed(ctx: Ctx, fans: Arc<Fans>) -> anyhow::Result<()> {
    let Some(w) = Which::of(&ctx.str("stat")).filter(|_| ctx.str("_press") == "hold" && ctx.bool("fans", false)) else { return Ok(()) };
    let minutes = ctx.f64("fans_minutes", 10.0).clamp(0.0, 1440.0);
    let f = fans.clone();
    if !tokio::task::spawn_blocking(move || f.toggle(w, (minutes > 0.0).then_some(minutes * 60.0))).await?? {
        ctx.toast(&format!("{} fans back to normal", w.name()), "info");
        return Ok(());
    }
    ctx.toast(&format!("{} fans to full speed {}", w.name(), if minutes > 0.0 { format!("for {minutes} min. Hold again to stop") } else { "until you hold it again".into() }), "success");
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await; // they take a while to get there
        if let Ok(Some(m)) = tokio::task::spawn_blocking(move || fans.too_slow(w)).await {
            ctx.toast(&m, "warn");
        }
    });
    Ok(())
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    api.route("summary", |_q: HashMap<String, String>| async move {
        let v = tokio::task::spawn_blocking(summary).await.unwrap_or_else(|_| json!({}));
        Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&v)?, cache: None })
    });
    let fans = Fans::new(Controls::from_env(), Storage::open(api.data_dir.join("fans.json")));
    api.task(fans.clone().run());
    let (f1, f2) = (fans.clone(), fans);
    let (a1, a2, a3, a4) = (api.clone(), api.clone(), api.clone(), api.clone());
    vec![
        Action::new("clock", "Clock").icon("i:clock").desc("Shows the time and/or date.")
            .fields(json!([
                {"key": "format", "label": "Show", "type": "select", "default": "time",
                 "options": [{"value": "time", "label": "Time"}, {"value": "date", "label": "Date"}, {"value": "both", "label": "Time + date"}]},
                {"key": "hour12", "label": "12-hour clock", "type": "toggle", "default": false},
                {"key": "seconds", "label": "Seconds", "type": "toggle", "default": false},
            ]))
            .on_mount(|ctx| async move {
                let h12 = ctx.bool("hour12", false);
                let secs = ctx.bool("seconds", false);
                let format = ctx.str("format");
                loop {
                    let now = chrono::Local::now();
                    let fmt = format!("{}{}", if h12 { "%-I:%M" } else { "%H:%M" }, if secs { ":%S" } else { "" });
                    let t = now.format(&fmt).to_string();
                    let d = now.format("%a %d %b").to_string();
                    let sub = if format == "both" { json!(d) } else if h12 && format == "time" { json!(now.format("%p").to_string()) } else { Value::Null };
                    ctx.set(json!({"view": "text", "big": if format == "date" { d.clone() } else { t }, "sub": sub}));
                    let ms = if secs { 1000 } else { 1000 - now.timestamp_subsec_millis() as u64 + 20 };
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
            }),
        Action::new("stat", "System Monitor").icon("i:cpu").desc("Processor, memory, graphics card, network speed, storage or uptime.")
            .fields(json!([
                {"key": "stat", "label": "Show", "type": "select", "default": "cpu", "options": [
                    {"value": "cpu", "label": "CPU"}, {"value": "temp", "label": "CPU temperature"}, {"value": "memory", "label": "Memory"},
                    {"value": "gpu", "label": "Graphics card"}, {"value": "gpu_temp", "label": "Graphics card temperature"},
                    {"value": "gpu_memory", "label": "Graphics card memory"}, {"value": "gpu_power", "label": "Graphics card power"},
                    {"value": "net", "label": "Network: down and up"}, {"value": "net_down", "label": "Network: download"}, {"value": "net_up", "label": "Network: upload"},
                    {"value": "disk", "label": "Storage: used"}, {"value": "disk_free", "label": "Storage: free"}, {"value": "uptime", "label": "Uptime"}]},
                {"key": "path", "label": "Drive or folder", "type": "text", "suggest": true, "placeholder": "Home folder", "only": {"stat": ["disk", "disk_free"]},
                 "help": "Pick a drive or network folder from the list (it has to be connected to show up there), or type a folder."},
                {"key": "fans", "label": "Hold for full fan speed", "type": "toggle", "default": false, "only": {"stat": ["temp", "gpu_temp"]},
                 "help": "A long press runs the CPU's or graphics card's fans at full speed; another puts them back. The graphics card needs LACT. CPU fans work on Dell and Alienware computers, after a small setup: see Fans in docs/SETUP.md."},
                {"key": "fans_minutes", "label": "Full speed for (minutes)", "type": "number", "default": 10, "min": 0, "max": 1440, "only": {"stat": ["temp", "gpu_temp"], "fans": [true]},
                 "help": "0 keeps going until you hold the key again."}]))
            .holds_when("fans")
            .on_press(move |ctx| fans_pressed(ctx, f1.clone()))
            .on_suggest(|field, _| if field == "path" { sensors::mounts() } else { vec![] })
            .on_mount(move |ctx| stat(ctx, f2.clone())),
        Action::new("counter", "Counter").icon("i:hash").desc("Counts presses. Keys with the same name share a count.")
            .fields(json!([
                {"key": "step", "label": "Add per press", "type": "number", "default": 1, "help": "0 makes a reset key."},
                {"key": "name", "label": "Counter name", "type": "text", "placeholder": "Not shared"},
            ]))
            .on_press(move |ctx| {
                let api = a1.clone();
                async move {
                    let name = counter_name(&ctx.settings, &ctx.key_id);
                    let step = ctx.f64("step", 1.0);
                    let val = if step == 0.0 { 0.0 } else { num(&api.storage.get(&name)).unwrap_or(0.0) + step };
                    api.storage.set(&name, if val.fract() == 0.0 { json!(val as i64) } else { json!(val) });
                    paint_counters(&api, &name);
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let api = a2.clone();
                async move {
                    paint_counters(&api, &counter_name(&ctx.settings, &ctx.key_id));
                    std::future::pending::<()>().await;
                    Ok(())
                }
            }),
        Action::new("timer", "Stopwatch").icon("i:timer").desc("Press to start or pause. A second key set to Reset clears it.")
            .fields(json!([
                {"key": "mode", "label": "On press", "type": "select", "default": "toggle",
                 "options": [{"value": "toggle", "label": "Start / pause"}, {"value": "reset", "label": "Reset"}]},
                {"key": "name", "label": "Stopwatch name", "type": "text", "default": "default"},
            ]))
            .on_press(move |ctx| {
                let api = a3.clone();
                async move {
                    let k = timer_key(&ctx.settings);
                    let t = api.storage.get(&k);
                    let elapsed = num(&t["elapsed"]).unwrap_or(0.0);
                    let started = num(&t["started"]);
                    let next = if ctx.str("mode") == "reset" {
                        json!({"elapsed": 0, "started": null})
                    } else if let Some(s) = started {
                        json!({"elapsed": elapsed + now_secs() - s, "started": null})
                    } else {
                        json!({"elapsed": elapsed, "started": now_secs()})
                    };
                    api.storage.set(&k, next);
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let api = a4.clone();
                async move {
                    if ctx.str("mode") == "reset" {
                        ctx.set(json!({"icon": "i:refresh", "sub": "RESET"}));
                        std::future::pending::<()>().await;
                    }
                    let k = timer_key(&ctx.settings);
                    loop {
                        let t = api.storage.get(&k);
                        let started = num(&t["started"]);
                        let s = (num(&t["elapsed"]).unwrap_or(0.0) + started.map_or(0.0, |s| now_secs() - s)) as u64;
                        let (h, m, sec) = (s / 3600, s % 3600 / 60, s % 60);
                        let big = if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") };
                        ctx.set(json!({"view": "text", "big": big, "sub": if started.is_some() { "RUNNING" } else { "PAUSED" },
                                       "active": if started.is_some() { json!(true) } else { Value::Null }}));
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }),
    ]
}
