//! To-do & habits: checklists, counters with a goal (glasses of water, push-ups) and daily habits
//! with a streak. Everything is kept in Phosphor's own storage; keys with the same name share one
//! list, counter or habit, so e.g. one key can add and another take away.
//!
//! Days follow this computer's clock. "Every day" lists and counters start again at midnight,
//! "every week" ones on Monday.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, Timelike};
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::alerts::{self, Alert};
use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

struct Todo {
    api: Arc<PluginApi>,
    changed: watch::Sender<u64>,
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// The day a period started: today, this week's Monday, or the beginning of time.
fn period_start(reset: &str, day: NaiveDate) -> String {
    match reset {
        "daily" => day.to_string(),
        "weekly" => (day - chrono::Days::new(day.weekday().num_days_from_monday() as u64)).to_string(),
        _ => String::new(),
    }
}

/// A name for storage: the same for "Water", "water " and "WATER".
fn slug(name: &str, key_id: &str) -> String {
    let n = name.trim().to_lowercase();
    if n.is_empty() { format!("key:{key_id}") } else { n }
}

/// Days done in a row up to today (or up to yesterday, while today is still open).
fn streak(days: &[String], day: NaiveDate) -> i64 {
    let set: std::collections::HashSet<&str> = days.iter().map(String::as_str).collect();
    let mut d = if set.contains(day.to_string().as_str()) { day } else { day.pred_opt().unwrap_or(day) };
    let mut n = 0;
    while set.contains(d.to_string().as_str()) {
        n += 1;
        d = match d.pred_opt() { Some(p) => p, None => break };
    }
    n
}

/// The last seven days as dots, oldest first: ● done, ○ missed (today shows ◌ while still open).
fn week_dots(days: &[String], day: NaiveDate) -> String {
    (0..7).rev().map(|i| {
        let d = day - chrono::Days::new(i);
        if days.iter().any(|x| *x == d.to_string()) { '●' } else if i == 0 { '◌' } else { '○' }
    }).collect()
}

/// A key setting as text (missing → empty).
fn sv(s: &Value, k: &str) -> String {
    match &s[k] {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

impl Todo {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    fn get(&self, kind: &str, id: &str) -> Value {
        self.api.storage.get(&format!("{kind}:{id}"))
    }

    fn put(&self, kind: &str, id: &str, v: Value) {
        self.api.storage.set(&format!("{kind}:{id}"), v);
        self.api.storage.flush();
        self.emit();
    }

    // ───── checklists ─────

    /// The list's items (the key's own lines, then ones added from the deck) and which are done.
    fn list(&self, s: &Value, key_id: &str) -> (String, Vec<(String, bool)>) {
        let id = slug(&sv(s, "name"), key_id);
        let mut v = self.get("list", &id);
        let start = period_start(&sv(s, "reset"), today());
        if v["period"].as_str().unwrap_or("") != start {
            // a new day (or week): everything unchecked again; items added on the deck stay
            v["done"] = json!([]);
            v["period"] = json!(start);
            self.api.storage.set(&format!("list:{id}"), v.clone());
        }
        let done: Vec<String> = v["done"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        let mut items: Vec<String> = sv(s, "items").lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        for a in v["added"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
            if !items.iter().any(|i| i.eq_ignore_ascii_case(a)) {
                items.push(a.to_string());
            }
        }
        let out = items.into_iter().map(|i| { let d = done.iter().any(|x| x.eq_ignore_ascii_case(&i)); (i, d) }).collect();
        (id, out)
    }

    fn list_change(&self, s: &Value, key_id: &str, what: &str, text: &str) -> Result<()> {
        let (id, items) = self.list(s, key_id);
        let mut v = self.get("list", &id);
        let mut done: Vec<String> = items.iter().filter(|(_, d)| *d).map(|(i, _)| i.clone()).collect();
        let mut added: Vec<String> = v["added"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        match what {
            "toggle" => {
                if let Some(p) = done.iter().position(|x| x.eq_ignore_ascii_case(text)) { done.remove(p); } else { done.push(text.to_string()); }
            }
            "add" => {
                let t = text.trim();
                if t.is_empty() { bail!("Type something to add"); }
                if !items.iter().any(|(i, _)| i.eq_ignore_ascii_case(t)) { added.push(t.chars().take(80).collect()); }
            }
            "clear" => {
                // done items added on the deck go; the key's own items are unchecked
                added.retain(|a| !done.iter().any(|d| d.eq_ignore_ascii_case(a)));
                done.clear();
            }
            _ => bail!("Unknown change"),
        }
        v["done"] = json!(done);
        v["added"] = json!(added);
        self.put("list", &id, v);
        Ok(())
    }

    /// The chooser shown on the deck: tick items off, add one, clear what's done.
    fn list_pick(&self, s: &Value, key_id: &str) -> Value {
        let (_, items) = self.list(s, key_id);
        let left = items.iter().filter(|(_, d)| !*d).count();
        let mut options: Vec<Value> = items.iter().map(|(i, d)| json!({"label": format!("{} {i}", if *d { "☑" } else { "☐" }), "value": format!("toggle:{i}")})).collect();
        options.push(json!({"label": "+ Add an item…", "value": "add:", "ask": "Add to the list"}));
        if items.iter().any(|(_, d)| *d) {
            options.push(json!({"label": "Clear what's done", "value": "clear:", "note": "Unticks this key's own items, removes added ones"}));
        }
        let title = sv(s, "name");
        json!({"t": "pick", "title": if title.trim().is_empty() { "Checklist".to_string() } else { title }, "keep": true,
               "help": if items.is_empty() { "Nothing on the list yet.".to_string() } else if left == 0 { "All done!".to_string() } else { format!("{left} to go") },
               "options": options, "route": "/p/todo/list", "query": {"key": key_id}})
    }

    fn list_paint(&self, ctx: &Ctx) -> Value {
        let (_, items) = self.list(&ctx.settings, &ctx.key_id);
        let done = items.iter().filter(|(_, d)| *d).count();
        // what's left first
        let mut rows: Vec<&(String, bool)> = items.iter().filter(|(_, d)| !*d).collect();
        rows.extend(items.iter().filter(|(_, d)| *d));
        let name = ctx.str("name");
        json!({"view": "list", "head": if name.trim().is_empty() { "TO DO".to_string() } else { name.to_uppercase() },
               "title": if items.is_empty() { "EMPTY".to_string() } else if done == items.len() { "ALL DONE".into() } else { format!("{done}/{} DONE", items.len()) },
               "rows": rows.iter().map(|(i, d)| json!({"label": i, "value": if *d { "✓" } else { "" }, "win": *d, "pct": if *d { 100 } else { 0 }})).collect::<Vec<_>>(),
               "state": if !items.is_empty() && done == items.len() { "done" } else { "idle" }, "sub": null})
    }

    // ───── counters ─────

    fn count(&self, ctx: &Ctx) -> (String, f64) {
        let id = slug(&ctx.str("name"), &ctx.key_id);
        let v = self.get("count", &id);
        let start = period_start(&ctx.str("reset"), today());
        let n = if v["period"].as_str().unwrap_or("") == start { v["n"].as_f64().unwrap_or(0.0) } else { 0.0 };
        (id, n)
    }

    fn count_paint(&self, ctx: &Ctx) -> Value {
        let (_, n) = self.count(ctx);
        let goal = ctx.f64("goal", 8.0);
        let name = ctx.str("name");
        let num = |x: f64| if x.fract() == 0.0 { format!("{x:.0}") } else { format!("{x:.1}") };
        let unit = ctx.str("unit");
        let big = if goal > 0.0 { format!("{}/{}", num(n), num(goal)) } else { num(n) };
        let sub = match (name.trim().is_empty(), unit.trim().is_empty()) {
            (false, _) => name.to_uppercase(),
            (true, false) => unit.to_uppercase(),
            _ => "COUNT".into(),
        };
        let reached = goal > 0.0 && n >= goal;
        json!({"view": if goal > 0.0 { "meter" } else { "text" }, "big": big, "value": if goal > 0.0 { json!((n / goal * 100.0).clamp(0.0, 100.0).round()) } else { Value::Null },
               "sub": if reached { format!("{sub} · DONE") } else { sub }, "active": if reached { json!(true) } else { Value::Null }})
    }

    fn count_press(&self, ctx: &Ctx) {
        let (id, n) = self.count(ctx);
        let step = ctx.f64("step", 1.0).abs().max(0.01);
        let goal = ctx.f64("goal", 8.0);
        let after = match ctx.str("on_press").as_str() {
            "subtract" => (n - step).max(0.0),
            "reset" => 0.0,
            _ => n + step,
        };
        self.put("count", &id, json!({"n": after, "period": period_start(&ctx.str("reset"), today())}));
        if goal > 0.0 && n < goal && after >= goal && ctx.bool("celebrate", true) {
            let name = ctx.str("name");
            let title = if name.trim().is_empty() { "Goal reached".to_string() } else { format!("{}: goal reached", name.trim()) };
            let value = format!("{after}");
            alerts::raise(&ctx.plugin, Alert { id: &format!("todo:goal:{id}"), title: &title, detail: "Nice work.", value: &value, level: "done", style: alerts::style(Some(&ctx.str("celebrate_style"))).unwrap_or("card"), ..Default::default() });
        }
    }

    // ───── habits ─────

    fn habit(&self, ctx: &Ctx) -> (String, Vec<String>) {
        let id = slug(&ctx.str("name"), &ctx.key_id);
        let days = self.get("habit", &id)["days"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        (id, days)
    }

    fn habit_paint(&self, ctx: &Ctx) -> Value {
        let (_, days) = self.habit(ctx);
        let day = today();
        let done = days.iter().any(|d| *d == day.to_string());
        let n = streak(&days, day);
        // the name is the key's caption (see keyTitle in keys.js); the dots: the last seven days
        json!({"view": "text", "big": format!("{n}"), "sub": week_dots(&days, day), "active": if done { json!(true) } else { Value::Null }})
    }

    fn habit_press(&self, ctx: &Ctx) {
        let (id, mut days) = self.habit(ctx);
        let day = today().to_string();
        if let Some(p) = days.iter().position(|d| *d == day) { days.remove(p); } else { days.push(day); }
        // a year is plenty for streaks and dots
        days.sort();
        let keep = days.len().saturating_sub(400);
        days.drain(..keep);
        self.put("habit", &id, json!({"days": days}));
        alerts::clear(&ctx.plugin, &format!("todo:habit:{id}"));
    }

    /// Habit reminders: once a day at the key's time, if it isn't done yet.
    async fn reminders(self: Arc<Self>) {
        let mut sent: HashMap<String, String> = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let now = Local::now();
            let day = now.date_naive();
            for (_page, key) in self.api.keys_using("habit") {
                let s = &key["settings"];
                let Some(at) = s["remind"].as_str().and_then(|t| NaiveTime::parse_from_str(t.trim(), "%H:%M").ok()) else { continue };
                let name = s["name"].as_str().unwrap_or("").trim().to_string();
                let id = slug(&name, key["id"].as_str().unwrap_or(""));
                if now.time() < at || (now.time().num_seconds_from_midnight() - at.num_seconds_from_midnight()) > 3 * 3600 {
                    continue; // only in the few hours after the time, so a late start doesn't nag about yesterday
                }
                if sent.get(&id).is_some_and(|d| *d == day.to_string()) { continue; }
                let days: Vec<String> = self.get("habit", &id)["days"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                sent.insert(id.clone(), day.to_string());
                if days.iter().any(|d| *d == day.to_string()) { continue; }
                let n = streak(&days, day);
                let title = if name.is_empty() { "Habit".to_string() } else { name.clone() };
                let detail = if n > 0 { format!("not done yet today ({n} day streak)") } else { "not done yet today".to_string() };
                let style = alerts::style(s["remind_style"].as_str().or(Some("card"))).unwrap_or("card");
                alerts::raise(&self.api, Alert { id: &format!("todo:habit:{id}"), title: &title, detail: &detail, value: &if n > 0 { format!("{n}") } else { String::new() }, level: "done", style, ..Default::default() });
            }
        }
    }

    /// Repaint whenever anything changes, and at midnight.
    async fn watch(self: &Arc<Self>, ctx: &Ctx, paint: impl Fn(&Todo, &Ctx) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            ctx.set(paint(self, ctx));
            let day = today();
            loop {
                tokio::select! {
                    r = rx.changed() => { if r.is_err() { return Ok(()); } break; }
                    _ = tokio::time::sleep(Duration::from_secs(20)) => { if today() != day { break; } }
                }
            }
        }
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let styles = alerts::options(&[]);
    let (tx, _) = watch::channel(0);
    let t = Arc::new(Todo { api: api.clone(), changed: tx });
    api.task(t.clone().reminders());
    let reset = |d: &str| json!({"key": "reset", "label": "Starts again", "type": "select", "default": d,
        "options": [{"value": "daily", "label": "Every day"}, {"value": "weekly", "label": "Every week (Monday)"}, {"value": "never", "label": "Never"}]});
    let name = |ph: &str| json!({"key": "name", "label": "Name", "type": "text", "default": "", "placeholder": ph,
        "help": "Keys with the same name share it."});

    // the chooser's answers come back here
    let t2 = t.clone();
    api.route("list", move |q: HashMap<String, String>| {
        let t = t2.clone();
        async move {
            let key_id = q.get("key").cloned().unwrap_or_default();
            let Some((_, key)) = t.api.keys_using("checklist").into_iter().find(|(_, k)| k["id"] == key_id.as_str()) else {
                return reply(&json!({"ok": false, "message": "That checklist key is gone"}));
            };
            let s = &key["settings"];
            let value = q.get("value").cloned().unwrap_or_default();
            let (what, item) = value.split_once(':').unwrap_or((value.as_str(), ""));
            let text = if what == "add" { q.get("text").cloned().unwrap_or_default() } else { item.to_string() };
            if let Err(e) = t.list_change(s, &key_id, what, &text) {
                return reply(&json!({"ok": false, "message": format!("{e}")}));
            }
            // show the list again, ticked
            reply(&json!({"ok": true, "pick": t.list_pick(s, &key_id)}))
        }
    });

    let c = |x: &Arc<Todo>| x.clone();
    let (l1, l2, n1, n2, h1, h2) = (c(&t), c(&t), c(&t), c(&t), c(&t), c(&t));
    vec![
        Action::new("checklist", "Checklist").icon("i:list-checks").size(2, 2)
            .desc("A to-do list on a key. Press to tick things off or add more; it can start fresh every day or week.")
            .fields(json!([
                name("Only this key"),
                {"key": "items", "label": "Items", "type": "textarea", "default": "", "placeholder": "One per line",
                 "help": "You can also add items from the deck; those stay until cleared."},
                reset("never"),
            ]))
            .on_press(move |ctx| {
                let t = l1.clone();
                async move {
                    if let Some(c) = &ctx.client { c.send(&t.list_pick(&ctx.settings, &ctx.key_id)); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = l2.clone();
                async move { t.watch(&ctx, |t, ctx| t.list_paint(ctx)).await }
            }),
        Action::new("counter", "Counter").icon("i:plus")
            .desc("Counts up to a goal: glasses of water, push-ups, pages read. Fills up as you go.")
            .fields(json!([
                name("e.g. Water"),
                {"key": "goal", "label": "Goal", "type": "number", "default": 8, "min": 0, "max": 100000, "help": "0 for no goal: it just counts."},
                {"key": "step", "label": "Each press counts", "type": "number", "default": 1, "min": 0.1, "max": 10000, "step": 0.1},
                {"key": "unit", "label": "Unit", "type": "text", "default": "", "placeholder": "e.g. glasses"},
                {"key": "on_press", "label": "Pressing it", "type": "select", "default": "add",
                 "options": [{"value": "add", "label": "Adds"}, {"value": "subtract", "label": "Takes away"}, {"value": "reset", "label": "Resets to 0"}]},
                reset("daily"),
                {"key": "celebrate", "label": "Pop up when the goal is reached", "type": "toggle", "default": true},
                {"key": "celebrate_style", "label": "Pop-up looks like", "type": "select", "default": "card", "options": styles.clone()},
            ]))
            .on_press(move |ctx| {
                let t = n1.clone();
                async move { t.count_press(&ctx); Ok(()) }
            })
            .on_mount(move |ctx| {
                let t = n2.clone();
                async move { t.watch(&ctx, |t, ctx| t.count_paint(ctx)).await }
            }),
        Action::new("habit", "Habit").icon("i:flame")
            .desc("Press once a day when you've done it. Shows your streak and the last seven days; press again to undo today.")
            .fields(json!([
                name("e.g. Stretch"),
                {"key": "remind", "label": "Remind me at", "type": "text", "default": "", "placeholder": "e.g. 20:00",
                 "help": "If it isn't done by then, an alert pops up (24-hour time, the host computer's clock). Empty for no reminder."},
                {"key": "remind_style", "label": "Reminder looks like", "type": "select", "default": "card", "options": styles},
            ]))
            .on_press(move |ctx| {
                let t = h1.clone();
                async move { t.habit_press(&ctx); Ok(()) }
            })
            .on_mount(move |ctx| {
                let t = h2.clone();
                async move { t.watch(&ctx, |t, ctx| t.habit_paint(ctx)).await }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> NaiveDate { NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap() }
    #[test]
    fn streaks_and_dots() {
        let days: Vec<String> = ["2026-12-14", "2026-12-16", "2026-12-17", "2026-12-18"].iter().map(|s| s.to_string()).collect();
        // today still open: the streak up to yesterday counts
        assert_eq!(streak(&days, d("2026-12-19")), 3);
        let mut with_today = days.clone();
        with_today.push("2026-12-19".into());
        assert_eq!(streak(&with_today, d("2026-12-19")), 4);
        assert_eq!(streak(&days, d("2026-12-21")), 0);
        assert_eq!(week_dots(&days, d("2026-12-19")), "○●○●●●◌");
    }
    #[test]
    fn periods() {
        assert_eq!(period_start("weekly", d("2026-12-19")), "2026-12-14"); // a Saturday → Monday
        assert_eq!(period_start("daily", d("2026-12-19")), "2026-12-19");
        assert_eq!(period_start("never", d("2026-12-19")), "");
    }
}
