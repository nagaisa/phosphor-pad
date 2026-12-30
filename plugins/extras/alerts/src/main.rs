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
        judge("sys:temp", "CPU overheating", sensors::temperature(), limit("temp"), false, 2, "°", "Processor temperature");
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
    api.route("test", move |_q: HashMap<String, String>| {
        let a = a.clone();
        async move {
            let app = a.clone();
            alerts::raise(&app, Alert { id: "sys:test", title: "Test alert", detail: "Nothing is wrong", value: "100%", level: "warn", style: &a.setting_str("style"), ..Default::default() });
            let app2 = app.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(15)).await;
                alerts::clear(&app2, "sys:test");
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
    use super::Watch;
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
}
