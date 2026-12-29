//! Timer keys (part of the Timers plugin): tap to pick how long, on the deck itself. While it runs, a tap opens the
//! same panel to pause it, change it or cancel. It rings like an Alarm key (alarm.rs).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde_json::{json, Value};

use phosphor_sdk::{alerts, now_secs, num, Action, Ctx, PluginApi, RouteResponse};

use crate::alarm::{ring_alert, ring_fields, LOCK, RINGS};
use crate::clock;

const LONGEST: f64 = 359_999.0; // 99:59:59

fn store_key(ctx: &Ctx) -> String {
    let name = ctx.str("name");
    if name.trim().is_empty() { format!("set:key:{}", ctx.key_id) } else { format!("set:name:{}", name.trim().to_lowercase()) }
}

/// { run: "idle" | "on" | "paused" | "ring", total, end (since 1970), left, ring (since when), missed }, in seconds
fn load(api: &PluginApi, key: &str) -> Value {
    let v = api.storage.get(key);
    if v.is_object() { v } else { json!({"run": "idle"}) }
}

fn f(t: &Value, k: &str) -> f64 {
    num(&t[k]).unwrap_or(0.0)
}

/// Seconds to go.
fn left(t: &Value, now: f64) -> f64 {
    match t["run"].as_str() {
        Some("on") => (f(t, "end") - now).max(0.0),
        Some("paused") => f(t, "left"),
        _ => 0.0,
    }
}

/// What a button on the panel (or on the alert) does.
fn change(t: &Value, what: &str, secs: f64, now: f64) -> anyhow::Result<Value> {
    let run = t["run"].as_str().unwrap_or("idle");
    let mut t = t.clone();
    match (what, run) {
        ("start", _) => {
            if !(1.0..=LONGEST).contains(&secs) {
                bail!("Set a time first");
            }
            t = json!({"run": "on", "total": secs, "end": now + secs});
        }
        // longer or shorter: a shorter one still has a second to go
        ("add", "on" | "paused") => {
            let to = (left(&t, now) + secs).clamp(1.0, LONGEST);
            if run == "on" { t["end"] = json!(now + to) } else { t["left"] = json!(to) }
            t["full"] = json!(to.max(if f(&t, "full") > 0.0 { f(&t, "full") } else { f(&t, "total") }));
        }
        ("pause", "on") => { t["left"] = json!(left(&t, now)); t["run"] = json!("paused"); }
        ("resume", "paused") => { t["end"] = json!(now + left(&t, now)); t["run"] = json!("on"); }
        ("cancel", _) => t = json!({"run": "idle", "total": t["total"]}), // the panel starts from the same time again
        _ => {} // it ended, or someone else was first
    }
    Ok(t)
}

/// For the panel: what's going on, with `end` in ms.
fn public(t: &Value) -> Value {
    json!({"run": t["run"], "end": (f(t, "end") * 1000.0).round(), "left": f(t, "left"), "total": f(t, "total")})
}

async fn press(ctx: Ctx) -> anyhow::Result<()> {
    let _l = LOCK.lock();
    // the button on the alert: some more minutes
    if let Some(key) = ctx.settings["_snooze"].as_str().filter(|k| k.starts_with("set:")) {
        let secs = ctx.f64("minutes", 5.0).clamp(1.0, 120.0) * 60.0;
        let mut t = change(&json!({}), "start", secs, now_secs())?;
        t["full"] = json!(secs);
        t["total"] = load(&ctx.plugin, key)["total"].clone(); // next time, the panel has the time that was picked
        ctx.plugin.storage.set(key, t);
        alerts::clear(&ctx.plugin, &format!("timer:{key}"));
        return Ok(());
    }
    let key = store_key(&ctx);
    let t = load(&ctx.plugin, &key);
    if t["run"] == "ring" {
        ctx.plugin.storage.set(&key, change(&t, "cancel", 0.0, 0.0)?);
        alerts::clear(&ctx.plugin, &format!("timer:{key}"));
        return Ok(());
    }
    let Some(c) = &ctx.client else { bail!("Tap the key on a deck to set the timer") };
    c.send(&json!({"t": "timer", "id": ctx.key_id, "route": ctx.plugin.url("timer"), "key": key, "timer": public(&t),
                   "title": ctx.key["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Timer")}));
    Ok(())
}

/// Rings when it's up, and stops when dismissed or after a while. Returns how it is now.
fn step(ctx: &Ctx, key: &str) -> Value {
    let _l = LOCK.lock();
    let mut t = load(&ctx.plugin, key);
    let (now, id) = (now_secs(), format!("timer:{key}"));
    if t["run"] == "on" && f(&t, "end") <= now {
        let late = now - f(&t, "end") > RINGS;
        t = json!({"run": if late { "idle" } else { "ring" }, "total": t["total"], "ring": now, "missed": late});
        ctx.plugin.storage.set(key, t.clone());
        if !late {
            ring_alert(ctx, key, "Time’s up", &format!("{} timer", clock(f(&t, "total"))), "timers.timer", |m| format!("{m} more min"));
        }
    } else if t["run"] == "ring" {
        let long = now - f(&t, "ring") > RINGS;
        if long || !alerts::raised(&ctx.plugin, &id) {
            t = json!({"run": "idle", "total": t["total"], "missed": long});
            ctx.plugin.storage.set(key, t.clone());
            alerts::clear(&ctx.plugin, &id);
        }
    }
    t
}

async fn show(ctx: Ctx) -> anyhow::Result<()> {
    let key = store_key(&ctx);
    loop {
        let t = step(&ctx, &key);
        let run = t["run"].as_str().unwrap_or("idle");
        let (to_go, total) = (left(&t, now_secs()), f(&t, "total"));
        let full = if f(&t, "full") > 0.0 { f(&t, "full") } else { total };
        let yes = |b: bool| if b { json!(true) } else { Value::Null };
        let going = matches!(run, "on" | "paused");
        ctx.set(json!({"view": "text", "timer": public(&t),
            "big": match run { "idle" if total > 0.0 => clock(total), "idle" => "--:--".into(), _ => clock(to_go) },
            "sub": match run { "on" => "RUNNING", "paused" => "PAUSED", "ring" => "RINGING", _ if t["missed"] == true => "MISSED", _ => "TAP TO SET" },
            "fill": if going && full > 0.0 { json!((to_go / full * 100.0).clamp(0.0, 100.0).round()) } else { Value::Null },
            "active": yes(run == "on"), "alert": yes(run == "ring")}));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// From the panel: ?key&do=start|add|pause|resume|cancel&secs
fn save(api: &Arc<PluginApi>, q: &HashMap<String, String>) -> anyhow::Result<Value> {
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let key = Some(get("key")).filter(|k| k.starts_with("set:")).ok_or_else(|| anyhow!("Which timer?"))?;
    let secs = get("secs").parse::<f64>().ok().filter(|s| s.is_finite()).unwrap_or(0.0);
    let _l = LOCK.lock();
    let t = change(&load(api, key), get("do"), secs, now_secs())?;
    api.storage.set(key, t.clone());
    if t["run"] != "ring" {
        alerts::clear(api, &format!("timer:{key}"));
    }
    Ok(public(&t))
}

pub fn route(api: &Arc<PluginApi>) {
    let a = api.clone();
    api.route("timer", move |q| {
        let a = a.clone();
        async move { Ok(RouteResponse::json(&save(&a, &q)?)) }
    });
}

pub fn action() -> Action {
    let mut fields = vec![json!({"key": "snooze", "label": "“More minutes” button", "type": "number", "default": 5, "min": 0, "max": 120,
                                 "help": "How many minutes the button on the alert adds. 0 leaves it out."})];
    fields.extend(ring_fields("Time’s up", "5:00 timer", "{} more min"));
    fields.push(json!({"key": "name", "label": "Timer name", "type": "text", "placeholder": "Only this key", "help": "Keys with the same name are the same timer."}));
    Action::new("timer", "Timer").icon("i:timer").desc("Tap to pick how long, right on the deck. Tap again to pause, change or cancel it. Rings until you dismiss it.")
        .fields(Value::Array(fields))
        .on_press(press)
        .on_mount(show)
        .background() // it rings from here
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons() {
        let go = |t: &Value, what: &str, secs: f64, now: f64| change(t, what, secs, now).unwrap();
        let t = go(&json!({"run": "idle"}), "start", 300.0, 1000.0);
        assert_eq!((t["run"].as_str(), left(&t, 1100.0)), (Some("on"), 200.0));
        let t = go(&t, "pause", 0.0, 1100.0);
        assert_eq!(left(&t, 9999.0), 200.0);
        let t = go(&t, "add", 60.0, 9999.0);
        let t = go(&t, "resume", 0.0, 2000.0);
        assert_eq!(left(&t, 2000.0), 260.0);
        let t = go(&t, "add", -600.0, 2000.0);
        assert_eq!(left(&t, 2000.0), 1.0);
        assert_eq!(go(&t, "resume", 0.0, 2000.0), t); // it is running already
        let t = go(&t, "cancel", 0.0, 2000.0);
        assert_eq!((t["run"].as_str(), f(&t, "total"), left(&t, 2000.0)), (Some("idle"), 300.0, 0.0));
        assert_eq!(go(&t, "add", 60.0, 2000.0)["run"], "idle");
        assert!(change(&t, "start", 0.0, 0.0).is_err() && change(&t, "start", 1e9, 0.0).is_err());
    }
}
