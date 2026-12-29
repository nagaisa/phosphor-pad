//! Alarm keys (part of the Timers plugin): tap to set a time of day, once or on some days of the week. It rings on
//! the decks until someone dismisses or snoozes it. The time is this computer's.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDate, TimeZone};
use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::alerts::{self, Alert, Button};
use phosphor_sdk::{now_secs, num, Action, Ctx, PluginApi, RouteResponse};

pub(super) static LOCK: Mutex<()> = Mutex::new(()); // several keys may share an alarm: it rings once
pub(super) const RINGS: f64 = 600.0; // nobody there: it stops by itself. Also how late it may still ring (the computer was off or asleep)
const DAYS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

fn store_key(ctx: &Ctx) -> String {
    let name = ctx.str("name");
    if name.trim().is_empty() { format!("alarm:key:{}", ctx.key_id) } else { format!("alarm:name:{}", name.trim().to_lowercase()) }
}

/// { time: "07:30", days: [0 (Monday) … 6], on, next, snooze, ring, missed }, the last four in seconds since 1970 (0: no)
fn load(api: &PluginApi, key: &str) -> Value {
    let v = api.storage.get(key);
    if v.is_object() { v } else { json!({}) }
}

fn parse(time: &str) -> Option<(u32, u32)> {
    let (h, m) = time.split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

fn days_of(t: &Value) -> Vec<u32> {
    t["days"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|d| d as u32).collect()
}

/// When it's next this time of day, on one of these days (none: any day).
fn next_at<Z: TimeZone>(after: &DateTime<Z>, (h, m): (u32, u32), days: &[u32]) -> Option<DateTime<Z>> {
    let at = |date: NaiveDate, h: u32| match after.timezone().from_local_datetime(&date.and_hms_opt(h, m, 0)?) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t),
        LocalResult::None => None,
    };
    (0..=8).filter_map(|n| after.date_naive().checked_add_days(Days::new(n)))
        .filter(|d| days.is_empty() || days.contains(&d.weekday().num_days_from_monday()))
        .filter_map(|d| at(d, h).or_else(|| at(d, (h + 1) % 24))) // the hour the clocks skip
        .find(|t| t > after)
}

fn next_secs(time: &str, days: &[u32]) -> Option<f64> {
    next_at(&chrono::Local::now(), parse(time)?, days).map(|t| t.timestamp() as f64)
}

fn days_label(days: &[u32]) -> String {
    match days {
        [] => "ONCE".into(),
        [0, 1, 2, 3, 4, 5, 6] => "DAILY".into(),
        [5, 6] => "WEEKEND".into(),
        [a, .., b] if days.len() > 2 && (b - a) as usize == days.len() - 1 => format!("{}–{}", DAYS[*a as usize], DAYS[*b as usize]),
        [d] => DAYS[*d as usize].into(),
        _ => days.iter().map(|d| &DAYS[*d as usize][..2]).collect::<Vec<_>>().join(" "),
    }
}

fn time_label(time: &str, h12: bool) -> String {
    match parse(time) {
        Some((h, m)) if h12 => format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" }),
        _ => time.to_string(),
    }
}

/// "IN 7H 20M"
fn until(secs: f64) -> String {
    let m = (secs / 60.0).ceil().max(1.0) as u64;
    match (m / 1440, m / 60 % 24, m % 60) {
        (0, 0, m) => format!("IN {m}M"),
        (0, h, 0) => format!("IN {h}H"),
        (0, h, m) => format!("IN {h}H {m}M"),
        (d, h, _) => format!("IN {d}D {h}H"),
    }
}

/// Dismissing, and pressing the key while it rings.
fn stop(ctx: &Ctx, key: &str, t: &mut Value) {
    t["ring"] = json!(0);
    ctx.plugin.storage.set(key, t.clone());
    alerts::clear(&ctx.plugin, &format!("timer:{key}"));
}

async fn press(ctx: Ctx) -> anyhow::Result<()> {
    let _l = LOCK.lock();
    // the Snooze button on the alert
    if let Some(key) = ctx.settings["_snooze"].as_str().filter(|k| k.starts_with("alarm:")) {
        let mut t = load(&ctx.plugin, key);
        t["snooze"] = json!(now_secs() + ctx.f64("minutes", 5.0).clamp(1.0, 120.0) * 60.0);
        stop(&ctx, key, &mut t);
        return Ok(());
    }
    let key = store_key(&ctx);
    let mut t = load(&ctx.plugin, &key);
    if num(&t["ring"]).unwrap_or(0.0) > 0.0 {
        stop(&ctx, &key, &mut t);
        return Ok(());
    }
    let Some(c) = &ctx.client else { bail!("Tap the key on a deck to set the alarm") };
    c.send(&json!({"t": "alarm", "route": ctx.plugin.url("alarm"), "key": key, "title": ctx.key["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Alarm"),
                   "time": t["time"].as_str().unwrap_or("07:00"), "days": days_of(&t), "hour12": ctx.bool("hour12", false),
                   "on": t["on"] == true || num(&t["snooze"]).unwrap_or(0.0) > 0.0}));
    Ok(())
}

/// Rings, if it's time (once, however many keys show this alarm).
fn ring(ctx: &Ctx, key: &str) {
    let _l = LOCK.lock();
    let mut t = load(&ctx.plugin, key);
    let now = now_secs();
    let at = |k: &str| num(&t[k]).filter(|n| *n > 0.0 && *n <= now);
    let (snoozed, due) = (at("snooze"), at("next").filter(|_| t["on"] == true));
    let Some(when) = due.into_iter().chain(snoozed).reduce(f64::max) else { return };
    let time = t["time"].as_str().unwrap_or("").to_string();
    t["snooze"] = json!(0);
    if due.is_some() {
        let days = days_of(&t);
        match next_secs(&time, &days).filter(|_| !days.is_empty()) {
            Some(n) => t["next"] = json!(n),
            None => t["on"] = json!(false),
        }
    }
    let late = now - when > RINGS;
    t["missed"] = json!(late);
    t["ring"] = json!(if late { 0.0 } else { now });
    ctx.plugin.storage.set(key, t);
    if late {
        return;
    }
    ring_alert(ctx, key, "Alarm", &time_label(&time, ctx.bool("hour12", false)), "timers.alarm", |m| format!("Snooze {m} min"));
}

/// The alert for a key that rings, with its sound and the button for some more minutes. `title` is for a key without
/// a name; `action` is this kind of key, and gets the button's press as `_snooze`.
pub(super) fn ring_alert(ctx: &Ctx, key: &str, title: &str, detail: &str, action: &str, more: impl Fn(f64) -> String) {
    let name = [ctx.key["title"].as_str().unwrap_or("").to_string(), ctx.str("name")].into_iter().find(|s| !s.trim().is_empty()).unwrap_or(title.into());
    let own = ctx.settings["sound"]["url"].as_str().unwrap_or(""); // {url, name}
    let sound = match ctx.str("ring").as_str() { "none" => "", "own" if crate::uploaded(own) => own, // deleted: ours, never silence
         _ => "/sounds/alarm.mp3" };
    let minutes = ctx.f64("snooze", 5.0);
    let buttons = if minutes > 0.0 { vec![Button::new(&more(minutes), action, json!({"_snooze": key, "minutes": minutes}))] } else { vec![] };
    alerts::raise(&ctx.plugin, Alert { id: &format!("timer:{key}"), title: &name, detail, level: "done", style: &ctx.str("alert"),
                                    sound, volume: ctx.f64("volume", 80.0).clamp(0.0, 100.0) as u8, repeat: true, buttons, ..Default::default() });
}

/// Settings for how a key rings.
pub(super) fn ring_fields(title: &str, detail: &str, more: &str) -> Vec<Value> {
    vec![
        json!({"key": "alert", "label": "When it rings", "type": "select", "default": "full", "options": alerts::options(&[])}),
        json!({"key": "ring", "label": "Sound", "type": "select", "default": "alarm",
         "options": [{"value": "alarm", "label": "Alarm"}, {"value": "own", "label": "Your own sound"}, {"value": "none", "label": "None"}],
         "help": "Plays on the decks, over and over until you stop it (10 minutes at most). A deck has to be open, and tapped once since it was opened: browsers don't allow sound before."}),
        json!({"key": "sound", "label": "Your sound", "type": "sound", "only": {"ring": ["own"]}, "volumeKey": "volume",
         "help": "One you uploaded before, here or on any other key, or a new one: MP3, OGG, WAV, FLAC or M4A, up to 10 MB."}),
        json!({"key": "volume", "label": "Volume", "type": "range", "default": 80, "min": 0, "max": 100, "unit": "%", "only": {"ring": ["alarm", "own"]}}),
        json!({"key": "_try", "label": "Try it", "type": "alert-preview", "text": "Preview", "solo": true, "id": if title == "Alarm" { "timer:alarm:preview" } else { "timer:set:preview" }, "style": "alert", "rings": true,
               "titleText": title, "detail": detail, "more": more, "volume": "volume",
               "help": "How it rings, with its sound: on this screen only, or on every connected screen. Either lasts 10 seconds."}),
    ]
}

async fn show(ctx: Ctx) -> anyhow::Result<()> {
    let key = store_key(&ctx);
    let h12 = ctx.bool("hour12", false);
    loop {
        ring(&ctx, &key);
        {
            let _l = LOCK.lock();
            let mut t = load(&ctx.plugin, &key);
            let since = num(&t["ring"]).unwrap_or(0.0);
            if since > 0.0 && now_secs() - since > RINGS {
                t["missed"] = json!(true);
                stop(&ctx, &key, &mut t);
            } else if since > 0.0 && !alerts::raised(&ctx.plugin, &format!("timer:{key}")) {
                stop(&ctx, &key, &mut t); // dismissed on a device
            }
        }
        let t = load(&ctx.plugin, &key);
        let f = |k: &str| num(&t[k]).unwrap_or(0.0);
        let (on, ringing, now) = (t["on"] == true, f("ring") > 0.0, now_secs());
        let days = days_of(&t);
        let sub = if ringing { "RINGING".into() }
            else if f("snooze") > 0.0 { format!("SNOOZE {}", until(f("snooze") - now)) }
            else if on && days.is_empty() { until(f("next") - now) }
            else if on { days_label(&days) }
            else if t["missed"] == true { "MISSED".into() }
            else if t["time"].is_string() { "OFF".into() }
            else { "TAP TO SET".to_string() };
        let yes = |b: bool| if b { json!(true) } else { Value::Null };
        ctx.set(json!({"view": "text", "big": t["time"].as_str().map_or("--:--".into(), |s| time_label(s, h12)), "sub": sub,
                       "active": yes(!ringing && (on || f("snooze") > 0.0)), "alert": yes(ringing)}));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// From the panel on the deck: ?key&time=07:30&days=0,1,2&on=1
fn save(api: &Arc<PluginApi>, q: &HashMap<String, String>) -> anyhow::Result<Value> {
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let key = Some(get("key")).filter(|k| k.starts_with("alarm:")).ok_or_else(|| anyhow!("Which alarm?"))?;
    let (h, m) = parse(get("time")).ok_or_else(|| anyhow!("That isn't a time"))?;
    let time = format!("{h:02}:{m:02}");
    let mut days: Vec<u32> = get("days").split(',').filter_map(|d| d.parse().ok()).filter(|d| *d < 7).collect();
    days.sort_unstable();
    days.dedup();
    let on = get("on") == "1";
    let next = next_secs(&time, &days).ok_or_else(|| anyhow!("That isn't a time"))?;
    let _l = LOCK.lock();
    api.storage.set(key, json!({"time": time, "days": days, "on": on, "next": next, "snooze": 0, "ring": 0, "missed": false}));
    alerts::clear(api, &format!("timer:{key}"));
    Ok(json!({"ok": true, "in": if on { until(next - now_secs()).to_lowercase() } else { String::new() }}))
}

pub fn route(api: &Arc<PluginApi>) {
    let a = api.clone();
    api.route("alarm", move |q| {
        let a = a.clone();
        async move { Ok(RouteResponse::json(&save(&a, &q)?)) }
    });
}

pub fn action() -> Action {
    Action::new("alarm", "Alarm").icon("i:bell").desc("Tap to set a time, once or on some days of the week. Rings on the decks until you dismiss or snooze it.")
        .fields(Value::Array([vec![
            json!({"key": "hour12", "label": "12-hour clock", "type": "toggle", "default": false}),
            json!({"key": "snooze", "label": "Snooze minutes", "type": "number", "default": 5, "min": 0, "max": 120, "help": "0 leaves the Snooze button out."})], ring_fields("Alarm", "07:30", "Snooze {} min"), vec![
            json!({"key": "name", "label": "Alarm name", "type": "text", "placeholder": "Only this key", "help": "Keys with the same name are the same alarm."})]].concat()))
        .on_press(press)
        .on_mount(show)
        .background() // it rings from here
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::New_York;

    #[test]
    fn next_time() {
        let at = |y, mo, d, h, m| New_York.with_ymd_and_hms(y, mo, d, h, m, 0).unwrap();
        let mon = at(2026, 12, 28, 8, 0); // a Monday
        assert_eq!(next_at(&mon, (9, 30), &[]), Some(at(2026, 12, 28, 9, 30)));
        assert_eq!(next_at(&mon, (8, 0), &[]), Some(at(2026, 12, 29, 8, 0))); // now is too late
        assert_eq!(next_at(&mon, (7, 0), &[0]), Some(at(2027, 1, 4, 7, 0)));
        assert_eq!(next_at(&mon, (7, 0), &[5, 6]), Some(at(2027, 1, 2, 7, 0)));
        // 14 March 2027: 2:30 doesn't exist
        assert_eq!(next_at(&at(2027, 3, 13, 12, 0), (2, 30), &[]), Some(at(2027, 3, 14, 3, 30)));
        // over a clock change it's still the same time of day
        assert_eq!(next_at(&at(2027, 3, 13, 12, 0), (7, 0), &[]), Some(at(2027, 3, 14, 7, 0)));
    }
    #[test]
    fn labels() {
        assert_eq!(time_label("00:05", true), "12:05 AM");
        assert_eq!(time_label("12:00", true), "12:00 PM");
        assert_eq!(time_label("19:30", false), "19:30");
        assert_eq!(days_label(&[0, 1, 2, 3, 4]), "MON–FRI");
        assert_eq!(days_label(&[0, 2]), "MO WE");
        assert_eq!(until(26_400.0), "IN 7H 20M");
        assert_eq!(until(5.0), "IN 1M");
        assert!(parse("24:00").is_none() && parse("7").is_none() && parse("07:60").is_none());
    }
}
