//! Countdown and Pomodoro timers. They keep going while Phosphor restarts, and raise an alert at the end.
//! Keys set on the deck itself are in quick_timer.rs (Timer) and alarm.rs (Alarm).

mod alarm;
mod quick_timer;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::now_secs;
use phosphor_sdk::alerts::{self, Alert};
use phosphor_sdk::{num, Action, Ctx, Follow, PluginApi};

static LOCK: Mutex<()> = Mutex::new(()); // several keys may share a timer: only one finishes it
const MISSED: f64 = 120.0; // ended this long ago while Phosphor was off: don't raise the alarm now

#[derive(Clone, Copy, PartialEq)]
enum Kind { Countdown, Pomodoro }

/// { run: "idle" | "on" | "paused" | "done", end, left, stage: "work" | "break" | "long", round }
fn load(ctx: &Ctx, key: &str) -> Value {
    let v = ctx.plugin.storage.get(key);
    if v.is_object() { v } else { json!({"run": "idle", "stage": "work", "round": 1}) }
}

fn store_key(ctx: &Ctx, kind: Kind) -> String {
    let name = ctx.str("name");
    let own = if name.trim().is_empty() { format!("key:{}", ctx.key_id) } else { format!("name:{}", name.trim().to_lowercase()) };
    format!("{}:{own}", if kind == Kind::Pomodoro { "pomo" } else { "count" })
}

/// Seconds in the current stage.
fn length(s: &Value, kind: Kind, stage: &str) -> f64 {
    let f = |k: &str, d: f64| num(&s[k]).unwrap_or(d).max(0.0);
    let secs = match (kind, stage) {
        (Kind::Countdown, _) => f("minutes", 5.0) * 60.0 + f("seconds", 0.0),
        (_, "break") => f("break", 5.0) * 60.0,
        (_, "long") => f("long", 15.0) * 60.0,
        _ => f("work", 25.0) * 60.0,
    };
    secs.clamp(1.0, 359_999.0)
}

/// What follows a stage: (stage, round). A long break comes after the last round.
fn next_stage(stage: &str, round: i64, rounds: i64) -> (&'static str, i64) {
    match stage {
        "work" if round >= rounds => ("long", round),
        "work" => ("break", round),
        "long" => ("work", 1),
        _ => ("work", round + 1),
    }
}

fn clock(secs: f64) -> String {
    let s = secs.ceil().max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn press(ctx: &Ctx, kind: Kind) {
    let _l = LOCK.lock();
    let key = store_key(ctx, kind);
    let mut t = load(ctx, &key);
    let stage = t["stage"].as_str().unwrap_or("work").to_string();
    let now = now_secs();
    let total = length(&ctx.settings, kind, &stage);
    alerts::clear(&ctx.plugin, &format!("timer:{key}"));
    let run = t["run"].as_str().unwrap_or("idle").to_string();
    match (ctx.str("on_press").as_str(), run.as_str()) {
        ("reset", _) => t = json!({"run": "idle", "stage": "work", "round": 1}),
        ("add", "on") => t["end"] = json!(num(&t["end"]).unwrap_or(now) + 60.0),
        ("add", "paused") => t["left"] = json!(num(&t["left"]).unwrap_or(0.0) + 60.0),
        ("add", _) => { t["run"] = json!("on"); t["end"] = json!(now + 60.0); }
        ("skip", _) => {
            let (s, r) = next_stage(&stage, t["round"].as_i64().unwrap_or(1), ctx.f64("rounds", 4.0) as i64);
            t = json!({"run": "on", "stage": s, "round": r, "end": now + length(&ctx.settings, kind, s)});
        }
        (_, "on") => { t["left"] = json!((num(&t["end"]).unwrap_or(now) - now).max(0.0)); t["run"] = json!("paused"); }
        (_, "paused") => { t["end"] = json!(now + num(&t["left"]).unwrap_or(total)); t["run"] = json!("on"); }
        (_, "done") => t["run"] = json!("idle"), // first press just clears the alarm
        _ => { t["end"] = json!(now + total); t["run"] = json!("on"); }
    }
    ctx.plugin.storage.set(&key, t);
}

/// Time's up: move on and raise the alarm (once, however many keys show this timer).
fn finish(ctx: &Ctx, kind: Kind, key: &str) {
    let _l = LOCK.lock();
    let mut t = load(ctx, key);
    let now = now_secs();
    let end = num(&t["end"]).unwrap_or(now);
    if t["run"] != "on" || end > now {
        return;
    }
    let missed = now - end > MISSED;
    let name = [ctx.str("name"), ctx.key["title"].as_str().unwrap_or("").to_string()].into_iter().find(|s| !s.trim().is_empty()).unwrap_or_default();
    let (title, detail) = if kind == Kind::Pomodoro {
        let (s, r) = next_stage(t["stage"].as_str().unwrap_or("work"), t["round"].as_i64().unwrap_or(1), ctx.f64("rounds", 4.0) as i64);
        let len = length(&ctx.settings, kind, s);
        let go = ctx.bool("auto", true) && !missed;
        t = json!({"run": if go { "on" } else { "idle" }, "stage": s, "round": r, "end": now + len});
        let detail = format!("{} for {}", if s == "work" { "Round".to_string() + &format!(" {r}, focus") } else { "Rest".into() }, clock(len));
        (if s == "work" { "Back to work" } else if s == "long" { "Long break" } else { "Take a break" }, detail)
    } else {
        t["run"] = json!(if missed { "idle" } else { "done" });
        ("Time’s up", if name.is_empty() { format!("{} timer", clock(length(&ctx.settings, kind, "work"))) } else { name })
    };
    ctx.plugin.storage.set(key, t);
    let style = ctx.str("alert");
    if missed || style == "none" {
        return;
    }
    let id = format!("timer:{key}");
    alerts::raise(&ctx.plugin, Alert { id: &id, title, detail: &detail, value: "", level: "done", style: &style, ..Default::default() });
    if kind == Kind::Pomodoro && ctx.bool("auto", true) {
        let app: Arc<_> = ctx.plugin.clone(); // the next stage is already running: don't cover the deck for long
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            alerts::clear(&app, &id);
        });
    }
}

async fn show(ctx: Ctx, kind: Kind) -> anyhow::Result<()> {
    let key = store_key(&ctx, kind);
    let id = format!("timer:{key}");
    loop {
        let t = load(&ctx, &key);
        let stage = t["stage"].as_str().unwrap_or("work");
        let total = length(&ctx.settings, kind, stage);
        let run = t["run"].as_str().unwrap_or("idle");
        let left = match run {
            "on" => num(&t["end"]).unwrap_or(0.0) - now_secs(),
            "paused" => num(&t["left"]).unwrap_or(0.0),
            "done" => 0.0,
            _ => total,
        };
        if run == "on" && left <= 0.0 {
            finish(&ctx, kind, &key);
            continue;
        }
        if run == "done" && ctx.str("alert") != "none" {
            // Dismissed on a device: ready for the next go. Checked under the lock, because another key
            // with this timer may have just finished it and be about to raise the alert.
            let _l = LOCK.lock();
            let mut t = load(&ctx, &key);
            if t["run"] == "done" && !alerts::raised(&ctx.plugin, &id) {
                t["run"] = json!("idle");
                ctx.plugin.storage.set(&key, t);
            }
        }
        let status = match run { "on" => "", "paused" => "PAUSED", "done" => "DONE", _ => "READY" };
        let sub = if kind == Kind::Pomodoro {
            let what = match stage { "break" => "BREAK".into(), "long" => "LONG BREAK".into(), _ => format!("FOCUS {}/{}", t["round"].as_i64().unwrap_or(1), ctx.f64("rounds", 4.0)) };
            if status.is_empty() || status == "READY" { what } else { format!("{what} · {status}") }
        } else if status.is_empty() { "RUNNING".into() } else { status.to_string() };
        let action = ctx.str("on_press");
        ctx.set(match action.as_str() {
            "reset" => json!({"icon": "i:refresh", "sub": "RESET"}),
            "add" => json!({"icon": "i:plus", "sub": "+1 MIN"}),
            "skip" => json!({"icon": "i:skip-forward", "sub": "SKIP"}),
            _ => json!({"view": "text", "big": clock(left), "sub": sub, "fill": if matches!(run, "on" | "paused") { json!((left / total * 100.0).clamp(0.0, 100.0).round()) } else { Value::Null },
                        "active": if run == "on" { json!(true) } else { Value::Null }, "alert": if run == "done" { json!(true) } else { Value::Null }}),
        });
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The uploaded sounds, as Phosphor says: [{url, name, file}].
static SOUNDS: OnceLock<Follow> = OnceLock::new();

/// Is this uploaded sound still there? (Yes, until Phosphor has said which there are.)
fn uploaded(url: &str) -> bool {
    !url.is_empty() && SOUNDS.get().is_none_or(|s| s.get().as_array().is_none_or(|all| all.iter().any(|x| x["url"] == url)))
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let _ = SOUNDS.set(api.follow("phosphor/sounds"));
    alarm::route(api);
    quick_timer::route(api);
    let alert = json!({"key": "alert", "label": "When time is up", "type": "select", "default": "full",
        "options": phosphor_sdk::alerts::options(&[("none", "Only the key")])});
    let name = json!({"key": "name", "label": "Timer name", "type": "text", "placeholder": "Only this key",
        "help": "Keys with the same name control the same timer, e.g. one to start it and one to reset it."});
    let num = |k: &str, label: &str, d: i64, max: i64| json!({"key": k, "label": label, "type": "number", "default": d, "min": 0, "max": max});
    let make = |id: &str, title: &str, kind: Kind, desc: &str, icon: &str, fields: Value| Action::new(id, title).icon(icon).desc(desc).fields(fields)
        .on_press(move |ctx| async move { press(&ctx, kind); Ok(()) })
        .on_mount(move |ctx| show(ctx, kind)).background(); // a timer that ends raises its alert from here
    vec![
        make("countdown", "Countdown Timer", Kind::Countdown, "Press to start or pause; the key empties as time runs out.", "i:timer", json!([
            num("minutes", "Minutes", 5, 5999), num("seconds", "Seconds", 0, 59),
            {"key": "on_press", "label": "When pressed", "type": "select", "default": "toggle",
             "options": [{"value": "toggle", "label": "Start / pause"}, {"value": "add", "label": "Add a minute"}, {"value": "reset", "label": "Reset"}]},
            name.clone(), alert.clone()])),
        make("pomodoro", "Pomodoro", Kind::Pomodoro, "Focus and break times in turn, with a longer break after the last round.", "i:coffee", json!([
            num("work", "Focus minutes", 25, 240), num("break", "Break minutes", 5, 240), num("long", "Long break minutes", 15, 240),
            {"key": "rounds", "label": "Rounds before a long break", "type": "number", "default": 4, "min": 1, "max": 12},
            {"key": "auto", "label": "Start the next part by itself", "type": "toggle", "default": true},
            {"key": "on_press", "label": "When pressed", "type": "select", "default": "toggle",
             "options": [{"value": "toggle", "label": "Start / pause"}, {"value": "skip", "label": "Skip to the next part"}, {"value": "reset", "label": "Reset"}]},
            name, alert])),
        quick_timer::action(),
        alarm::action(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pomodoro_order() {
        let (mut s, mut r, mut seen) = ("work", 1, vec![]);
        for _ in 0..6 {
            (s, r) = next_stage(s, r, 2);
            seen.push((s, r));
        }
        assert_eq!(seen, [("break", 1), ("work", 2), ("long", 2), ("work", 1), ("break", 1), ("work", 2)]);
    }
    #[test]
    fn clock_rounds_up() {
        assert_eq!(clock(59.2), "1:00");
        assert_eq!(clock(3661.0), "1:01:01");
        assert_eq!(clock(-1.0), "0:00");
    }
}
