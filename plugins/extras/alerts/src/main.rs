//! System alerts: a warning over the deck when the computer or a phone needs attention.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use phosphor_sensors as sensors;
use phosphor_sdk::alerts::{self, Alert};
use phosphor_sdk::{num, Action, PluginApi, RouteResponse};

mod dnd;

const EVERY: u64 = 5; // seconds between checks

/// One thing being watched. `streak` counts checks over the limit, so a short spike stays quiet.
#[derive(Default)]
struct Watch {
    streak: u32,
    on: bool,
}

impl Watch {
    /// Over the limit for `need` checks in a row turns it on; it goes off a little below the limit,
    /// so a value hovering around it doesn't raise the alarm again and again.
    fn check(&mut self, over: bool, recovered: bool, need: u32) -> bool {
        if over {
            self.streak += 1;
            self.on |= self.streak >= need;
        } else {
            self.streak = 0;
            self.on &= !recovered;
        }
        self.on
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    First,
    Second,
}

/// One temperature warning: the start of its settings' names, its alert's id, and what it says.
struct Hot {
    key: &'static str,
    id: &'static str,
    test: &'static str,
    title: &'static str,
    detail: &'static str,
}

/// The first and second warning, for the processor and the graphics card.
const CPU: [Hot; 2] = [
    Hot { key: "temp_warn", id: "sys:temp-warn", test: "sys:test-temp-warn", title: "CPU getting hot", detail: "Processor temperature" },
    Hot { key: "temp", id: "sys:temp", test: "sys:test-temp", title: "CPU overheating", detail: "Processor temperature" },
];
const GPU: [Hot; 2] = [
    Hot { key: "gpu_temp_warn", id: "sys:gpu-temp-warn", test: "sys:test-gpu-temp-warn", title: "GPU getting hot", detail: "Graphics card temperature" },
    Hot { key: "gpu_temp", id: "sys:gpu-temp", test: "sys:test-gpu-temp", title: "GPU overheating", detail: "Graphics card temperature" },
];

/// The two temperature warnings of the processor, or of the graphics card.
#[derive(Default)]
struct Heat {
    first: Watch,
    second: Watch,
    /// The second one came up during this hot spell, so the first has nothing to add while it cools down
    peaked: bool,
}

impl Heat {
    /// Which of the two should be up now: never both.
    fn check(&mut self, t: Option<f64>, first: Option<f64>, second: Option<f64>) -> Option<Stage> {
        let on = |w: &mut Watch, limit: Option<f64>| match (t, limit) {
            (Some(t), Some(l)) => w.check(t >= l, t < l - 3.0, 2),
            _ => w.check(false, true, 2),
        };
        let (one, two) = (on(&mut self.first, first), on(&mut self.second, second));
        self.peaked = two || (self.peaked && one);
        if two { Some(Stage::Second) } else if one && !self.peaked { Some(Stage::First) } else { None }
    }
}

/// Puts up a temperature warning the way its settings say.
fn raise_heat(api: &PluginApi, id: &str, hot: &Hot, t: f64) {
    let s = |k: &str| api.setting_str(&format!("{}{k}", hot.key));
    let (title, own) = (s("_title"), s("_style"));
    let title = match title.trim() { "" => hot.title, t => t };
    let style = if own.is_empty() || own == "same" { api.setting_str("style") } else { own };
    let sound = if s("_sound") == "alarm" { "/sounds/alarm.mp3" } else { "" };
    alerts::raise(api, Alert { id, title, detail: hot.detail, value: &format!("{t:.0}°"), level: "warn", style: &style, sound, volume: 80, ..Default::default() });
}

/// Phones and tablets paired in KDE Connect: (id, name, charge %, charging).
async fn phones() -> zbus::Result<Vec<(String, String, i32, bool)>> {
    let conn = zbus::Connection::session().await?;
    let bus = zbus::Proxy::new(&conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await?;
    let running: bool = bus.call("NameHasOwner", &("org.kde.kdeconnect",)).await?;
    if !running {
        return Ok(vec![]); // asking would start it
    }
    let daemon = zbus::Proxy::new(&conn, "org.kde.kdeconnect", "/modules/kdeconnect", "org.kde.kdeconnect.daemon").await?;
    let ids: Vec<String> = daemon.call("devices", &(true, true)).await?; // reachable and paired
    let mut out = vec![];
    for id in ids {
        let path = format!("/modules/kdeconnect/devices/{id}");
        let dev = zbus::Proxy::new(&conn, "org.kde.kdeconnect", path.clone(), "org.kde.kdeconnect.device").await?;
        let bat = zbus::Proxy::new(&conn, "org.kde.kdeconnect", format!("{path}/battery"), "org.kde.kdeconnect.device.battery").await?;
        let (Ok(charge), Ok(charging)) = (bat.get_property::<i32>("charge").await, bat.get_property::<bool>("isCharging").await) else { continue };
        if charge >= 0 {
            out.push((id, dev.get_property::<String>("name").await.unwrap_or_else(|_| "Phone".into()), charge, charging));
        }
    }
    Ok(out)
}

async fn run(api: Arc<PluginApi>) {
    let mut watches: HashMap<String, Watch> = HashMap::new();
    let (mut cpu, mut gpu) = (Heat::default(), Heat::default());
    let mut prev = sensors::cpu_times();
    let mut n = 0u64;
    let mut settings = api.watch_settings();
    let mut phone_ids: Vec<String> = vec![];
    loop {
        let app = api.clone();
        let cfg = api.settings();
        let limit = |k: &str| num(&cfg[k]).filter(|v| *v > 0.0);
        let style = cfg["style"].as_str().unwrap_or("full").to_string();
        let mut judge = |id: &str, title: &str, value: Option<f64>, limit: Option<f64>, low: bool, need: u32, unit: &str, detail: &str| {
            let w = watches.entry(id.into()).or_default();
            let on = match (value, limit) {
                (Some(v), Some(l)) if low => w.check(v <= l, v > l + 3.0, need),
                (Some(v), Some(l)) => w.check(v >= l, v < l - 3.0, need),
                _ => w.check(false, true, need),
            };
            if on {
                alerts::raise(&app, Alert { id, title, detail, value: &format!("{:.0}{unit}", value.unwrap_or(0.0)), level: "warn", style: &style, ..Default::default() });
            } else {
                alerts::clear(&app, id);
            }
        };
        let gpu_temp = if GPU.iter().any(|h| limit(h.key).is_some()) { sensors::gpu_temperature().await } else { None };
        for (heat, hot, t) in [(&mut cpu, &CPU, sensors::temperature()), (&mut gpu, &GPU, gpu_temp)] {
            let up = heat.check(t, limit(hot[0].key), limit(hot[1].key));
            for (stage, h) in [Stage::First, Stage::Second].into_iter().zip(hot) {
                if up == Some(stage) { raise_heat(&app, h.id, h, t.unwrap_or(0.0)); } else { alerts::clear(&app, h.id); }
            }
        }
        judge("sys:memory", "Memory almost full", sensors::memory(), limit("memory"), false, 3, "%", "Memory in use");
        let cur = sensors::cpu_times();
        let load = cur.zip(prev).filter(|(c, p)| c.1 > p.1).map(|(c, p)| 100.0 * (1.0 - c.0.saturating_sub(p.0) as f64 / (c.1 - p.1) as f64));
        prev = cur;
        judge("sys:cpu", "CPU overloaded", load, limit("cpu"), false, 12, "%", "Busy for over a minute");
        if n.is_multiple_of(12) { // once a minute is plenty for these
            let disk = tokio::task::spawn_blocking(sensors::disk).await.ok().flatten();
            judge("sys:disk", "Disk almost full", disk, limit("disk"), false, 1, "%", "Home folder's disk in use");
            let low = limit("phone");
            let found = match low {
                Some(_) => tokio::time::timeout(Duration::from_secs(4), phones()).await.ok().and_then(Result::ok).unwrap_or_default(),
                None => vec![],
            };
            let mut ids = vec![];
            for (id, name, charge, charging) in found {
                let id = format!("phone:{id}");
                judge(&id, "Battery low", Some(charge as f64), low.filter(|_| !charging), true, 1, "%", &name);
                ids.push(id);
            }
            for gone in phone_ids.iter().filter(|i| !ids.contains(i)) {
                judge(gone, "", None, None, true, 1, "", ""); // out of reach
            }
            phone_ids = ids;
        }
        n += 1;
        drop(app);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(EVERY)) => {}
            _ = settings.changed() => n = 0, // check everything against the new limits now
        }
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    if cfg!(target_os = "linux") {
        api.task(run(api.clone()));
    }
    let a = api.clone();
    api.route("test", move |q: HashMap<String, String>| {
        let a = a.clone();
        async move {
            let app = a.clone();
            let level = q.get("level").map_or("", String::as_str);
            let id = match CPU.iter().chain(&GPU).find(|h| h.key == level) {
                Some(hot) => {
                    let t = num(&a.settings()[hot.key]).filter(|t| *t > 0.0).unwrap_or(90.0);
                    for other in CPU.iter().chain(&GPU).filter(|h| h.key != level) {
                        alerts::clear(&app, other.test);
                    }
                    raise_heat(&app, hot.test, hot, t);
                    hot.test
                }
                None => "sys:test",
            };
            if id == "sys:test" {
                alerts::raise(&app, Alert { id, title: "Test alert", detail: "Nothing is wrong", value: "100%", level: "warn", style: &a.setting_str("style"), ..Default::default() });
            }
            let app2 = app.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(15)).await;
                alerts::clear(&app2, id);
            });
            Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: b"{\"ok\":true}".to_vec(), cache: None })
        }
    });
    let a = api.clone();
    vec![dnd::action(api), Action::new("status", "Alert Status").icon("i:bell").desc("Shows whether anything needs attention. Press to dismiss the alerts.")
        .on_press(move |_ctx| {
            let a = a.clone();
            async move { alerts::dismiss_all(&a); Ok(()) }
        })
        .on_mount(|ctx| async move {
            let mut all = ctx.plugin.follow("phosphor/alerts");
            loop {
                let now = all.get();
                    let list: Vec<Value> = now["list"].as_array().cloned().unwrap_or_default();
                let first = list.first().map(|a| a["title"].as_str().unwrap_or("").to_uppercase());
                ctx.set(json!({"view": "text", "big": if list.is_empty() { "OK".to_string() } else { list.len().to_string() },
                               "sub": first.unwrap_or_else(|| "ALL CLEAR".into()), "alert": if list.is_empty() { Value::Null } else { json!(true) }}));
                all.next().await;
            }
        }),
        Action::new("recent", "Recent Alerts").icon("i:history")
            .desc("The alerts that came up lately, with how many are new. Press to see the list on this device; tap one to show it again.")
            .on_press(|ctx| async move {
                if let Some(c) = &ctx.client {
                    c.send(&json!({"t": "recent-alerts"}));
                }
                Ok(())
            })
            .on_mount(|ctx| async move {
                let mut all = ctx.plugin.follow("phosphor/alerts");
                loop {
                    let now = all.get();
                        let new = now["unseen"].as_u64().unwrap_or(0);
                    let last = Some(now["last"].clone()).filter(|l| !l.is_null());
                    let sub = match (&last, new) {
                        (None, _) => "NONE YET".to_string(),
                        (Some(_), 0) => "RECENT".to_string(),
                        (Some(a), _) => a["title"].as_str().unwrap_or("").to_uppercase(),
                    };
                    ctx.set(json!({"view": "text", "big": if new > 0 { format!("{new} NEW") } else { "ALERTS".into() }, "sub": sub,
                                   "image": if new > 0 { last.as_ref().map(|a| a["image"].clone()).unwrap_or(Value::Null) } else { Value::Null },
                                   "active": if new > 0 { json!(true) } else { Value::Null }}));
                    all.next().await;
                }
            })]
}

#[cfg(test)]
mod tests {
    use super::{Heat, Stage, Watch};
    #[test]
    fn spikes_stay_quiet_and_recovery_needs_a_margin() {
        let mut w = Watch::default();
        assert!(!w.check(true, false, 2));
        assert!(!w.check(false, true, 2)); // a spike
        assert!(!w.check(true, false, 2));
        assert!(w.check(true, false, 2));
        assert!(w.check(false, false, 2)); // just under the limit: still on
        assert!(!w.check(false, true, 2));
    }

    #[test]
    fn two_temperature_warnings() {
        let run = |temps: &[f64], a: Option<f64>, b: Option<f64>| {
            let mut h = Heat::default();
            temps.iter().map(|t| h.check(Some(*t), a, b).map_or('-', |w| if w == Stage::Second { '2' } else { '1' })).collect::<String>()
        };
        // up through both, and quiet on the way down until it has cooled off
        assert_eq!(run(&[80.0, 86.0, 86.0, 96.0, 96.0, 93.0, 90.0, 86.0, 81.0, 86.0, 86.0], Some(85.0), Some(95.0)), "--1122---" .to_string() + "-1");
        assert_eq!(run(&[97.0, 97.0], Some(85.0), Some(95.0)), "-2", "straight to the second");
        assert_eq!(run(&[97.0, 97.0], Some(85.0), None), "-1", "second off");
        assert_eq!(run(&[90.0, 90.0, 97.0, 97.0], None, Some(95.0)), "---2", "first off");
        assert_eq!(run(&[92.0, 92.0, 97.0, 97.0], Some(95.0), Some(90.0)), "-222", "the wrong way round");
    }
}
