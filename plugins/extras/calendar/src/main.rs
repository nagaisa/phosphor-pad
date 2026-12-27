//! Calendar: what's next and the rest of the day, from calendar feeds (iCal / .ics links, as Google
//! Calendar, Outlook, Proton, Nextcloud and Twitch's stream schedule all offer), with a reminder
//! alert before things start.
//!
//! Feeds are read every ten minutes while a calendar key is on screen or reminders are on. Repeating
//! events (RRULE) and time zones are handled by the rrule and chrono-tz crates.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

use phosphor_sdk::alerts::{self, Alert, Button};
use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

#[derive(Clone, Debug, PartialEq)]
struct Event {
    uid: String,
    title: String,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    all_day: bool,
    location: String,
    /// A meeting or event link, if it has one (URL, or a video call link in the location or notes).
    link: String,
    calendar: String,
}

// ───────────────────────── reading .ics ─────────────────────────

/// One property: name, parameters (upper-case names), value.
struct Prop {
    name: String,
    params: HashMap<String, String>,
    value: String,
}

/// Lines joined back together (a line starting with a space continues the one before), split up.
fn props(text: &str) -> Vec<Prop> {
    let mut lines: Vec<String> = vec![];
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&raw[1..]);
        } else if !raw.is_empty() {
            lines.push(raw.to_string());
        }
    }
    lines.into_iter().filter_map(|l| {
        // the value starts at the first colon that isn't inside a quoted parameter
        let mut quoted = false;
        let at = l.char_indices().find(|(_, c)| { if *c == '"' { quoted = !quoted; } *c == ':' && !quoted })?.0;
        let (head, value) = (&l[..at], &l[at + 1..]);
        let mut parts = head.split(';');
        let name = parts.next()?.to_uppercase();
        let params = parts.filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_uppercase(), v.trim_matches('"').to_string())).collect();
        Some(Prop { name, params, value: value.to_string() })
    }).collect()
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\N", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// A date or date-time: when, and whether it's a whole day.
fn when(p: &Prop) -> Option<(DateTime<Utc>, bool)> {
    let v = p.value.trim();
    if p.params.get("VALUE").is_some_and(|x| x == "DATE") || v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        return Some((Local.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest()?.with_timezone(&Utc), true));
    }
    if let Some(u) = v.strip_suffix('Z') {
        return Some((NaiveDateTime::parse_from_str(u, "%Y%m%dT%H%M%S").ok()?.and_utc(), false));
    }
    let naive = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?;
    let tz = p.params.get("TZID").and_then(|z| z.trim_start_matches('/').parse::<chrono_tz::Tz>().ok());
    let t = match tz {
        Some(tz) => tz.from_local_datetime(&naive).earliest()?.with_timezone(&Utc),
        None => Local.from_local_datetime(&naive).earliest()?.with_timezone(&Utc), // floating, or a zone name we don't know
    };
    Some((t, false))
}

/// "PT1H30M", "P1D", "P1W" → seconds.
fn duration(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') { Some(r) => (true, r), None => (false, s.strip_prefix('+').unwrap_or(s)) };
    let s = s.strip_prefix('P')?;
    let mut total = 0i64;
    let mut num = String::new();
    let mut in_time = false;
    for c in s.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => num.push(c),
            _ => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match (c, in_time) { ('W', _) => 604_800, ('D', _) => 86_400, ('H', true) => 3600, ('M', true) => 60, ('S', true) => 1, _ => return None };
            }
        }
    }
    Some(if neg { -total } else { total })
}

/// A video call or event link in some text (Meet, Zoom, Teams, Discord, Jitsi, Whereby, or any https link).
fn find_link(text: &str) -> Option<String> {
    let calls = ["meet.google.com", "zoom.us/", "teams.microsoft.com", "discord.gg", "discord.com/", "meet.jit.si", "whereby.com", "twitch.tv/"];
    let links: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"' || c == '(' || c == ')')
        .filter(|w| w.starts_with("https://")).collect();
    links.iter().find(|l| calls.iter().any(|c| l.contains(c))).or(links.first()).map(|l| l.trim_end_matches([',', '.', ';']).to_string())
}

/// The events of one .ics feed that touch the window [from, to), repeats expanded.
fn events(text: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Event> {
    let all = props(text);
    let calendar = all.iter().find(|p| p.name == "X-WR-CALNAME").map(|p| unescape(&p.value)).unwrap_or_default();
    // the VEVENT blocks
    let mut blocks: Vec<Vec<&Prop>> = vec![];
    let mut cur: Option<Vec<&Prop>> = None;
    let mut depth = 0;
    for p in &all {
        match (p.name.as_str(), p.value.to_uppercase().as_str()) {
            ("BEGIN", "VEVENT") => cur = Some(vec![]),
            ("END", "VEVENT") => { if let Some(b) = cur.take() { blocks.push(b); } }
            ("BEGIN", _) if cur.is_some() => depth += 1, // VALARM inside an event
            ("END", _) if cur.is_some() && depth > 0 => depth -= 1,
            _ => if depth == 0 && let Some(b) = cur.as_mut() { b.push(p); },
        }
    }
    // single changed occurrences (RECURRENCE-ID) replace the series' own
    let mut moved: HashSet<(String, i64)> = HashSet::new();
    for b in &blocks {
        if let (Some(uid), Some(rid)) = (b.iter().find(|p| p.name == "UID"), b.iter().find(|p| p.name == "RECURRENCE-ID"))
            && let Some((t, _)) = when(rid) {
                moved.insert((uid.value.clone(), t.timestamp()));
            }
    }
    let mut out = vec![];
    for b in &blocks {
        let get = |n: &str| b.iter().find(|p| p.name == n).copied();
        if get("STATUS").is_some_and(|s| s.value.eq_ignore_ascii_case("CANCELLED")) {
            continue;
        }
        let Some(ds) = get("DTSTART") else { continue };
        let Some((start, all_day)) = when(ds) else { continue };
        let length = get("DTEND").and_then(when).map(|(e, _)| (e - start).num_seconds())
            .or_else(|| get("DURATION").and_then(|d| duration(&d.value)))
            .unwrap_or(if all_day { 86_400 } else { 0 }).max(0);
        let title = get("SUMMARY").map(|p| unescape(&p.value)).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "(No title)".into());
        let location = get("LOCATION").map(|p| unescape(&p.value)).unwrap_or_default();
        let notes = get("DESCRIPTION").map(|p| unescape(&p.value)).unwrap_or_default();
        let link = get("URL").map(|p| p.value.trim().to_string()).filter(|u| u.starts_with("https://"))
            .or_else(|| find_link(&location)).or_else(|| find_link(&notes)).unwrap_or_default();
        let uid = get("UID").map(|p| p.value.clone()).unwrap_or_default();
        let make = |s: DateTime<Utc>| Event { uid: uid.clone(), title: title.clone(), start: s, end: s + chrono::Duration::seconds(length),
                                              all_day, location: location.clone(), link: link.clone(), calendar: calendar.clone() };
        let starts: Vec<DateTime<Utc>> = match get("RRULE").filter(|_| get("RECURRENCE-ID").is_none()) {
            None => vec![start],
            Some(rule) => {
                // hand the series to rrule as DTSTART, RRULE and EXDATEs, all in UTC (all-day ones at local midnight)
                let fmt = |t: DateTime<Utc>| t.format("%Y%m%dT%H%M%SZ").to_string();
                let mut s = format!("DTSTART:{}\nRRULE:{}", fmt(start), rule.value.trim());
                for ex in b.iter().filter(|p| p.name == "EXDATE") {
                    for v in ex.value.split(',') {
                        let one = Prop { name: "EXDATE".into(), params: ex.params.clone(), value: v.to_string() };
                        if let Some((t, _)) = when(&one) {
                            s.push_str(&format!("\nEXDATE:{}", fmt(t)));
                        }
                    }
                }
                match s.parse::<rrule::RRuleSet>() {
                    Ok(set) => {
                        let tz = rrule::Tz::UTC;
                        let after = (from - chrono::Duration::seconds(length + 1)).with_timezone(&tz);
                        set.after(after).before(to.with_timezone(&tz)).all(500).dates.into_iter().map(|d| d.with_timezone(&Utc)).collect()
                    }
                    Err(e) => {
                        tracing::debug!("calendar: a repeat rule we can't read ({e}): {}", rule.value);
                        vec![start]
                    }
                }
            }
        };
        for s in starts {
            if get("RECURRENCE-ID").is_none() && moved.contains(&(uid.clone(), s.timestamp())) {
                continue;
            }
            let e = make(s);
            if e.end > from && e.start < to || (length == 0 && e.start >= from && e.start < to) {
                out.push(e);
            }
        }
    }
    out
}

// ───────────────────────── the plugin ─────────────────────────

#[derive(Default)]
struct Cal {
    events: Vec<Event>,
    /// Per feed: an error, or how many events it had.
    feeds: Vec<(String, Result<usize, String>)>,
    loaded: i64,
    /// Reminders already shown: (uid, start).
    reminded: HashSet<(String, i64)>,
}

struct Calendar {
    api: Arc<PluginApi>,
    cal: Mutex<Cal>,
    changed: watch::Sender<u64>,
    users: std::sync::atomic::AtomicUsize,
    wake: Notify,
}

fn feeds(settings: &Value) -> Vec<String> {
    settings["feeds"].as_str().unwrap_or("").lines().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| if let Some(r) = l.strip_prefix("webcal://") { format!("https://{r}") } else { l.to_string() }).collect()
}

/// A feed's address as it's safe to show: secret links carry the secret in the path, so only the site.
fn shown(feed: &str) -> String {
    if feed.starts_with("http") {
        url::Url::parse(feed).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| "link".into())
    } else {
        std::path::Path::new(feed).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| feed.into())
    }
}

impl Calendar {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    async fn fetch(&self, feed: &str) -> Result<String> {
        if feed.starts_with("https://") || feed.starts_with("http://") {
            let r = self.api.http().get(feed).timeout(Duration::from_secs(20)).send().await?;
            if !r.status().is_success() {
                bail!("the calendar site said {}", r.status());
            }
            Ok(r.text().await?)
        } else {
            let path = shellexpand(feed);
            Ok(tokio::fs::read_to_string(&path).await?)
        }
    }

    async fn load(&self) {
        let now = Utc::now();
        let (from, to) = (now - chrono::Duration::days(1), now + chrono::Duration::days(15));
        let mut all = vec![];
        let mut report = vec![];
        for f in feeds(&self.api.settings()) {
            match self.fetch(&f).await {
                Ok(text) if text.contains("BEGIN:VCALENDAR") => {
                    let mut ev = events(&text, from, to);
                    report.push((shown(&f), Ok(ev.len())));
                    all.append(&mut ev);
                }
                Ok(_) => report.push((shown(&f), Err("that isn't a calendar feed (.ics)".into()))),
                Err(e) => report.push((shown(&f), Err(format!("{e:#}")))),
            }
        }
        all.sort_by_key(|e| (e.start, e.end));
        all.dedup_by(|a, b| a.uid == b.uid && a.start == b.start && !a.uid.is_empty());
        let mut c = self.cal.lock();
        c.events = all;
        c.feeds = report;
        c.loaded = now.timestamp();
        drop(c);
        self.emit();
    }

    /// Reminders for what starts soon, as the settings say.
    fn remind(&self) {
        let s = self.api.settings();
        let mins = s["remind"].as_str().and_then(|m| m.parse::<i64>().ok()).unwrap_or(0);
        let Some(style) = alerts::style(s["remind_style"].as_str().or(Some("card"))) else { return };
        if mins <= 0 {
            return;
        }
        let now = Utc::now();
        let soon: Vec<Event> = {
            let mut c = self.cal.lock();
            let list: Vec<Event> = c.events.iter().filter(|e| !e.all_day && e.start > now && (e.start - now).num_seconds() <= mins * 60).cloned().collect();
            list.into_iter().filter(|e| c.reminded.insert((e.uid.clone(), e.start.timestamp()))).collect()
        };
        let app = self.api.clone();
        for e in soon {
            let id = format!("calendar:{}:{}", e.uid, e.start.timestamp());
            let at = e.start.with_timezone(&Local).format("%H:%M").to_string();
            let left = ((e.start - now).num_seconds() + 59) / 60;
            // the place, unless it's just the call link (that's the Join button)
            let place = if e.location.trim().starts_with("https://") || e.location.trim() == e.link { "" } else { e.location.trim() };
            let detail = if place.is_empty() { format!("starts in {left} min, at {at}") } else { format!("starts in {left} min, at {at} · {place}") };
            let buttons = if e.link.is_empty() { vec![] } else { vec![Button::new("Join", "core.open-url", json!({"url": e.link, "where": "computer"}))] };
            alerts::raise(&app, Alert { id: &id, title: &e.title, detail: &detail, value: &at, level: "done", style, buttons, ..Default::default() });
            // gone once it has started
            let (app2, id2, until) = (app.clone(), id.clone(), (e.start - now).num_seconds().max(0) as u64 + 60);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(until)).await;
                alerts::clear(&app2, &id2);
            });
        }
    }

    async fn run(self: Arc<Self>) {
        let mut settings = self.api.watch_settings();
        loop {
            let wanted = self.users.load(std::sync::atomic::Ordering::Relaxed) > 0
                || settings.borrow()["remind"].as_str().is_some_and(|m| m != "0" && !m.is_empty());
            if wanted && !feeds(&self.api.settings()).is_empty() {
                if Utc::now().timestamp() - self.cal.lock().loaded >= 600 {
                    self.load().await;
                }
                self.remind();
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = self.wake.notified() => {}
                r = settings.changed() => {
                    if r.is_err() { return; }
                    self.cal.lock().loaded = 0; // other feeds: read them again
                }
            }
        }
    }

    /// While a key is mounted: feeds stay fresh and the key repaints every half minute.
    async fn watch(self: &Arc<Self>, ctx: &Ctx, paint: impl Fn(&[Event], &Ctx) -> Value) -> Result<()> {
        struct Using(Arc<Calendar>);
        impl Drop for Using {
            fn drop(&mut self) {
                self.0.users.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.users.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _using = Using(self.clone());
        self.wake.notify_one();
        let mut rx = self.changed.subscribe();
        loop {
            let patch = if feeds(&self.api.settings()).is_empty() {
                json!({"view": "text", "big": "CALENDAR", "sub": "ADD A FEED IN SETTINGS", "dim": true})
            } else {
                let c = self.cal.lock();
                let mine: Vec<Event> = c.events.iter().filter(|e| {
                    let only = ctx.str("calendar");
                    only.trim().is_empty() || e.calendar.to_lowercase().contains(&only.trim().to_lowercase())
                }).cloned().collect();
                drop(c);
                paint(&mine, ctx)
            };
            ctx.set(patch);
            tokio::select! {
                r = rx.changed() => if r.is_err() { return Ok(()) },
                _ = async { tokio::time::sleep(Duration::from_secs(30)).await; ctx.rest().await; } => {}
            }
        }
    }
}

/// "~/x.ics" → the home folder's.
fn shellexpand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
        None => p.to_string(),
    }
}

/// "NOW", "12 MIN", "2 H", "14:30", "TOMORROW 9:00", "FRI 14:30".
fn until(e: &Event, now: DateTime<Utc>) -> String {
    if e.start <= now {
        return "NOW".into();
    }
    let s = (e.start - now).num_seconds();
    let local = e.start.with_timezone(&Local);
    let today = now.with_timezone(&Local).date_naive();
    if e.all_day {
        return if local.date_naive() == today { "TODAY".into() } else if local.date_naive() == today.succ_opt().unwrap_or(today) { "TOMORROW".into() } else { local.format("%a %-d").to_string().to_uppercase() };
    }
    if s < 3600 {
        format!("{} MIN", (s + 59) / 60)
    } else if local.date_naive() == today {
        local.format("%H:%M").to_string()
    } else if local.date_naive() == today.succ_opt().unwrap_or(today) {
        format!("TMRW {}", local.format("%H:%M"))
    } else {
        local.format("%a %H:%M").to_string().to_uppercase()
    }
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let cal = Arc::new(Calendar { api: api.clone(), cal: Mutex::default(), changed: tx, users: Default::default(), wake: Notify::new() });
    api.task(cal.clone().run());
    let c = cal.clone();
    api.route("status", move |_q: HashMap<String, String>| {
        let c = c.clone();
        async move {
            if feeds(&c.api.settings()).is_empty() {
                return reply(&json!({"status": "No feeds yet"}));
            }
            c.load().await;
            let k = c.cal.lock();
            let parts: Vec<String> = k.feeds.iter().map(|(name, r)| match r {
                Ok(n) => format!("{name}: {n} events in the next two weeks"),
                Err(e) => format!("{name}: {e}"),
            }).collect();
            let ok = k.feeds.iter().all(|(_, r)| r.is_ok());
            reply(&json!({"status": parts.join(" · "), "ok": ok}))
        }
    });
    let (n1, n2, a1) = (cal.clone(), cal.clone(), cal.clone());
    let only = json!({"key": "calendar", "label": "Only the calendar called", "type": "text", "default": "", "placeholder": "All of them"});
    vec![
        Action::new("next", "Next Event").icon("i:calendar")
            .desc("What's next in your calendar and when. Lit when it's about to start or going on. Press to join its video call (Meet, Zoom, Teams, Discord…) if it has one.")
            .fields(json!([only.clone(),
                {"key": "allday", "label": "Include all-day events", "type": "toggle", "default": false},
                {"key": "soon", "label": "Light up this many minutes before", "type": "number", "default": 10, "min": 0}]))
            .on_press(move |ctx| {
                let c = n1.clone();
                async move {
                    let now = Utc::now();
                    let next = c.cal.lock().events.iter().find(|e| e.end > now && (!e.all_day || ctx.bool("allday", false))).cloned();
                    match next {
                        Some(e) if !e.link.is_empty() => { ctx.open_on_device(&e.link); Ok(()) }
                        Some(e) => { ctx.toast(&format!("{} · {}{}", e.title, until(&e, now).to_lowercase(), if e.location.is_empty() { String::new() } else { format!(" · {}", e.location) }), "info"); Ok(()) }
                        None => bail!("Nothing coming up"),
                    }
                }
            })
            .on_mount(move |ctx| {
                let c = n2.clone();
                async move {
                    c.watch(&ctx, |events, ctx| {
                        let now = Utc::now();
                        let Some(e) = events.iter().find(|e| e.end > now && (!e.all_day || ctx.bool("allday", false))) else {
                            return json!({"view": "text", "big": "FREE", "sub": "NOTHING COMING UP", "active": null, "dim": true, "alert": null});
                        };
                        let soon = ctx.f64("soon", 10.0) as i64;
                        let lit = e.start <= now || (e.start - now).num_seconds() <= soon * 60;
                        json!({"view": "text", "big": until(e, now), "sub": e.title.to_uppercase(), "active": if lit { json!(true) } else { Value::Null },
                               "alert": if e.start > now && lit { json!(true) } else { Value::Null }, "dim": null})
                    }).await
                }
            }),
        Action::new("agenda", "Agenda").icon("i:list").size(2, 2)
            .desc("The rest of today (or the next few days) from your calendar, with what's on now highlighted.")
            .fields(json!([only,
                {"key": "days", "label": "Shows", "type": "select", "default": "1",
                 "options": [{"value": "1", "label": "Today (tomorrow once today's done)"}, {"value": "3", "label": "The next 3 days"}, {"value": "7", "label": "The next week"}]}]))
            .on_mount(move |ctx| {
                let c = a1.clone();
                async move {
                    c.watch(&ctx, |events, ctx| {
                        let now = Utc::now();
                        let local = now.with_timezone(&Local);
                        let days: i64 = ctx.str("days").parse().unwrap_or(1);
                        let today = local.date_naive();
                        let end_day = |d: NaiveDate| Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map(|t| t.with_timezone(&Utc)).unwrap_or(now);
                        let mut head = local.format("TODAY · %a %-d %b").to_string().to_uppercase();
                        let mut until_t = end_day(today + chrono::Duration::days(days));
                        let mut list: Vec<&Event> = events.iter().filter(|e| e.end > now && e.start < until_t).collect();
                        if list.is_empty() && days == 1 {
                            // today's done: tomorrow
                            until_t = end_day(today + chrono::Duration::days(2));
                            list = events.iter().filter(|e| e.end > now && e.start < until_t).collect();
                            head = (local + chrono::Duration::days(1)).format("TOMORROW · %a %-d %b").to_string().to_uppercase();
                        }
                        let rows: Vec<Value> = list.iter().take(12).map(|e| {
                            let s = e.start.with_timezone(&Local);
                            let on = e.start <= now;
                            let pct = if on && e.end > e.start { ((now - e.start).num_seconds() * 100 / (e.end - e.start).num_seconds().max(1)).min(100) } else { 0 };
                            let time = if e.all_day { "ALL DAY".to_string() }
                                else if days > 1 && s.date_naive() != today { s.format("%a %H:%M").to_string().to_uppercase() }
                                else { s.format("%H:%M").to_string() };
                            json!({"label": e.title, "note": time, "value": if on { "NOW".to_string() } else if !e.all_day && (e.start - now).num_seconds() < 3600 { until(e, now) } else { String::new() },
                                   "pct": pct, "win": on})
                        }).collect();
                        let foot = if rows.is_empty() { "NOTHING ELSE".to_string() } else { format!("{} EVENT{}", rows.len(), if rows.len() == 1 { "" } else { "S" }) };
                        json!({"view": "list", "head": head, "rows": rows, "foot": foot, "state": if list.iter().any(|e| e.start <= now) { "active" } else { "idle" }})
                    }).await
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Work\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261221T090000Z\r\nDTEND:20261221T093000Z\r\n\
SUMMARY:Stand\\, up\r\nRRULE:FREQ=DAILY;COUNT=5\r\nEXDATE:20261223T090000Z\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nBEGIN:VALARM\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20261222T090000Z\r\nDTSTART:20261222T100000Z\r\nDURATION:PT1H\r\nSUMMARY:Stand up (moved)\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:b\r\nDTSTART;TZID=Europe/Berlin:20261221T150000\r\nDTEND;TZID=Europe/Berlin:20261221T160000\r\nSUMMARY:Long title that goes\r\n  on\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c\r\nDTSTART;VALUE=DATE:20261224\r\nSUMMARY:Holiday\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn reads_repeats_moves_time_zones_and_links() {
        let from = Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap();
        let ev = events(ICS, from, from + chrono::Duration::days(10));
        let stand: Vec<_> = ev.iter().filter(|e| e.uid == "a").map(|e| (e.start.format("%d %H:%M").to_string(), e.title.as_str())).collect();
        assert_eq!(stand, vec![("21 09:00".to_string(), "Stand, up"), ("24 09:00".into(), "Stand, up"), ("25 09:00".into(), "Stand, up"), ("22 10:00".into(), "Stand up (moved)")]);
        assert_eq!(ev[0].link, "https://meet.google.com/abc-defg-hij");
        assert_eq!(ev[0].calendar, "Work");
        let b = ev.iter().find(|e| e.uid == "b").unwrap();
        assert_eq!(b.start, Utc.with_ymd_and_hms(2026, 12, 21, 14, 0, 0).unwrap()); // Berlin is UTC+1 in winter
        assert_eq!(b.title, "Long title that goes on");
        assert!(ev.iter().all(|e| e.uid != "c")); // cancelled
    }

    #[test]
    fn durations_and_links() {
        assert_eq!(duration("PT1H30M"), Some(5400));
        assert_eq!(duration("P1D"), Some(86400));
        assert_eq!(duration("P1W"), Some(604800));
        assert_eq!(find_link("Join: https://zoom.us/j/123, or https://x.org"), Some("https://zoom.us/j/123".into()));
        assert_eq!(shown("https://calendar.google.com/calendar/ical/secret/basic.ics"), "calendar.google.com");
    }
}
