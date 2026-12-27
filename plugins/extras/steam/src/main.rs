//! Steam: what's being played, and for how long.
//!
//! Everything is read from Steam's own files on this computer; no account or key is needed. Steam logs the
//! start and end of every game, which gives sessions and days (also from before Phosphor was running), and
//! keeps the total time per game in its settings. Steam is only asked online for the name of a game that
//! isn't installed any more (by its number), and that can be turned off.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, bail};
use chrono::{Local, NaiveDateTime, TimeZone, Timelike};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::watch;

use phosphor_sdk::open_on_computer;
use phosphor_sdk::{num, Action, Ctx, PluginApi, RouteResponse};

const SAME_SESSION: i64 = 300; // a game restarted within five minutes carries on the same session
const KEEP_DAYS: i64 = 400;

// ───────────── Steam's files ─────────────

/// Reads Valve's text format: "key" "value" and "key" { … }.
fn parse_vdf(text: &str) -> Value {
    let mut stack: Vec<(String, Map<String, Value>)> = vec![(String::new(), Map::new())];
    let mut key: Option<String> = None;
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                let mut s = String::new();
                while let Some(c) = it.next() {
                    match c { '"' => break, '\\' => s.extend(it.next()), c => s.push(c) }
                }
                match key.take() {
                    None => key = Some(s),
                    Some(k) => { stack.last_mut().unwrap().1.insert(k, Value::String(s)); }
                }
            }
            '{' => stack.push((key.take().unwrap_or_default(), Map::new())),
            '}' if stack.len() > 1 => {
                let (k, v) = stack.pop().unwrap();
                stack.last_mut().unwrap().1.insert(k, Value::Object(v));
            }
            _ => {}
        }
    }
    while stack.len() > 1 { // cut short
        let (k, v) = stack.pop().unwrap();
        stack.last_mut().unwrap().1.insert(k, Value::Object(v));
    }
    Value::Object(stack.pop().unwrap().1)
}

/// Steam's folder: the one used last, if there's a normal and a Flatpak one.
fn steam_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").ok()?);
    let list: &[&str] = if cfg!(target_os = "macos") { &["Library/Application Support/Steam"] }
        else { &[".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", "snap/steam/common/.local/share/Steam"] };
    list.iter().map(|p| home.join(p)).filter(|p| p.join("steamapps").is_dir()).max_by_key(|p| stamp(&p.join("logs/gameprocess_log.txt")))
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())))
}

fn is_tool(name: &str) -> bool {
    name.starts_with("Proton ") || name.starts_with("Steam Linux Runtime") || name.starts_with("Steamworks Common")
}

/// Installed games: number → name.
fn installed(steam: &Path) -> HashMap<String, String> {
    let libs = parse_vdf(&std::fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default());
    let mut dirs: BTreeSet<PathBuf> = libs["libraryfolders"].as_object().into_iter().flatten().filter_map(|(_, l)| Some(PathBuf::from(l["path"].as_str()?))).collect();
    dirs.insert(steam.to_path_buf());
    let mut out = HashMap::new();
    for f in dirs.iter().filter_map(|d| std::fs::read_dir(d.join("steamapps")).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "acf")) {
        let m = parse_vdf(&std::fs::read_to_string(f).unwrap_or_default());
        if let (Some(id), Some(name)) = (m["AppState"]["appid"].as_str(), m["AppState"]["name"].as_str()) {
            out.insert(id.into(), name.into());
        }
    }
    out
}

/// Number → (minutes played in total, last played), from the account used last.
fn totals(steam: &Path) -> HashMap<String, (i64, i64)> {
    let file = std::fs::read_dir(steam.join("userdata")).into_iter().flatten().flatten().map(|e| e.path().join("config/localconfig.vdf")).max_by_key(|p| stamp(p));
    let v = parse_vdf(&file.and_then(|f| std::fs::read(f).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default());
    let soft = &v["UserLocalConfigStore"]["Software"];
    let steam = [&soft["Valve"], &soft["valve"]].into_iter().flat_map(|v| [&v["Steam"], &v["steam"]]).find(|s| s["apps"].is_object()).cloned().unwrap_or_default();
    steam["apps"].as_object().into_iter().flatten().filter(|(_, a)| !a["Playtime"].is_null() || !a["LastPlayed"].is_null())
        .map(|(id, a)| (id.clone(), (num(&a["Playtime"]).unwrap_or(0.0) as i64, num(&a["LastPlayed"]).unwrap_or(0.0) as i64))).collect()
}

// ───────────── sessions ─────────────

#[derive(Debug, Clone, PartialEq)]
struct Session {
    app: String,
    start: i64,
    end: i64,
    running: bool,
}

/// "[2026-12-17 00:48:51] AppID 602960 adding PID 44944 as a tracked process": a game runs from its first
/// process to its last. `alive` says whether a process is still there, for when Steam didn't get to write the end.
fn sessions(log: &str, now: i64, alive: impl Fn(u32, i64) -> bool) -> Vec<Session> {
    let mut open: BTreeMap<String, (i64, BTreeMap<u32, i64>)> = BTreeMap::new();
    let mut out = vec![];
    let mut at = 0;
    let mut close = |app: String, start: i64, end: i64| out.push(Session { app, start, end: end.max(start), running: false });
    for line in log.lines() {
        let Some((time, rest)) = line.strip_prefix('[').and_then(|l| l.split_once("] ")) else { continue };
        let Some(t) = NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S").ok().and_then(|t| Local.from_local_datetime(&t).earliest()) else { continue };
        let before = at;
        at = t.timestamp();
        let w: Vec<&str> = rest.split_whitespace().take(6).collect();
        match w[..] {
            ["AppID", app, "adding", "PID", pid, ..] => {
                if let Ok(pid) = pid.parse() { open.entry(app.into()).or_insert_with(|| (at, BTreeMap::new())).1.insert(pid, at); }
            }
            ["AppID", app, "no", "longer", "tracking", "PID"] => {
                let pid = rest.split_whitespace().nth(6).and_then(|p| p.trim_end_matches(',').parse().ok());
                if let (Some(o), Some(pid)) = (open.get_mut(app), pid) {
                    o.1.remove(&pid);
                    if o.1.is_empty() { let o = open.remove(app).unwrap(); close(app.into(), o.0, at); }
                }
            }
            ["Game", app, "going", "away;", ..] => if let Some(o) = open.remove(app) { close(app.into(), o.0, at); },
            // Steam started afresh: whatever was still open ended before this
            ["Client", "version:", ..] => for (app, o) in std::mem::take(&mut open) { close(app, o.0, before); },
            _ => {}
        }
    }
    for (app, (start, pids)) in open {
        let running = pids.iter().any(|(p, t)| alive(*p, *t));
        out.push(Session { app, start, end: if running { now } else { at.max(start) }, running });
    }
    out.sort_by_key(|s| s.start);
    out
}

/// Adds what Phosphor remembers to what's in the log: Steam starts its log over now and then, and after a
/// power cut it has no end for the game, so then the last time it was seen running counts.
fn add_kept(all: &mut Vec<Session>, kept: &[Session], since: i64) {
    let oldest = all.first().map_or(i64::MAX, |s| s.start);
    for s in all.iter_mut().filter(|s| !s.running) {
        s.end = kept.iter().filter(|k| k.app == s.app && k.start == s.start).map(|k| k.end).fold(s.end, i64::max);
    }
    all.splice(0..0, kept.iter().filter(|s| s.start < oldest && s.start > since).cloned());
}

/// Is this process still the one Steam saw start at `seen`, and not a later one with the same number?
fn process_alive(pid: u32, seen: i64) -> bool {
    std::fs::metadata(format!("/proc/{pid}")).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).is_some_and(|t| cfg!(not(target_os = "linux")) || started(pid).unwrap_or(t.as_secs() as i64) <= seen + 10)
}

fn started(pid: u32) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks: i64 = stat.rsplit_once(") ")?.1.split_whitespace().nth(19)?.parse().ok()?; // 100 a second on Linux
    let boot: i64 = std::fs::read_to_string("/proc/stat").ok()?.lines().find_map(|l| l.strip_prefix("btime "))?.trim().parse().ok()?;
    Some(boot + ticks / 100)
}

// ───────────── sums ─────────────

#[derive(Debug, Clone, Default, PartialEq)]
struct Library {
    found: bool,
    names: HashMap<String, String>,
    totals: HashMap<String, (i64, i64)>,
    sessions: Vec<Session>, // oldest first
}

/// The start of the day `back` days ago. A day starts at `hour`, so late nights can count for the evening before.
fn day_start(now: i64, hour: u32, back: i64) -> i64 {
    let t = Local.timestamp_opt(now, 0).earliest().unwrap_or_else(Local::now);
    let day = t.date_naive() - chrono::Duration::days(back + (t.hour() < hour) as i64);
    day.and_hms_opt(hour, 0, 0).and_then(|d| Local.from_local_datetime(&d).earliest()).map_or(now, |d| d.timestamp())
}

impl Library {
    fn name(&self, app: &str) -> String {
        self.names.get(app).cloned().unwrap_or_else(|| if app.len() > 9 { "Non-Steam game".into() } else { format!("Game {app}") })
    }
    fn games(&self) -> impl DoubleEndedIterator<Item = &Session> {
        self.sessions.iter().filter(|s| !self.names.get(&s.app).is_some_and(|n| is_tool(n)))
    }
    fn running(&self) -> Option<&Session> {
        self.games().rev().find(|s| s.running)
    }
    /// What's being played, or what was played last.
    fn current(&self) -> Option<String> {
        self.running().or_else(|| self.games().max_by_key(|s| s.end)).map(|s| s.app.clone())
            .or_else(|| self.totals.iter().filter(|(_, t)| t.1 > 0).max_by_key(|(_, t)| t.1).map(|(a, _)| a.clone()))
    }
    fn find(&self, want: &str) -> Option<String> {
        let w = want.trim();
        self.names.iter().find(|(_, n)| n.eq_ignore_ascii_case(w)).map(|(a, _)| a.clone())
            .or_else(|| (!w.is_empty() && w.bytes().all(|c| c.is_ascii_digit())).then(|| w.to_string()))
    }
    /// Seconds played between two moments: one game, or all of them.
    fn between(&self, app: Option<&str>, from: i64, to: i64, now: i64) -> i64 {
        self.games().filter(|s| app.is_none_or(|a| a == s.app)).map(|s| ((if s.running { now } else { s.end }).min(to) - s.start.max(from)).max(0)).sum()
    }
    /// The latest session: (seconds, still going).
    fn session(&self, app: &str, now: i64) -> (i64, bool) {
        let (mut sum, mut next, mut running) = (0, None, false);
        for s in self.games().rev().filter(|s| s.app == app) {
            let end = if s.running { now } else { s.end };
            if next.is_some_and(|n| n - end > SAME_SESSION) { break; }
            running |= s.running;
            sum += end - s.start;
            next = Some(s.start);
        }
        (sum, running)
    }
    /// Steam's own total, plus what it hasn't added yet.
    fn total(&self, app: &str, now: i64) -> i64 {
        let (min, last) = self.totals.get(app).copied().unwrap_or_default();
        min * 60 + self.games().filter(|s| s.app == app && (s.running || s.end > last + 60)).map(|s| (if s.running { now } else { s.end }) - s.start.max(last)).filter(|s| *s > 0).sum::<i64>()
    }
}

/// "1h 25m"; while it's counting, the first hour shows seconds: "25:13".
fn span(s: i64, ticking: bool) -> String {
    let s = s.max(0);
    match s {
        s if s >= 360_000 => { let h = (s / 3600).to_string(); if h.len() > 3 { format!("{},{}h", &h[..h.len() - 3], &h[h.len() - 3..]) } else { format!("{h}h") } }
        s if s >= 3600 => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
        s if ticking => format!("{}:{:02}", s / 60, s % 60),
        s => format!("{}m", s / 60),
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ───────────── following along ─────────────

struct Steam {
    api: Arc<PluginApi>,
    lib: watch::Sender<Arc<Library>>,
    users: watch::Sender<usize>,
    shown: Mutex<HashMap<String, String>>, // playtime key → the figure it was switched to
}

struct User(Arc<Steam>);
impl Drop for User {
    fn drop(&mut self) {
        self.0.users.send_modify(|n| *n -= 1);
    }
}

impl Steam {
    fn read(&self) -> Library {
        let Some(dir) = steam_dir() else { return Library::default() };
        let text = |n: &str| std::fs::read(dir.join("logs").join(n)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let t = now();
        let mut all = sessions(&(text("gameprocess_log.previous.txt") + "\n" + &text("gameprocess_log.txt")), t, process_alive);
        let kept: Vec<Session> = self.api.storage.get("sessions").as_array().into_iter().flatten().filter_map(|s| Some(Session { app: s[0].as_str()?.into(), start: s[1].as_i64()?, end: s[2].as_i64()?, running: false })).collect();
        add_kept(&mut all, &kept, t - KEEP_DAYS * 86400);
        let stale = all.iter().any(|s| match kept.iter().find(|k| k.app == s.app && k.start == s.start) { None => true, Some(k) if s.running => s.end - k.end >= 60, Some(k) => k.end != s.end });
        if stale || all.len() != kept.len() {
            self.api.storage.set("sessions", json!(all.iter().map(|s| json!([s.app, s.start, s.end])).collect::<Vec<_>>()));
        }
        let saved = self.api.storage.get("names");
        let mut names: HashMap<String, String> = saved.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
        let known = names.len();
        let fresh = installed(&dir);
        let changed = fresh.iter().any(|(k, v)| names.get(k) != Some(v));
        names.extend(fresh);
        if changed || names.len() != known {
            self.api.storage.set("names", json!(names.iter().collect::<BTreeMap<_, _>>()));
        }
        Library { found: true, totals: totals(&dir), names, sessions: all }
    }

    async fn follow(self: Arc<Self>) {
        let mut seen = None;
        let mut users = self.users.subscribe();
        let mut names_at: Option<std::time::Instant> = None;
        loop {
            let stamps = steam_dir().map(|d| (stamp(&d.join("logs/gameprocess_log.txt")), stamp(&d.join("steamapps"))));
            let running = self.lib.borrow().running().is_some();
            let age = names_at.map_or(u64::MAX, |t| t.elapsed().as_secs());
            // Steam's files change little; while a game runs, also check that it's really still there
            if seen.as_ref() != Some(&stamps) || age > if running { 10 } else { 120 } {
                seen = Some(stamps);
                names_at = Some(std::time::Instant::now());
                let me = self.clone();
                if let Ok(l) = tokio::task::spawn_blocking(move || me.read()).await {
                    self.lib.send_if_modified(|old| { let new = **old != l; if new { *old = Arc::new(l); } new });
                }
                self.look_up_names().await;
            }
            let wait = if *users.borrow_and_update() > 0 { 2 } else { 60 };
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(wait)) => {}, r = users.changed() => if r.is_err() { return } }
        }
    }

    /// Games that were played but aren't installed have no name on this computer.
    async fn look_up_names(&self) {
        if self.api.settings()["lookup"] == false { return; }
        let lib = self.lib.borrow().clone();
        let mut tried = self.api.storage.get("asked");
        let missing: BTreeSet<&String> = lib.sessions.iter().map(|s| &s.app).filter(|a| a.len() < 10 && !lib.names.contains_key(*a) && num(&tried[a.as_str()]).is_none_or(|t| now() - t as i64 > 7 * 86400)).collect();
        for app in missing.into_iter().take(5) {
            let url = format!("https://store.steampowered.com/api/appdetails?appids={app}&filters=basic&l=english");
            let Ok(Ok(r)) = tokio::time::timeout(Duration::from_secs(10), self.api.http().get(&url).send()).await else { return };
            let v: Value = r.json().await.unwrap_or_default();
            if let Some(name) = v[app.as_str()]["data"]["name"].as_str() {
                let mut names = self.api.storage.get("names");
                if !names.is_object() { names = json!({}); }
                names[app.as_str()] = json!(name);
                self.api.storage.set("names", names);
                self.lib.send_modify(|l| { let mut n = (**l).clone(); n.names.insert(app.clone(), name.into()); *l = Arc::new(n); });
            } else {
                if !tried.is_object() { tried = json!({}); }
                tried[app.as_str()] = json!(now());
                self.api.storage.set("asked", tried.clone());
            }
        }
    }

    fn hour(&self) -> u32 {
        num(&self.api.settings()["day"]).unwrap_or(0.0).clamp(0.0, 12.0) as u32
    }

    fn art(&self, app: &str, kind: &str) -> Value {
        if find_art(app, kind).is_some() { json!(self.api.url(&format!("art?app={app}&kind={kind}"))) } else { Value::Null }
    }

    /// Repaints a key every second, so times tick.
    async fn live(self: Arc<Self>, ctx: Ctx, paint: fn(&Steam, &Library, &Ctx) -> Value) -> anyhow::Result<()> {
        let mut lib = self.lib.subscribe();
        self.users.send_modify(|n| *n += 1);
        let _user = User(self.clone());
        loop {
            ctx.rest().await;
            let l = lib.borrow_and_update().clone();
            ctx.set(paint(&self, &l, &ctx));
            let wait = if l.running().is_some() { 1 } else { 15 };
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(wait)) => {}, r = lib.changed() => r? }
        }
    }
}

/// A picture from Steam's own cache. `kind`: wide (a banner) or tall (a box cover).
fn find_art(app: &str, kind: &str) -> Option<PathBuf> {
    if app.is_empty() || !app.bytes().all(|c| c.is_ascii_digit()) { return None; }
    let dir = steam_dir()?.join("appcache/librarycache");
    let names: &[&str] = if kind == "tall" { &["library_600x900.jpg", "library_capsule.jpg", "library_header.jpg", "header.jpg"] } else { &["library_hero.jpg", "library_header.jpg", "header.jpg", "library_600x900.jpg"] };
    let own = dir.join(app);
    let mut places = vec![own.clone()];
    places.extend(std::fs::read_dir(&own).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    names.iter().find_map(|n| places.iter().map(|p| p.join(n)).find(|f| f.is_file()).or_else(|| Some(dir.join(format!("{app}_{n}"))).filter(|f| f.is_file())))
}

// ───────────── keys ─────────────

/// The game a key is about: one picked by name, or the current one.
fn game_of(lib: &Library, ctx: &Ctx) -> Option<String> {
    let want = ctx.str("game");
    if want.trim().is_empty() { lib.current() } else { lib.find(&want) }
}

fn nothing(lib: &Library, ctx: &Ctx) -> &'static str {
    if !lib.found { "NO STEAM" } else if ctx.str("game").trim().is_empty() { "NO GAMES" } else { "NOT FOUND" }
}

fn paint_dashboard(me: &Steam, lib: &Library, ctx: &Ctx) -> Value {
    let Some(app) = game_of(lib, ctx) else {
        return json!({"view": "text", "big": "–", "sub": nothing(lib, ctx), "game": null});
    };
    let (t, hour) = (now(), me.hour());
    let (session, running) = lib.session(&app, t);
    let day = |back: i64| lib.between(Some(&app), day_start(t, hour, back), if back == 0 { t } else { day_start(t, hour, back - 1) }, t);
    let days: Vec<i64> = (0..7).rev().map(day).collect();
    let names: Vec<String> = (0..7).rev().map(|b| Local.timestamp_opt(day_start(t, hour, b), 0).earliest().map_or(String::new(), |d| d.format("%a").to_string()[..1].to_string())).collect();
    let (w, h) = ctx.size();
    json!({"view": "game", "big": null, "sub": null, "game": {
        "name": lib.name(&app), "running": running, "art": me.art(&app, if h > w { "tall" } else { "wide" }),
        "session": span(session, running), "today": span(days[6], false), "week": span(days.iter().sum(), false), "total": span(lib.total(&app, t), false),
        "days": days.iter().map(|d| d / 60).collect::<Vec<_>>(), "labels": names}})
}

const FIGURES: [(&str, &str); 4] = [("session", "SESSION"), ("today", "TODAY"), ("week", "7 DAYS"), ("total", "TOTAL")];

fn figure(me: &Steam, ctx: &Ctx) -> String {
    let set = || { let s = ctx.str("show"); if s.is_empty() { "today".into() } else { s } };
    let f = me.shown.lock().get(&ctx.key_id).cloned().unwrap_or_else(set);
    if ctx.str("of") == "all" && (f == "session" || f == "total") { "today".into() } else { f }
}

fn paint_time(me: &Steam, lib: &Library, ctx: &Ctx) -> Value {
    let all = ctx.str("of") == "all";
    let one = ctx.str("of") == "one";
    let app = if all { None } else if one { lib.find(&ctx.str("game")) } else { lib.current() };
    let title = |auto: &str| if ctx.key["title"].as_str().is_some_and(|t| !t.is_empty()) { Value::Null } else { json!(auto) };
    if app.is_none() && !(all && lib.found) {
        return json!({"view": "text", "big": "–", "sub": if !lib.found { "NO STEAM" } else if one { "PICK A GAME" } else { "NO GAMES" }, "title": title("Playtime"), "active": null});
    }
    let (t, hour, a) = (now(), me.hour(), app.as_deref());
    let f = figure(me, ctx);
    let running = lib.running().is_some_and(|s| a.is_none_or(|a| a == s.app));
    let (secs, label) = match f.as_str() {
        "session" => (a.map_or(0, |a| lib.session(a, t).0), if running { "SESSION" } else { "LAST SESSION" }),
        "week" => (lib.between(a, day_start(t, hour, 6), t, t), "7 DAYS"),
        "total" => (a.map_or(0, |a| lib.total(a, t)), "TOTAL"),
        _ => (lib.between(a, day_start(t, hour, 0), t, t), "TODAY"),
    };
    json!({"view": "text", "big": span(secs, running && f == "session"), "sub": label, "title": title(&a.map_or("All games".into(), |a| lib.name(a))), "active": if running { json!(true) } else { Value::Null }})
}

fn paint_game(me: &Steam, lib: &Library, ctx: &Ctx) -> Value {
    let Some(app) = lib.find(&ctx.str("game")) else { return json!({"sub": if lib.found { "PICK GAME" } else { "NO STEAM" }, "image": null, "active": null}) };
    let t = now();
    let (secs, running) = lib.session(&app, t);
    let today = lib.between(Some(&app), day_start(t, me.hour(), 0), t, t);
    let art = me.art(&app, if ctx.size().0 >= ctx.size().1 * 2 { "wide" } else { "tall" });
    json!({"image": art, "title": if ctx.key["title"].as_str().is_some_and(|x| !x.is_empty()) || !art.is_null() { Value::Null } else { json!(lib.name(&app)) },
           "active": if running { json!(true) } else { Value::Null }, "sub": if running { json!(span(secs, true)) } else if today >= 60 { json!(span(today, false)) } else { Value::Null }})
}

fn launch(lib: &Library, app: &str) -> anyhow::Result<()> {
    if lib.running().is_some_and(|s| s.app == app) {
        bail!("{} is already running", lib.name(app));
    }
    open_on_computer(&format!("steam://rungameid/{app}"))
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let me = Arc::new(Steam { api: api.clone(), lib: watch::channel(Arc::default()).0, users: watch::channel(0).0, shown: Mutex::default() });
    api.task(me.clone().follow());
    api.route("art", |q: HashMap<String, String>| async move {
        let get = |k: &str| q.get(k).cloned().unwrap_or_default();
        let file = find_art(&get("app"), &get("kind")).ok_or_else(|| anyhow!("no picture"))?;
        Ok(RouteResponse { status: 200, content_type: "image/jpeg".into(), body: tokio::fs::read(file).await?, cache: Some("private, max-age=86400".into()) })
    });
    let live = |a: Action, paint: fn(&Steam, &Library, &Ctx) -> Value| {
        let (me, m2) = (me.clone(), me.clone());
        a.on_mount(move |ctx| me.clone().live(ctx, paint)).on_suggest(move |field, _| {
            if field != "game" { return vec![]; }
            let l = m2.lib.borrow().clone();
            let mut list: Vec<(&String, &String)> = l.names.iter().filter(|(_, n)| !is_tool(n)).collect();
            list.sort_by_key(|(id, _)| std::cmp::Reverse(l.totals.get(*id).map_or(0, |t| t.1)));
            list.into_iter().map(|(_, n)| json!(n)).collect()
        })
    };
    let options = |l: &[(&str, &str)]| Value::Array(l.iter().map(|(v, n)| json!({"value": v, "label": n})).collect());
    let (m1, m2, m3) = (me.clone(), me.clone(), me.clone());
    vec![
        live(Action::new("dashboard", "Game Dashboard").icon("i:gamepad").size(3, 2)
            .desc("The game you're playing (or played last) with this session, today, the last 7 days and the total. Best at 3×2; smaller sizes show less.")
            .fields(json!([{"key": "game", "label": "Game", "type": "text", "suggest": true, "placeholder": "The one being played"},
                {"key": "on_press", "label": "When pressed", "type": "select", "default": "none", "options": options(&[("none", "Nothing"), ("launch", "Start the game")])}]))
            .on_press(move |ctx| { let me = m1.clone(); async move {
                if ctx.str("on_press") != "launch" { return Ok(()); }
                let lib = me.lib.borrow().clone();
                launch(&lib, &game_of(&lib, &ctx).ok_or_else(|| anyhow!("No game to start"))?)
            } }), paint_dashboard),
        live(Action::new("time", "Playtime").icon("i:clock").desc("Time played, as a number: this session, today, the last 7 days or in total. Press for the next one. Lights up while playing.")
            .fields(json!([
                {"key": "show", "label": "Show", "type": "select", "default": "today", "options": options(&[("session", "This session (or the last one)"), ("today", "Today"), ("week", "Last 7 days"), ("total", "Total")])},
                {"key": "of", "label": "Of", "type": "select", "default": "current", "options": options(&[("current", "The game being played, or the last one"), ("all", "All games together"), ("one", "One game")]), "help": "All games together has today and the last 7 days."},
                {"key": "game", "label": "Game", "type": "text", "suggest": true, "only": {"of": ["one"]}}]))
            .on_press(move |ctx| { let me = m2.clone(); async move {
                if ctx.quiet { return Ok(()); }
                let now = figure(&me, &ctx);
                let list: Vec<&str> = FIGURES.iter().map(|f| f.0).filter(|f| ctx.str("of") != "all" || matches!(*f, "today" | "week")).collect();
                let i = list.iter().position(|f| *f == now).map_or(0, |i| (i + 1) % list.len());
                me.shown.lock().insert(ctx.key_id.clone(), list[i].into());
                let lib = me.lib.borrow().clone();
                ctx.set(paint_time(&me, &lib, &ctx));
                Ok(())
            } }), paint_time),
        live(Action::new("game", "Steam Game").icon("i:gamepad").desc("Starts a game. Shows its cover, the session while it runs, and how long you played today.")
            .fields(json!([{"key": "game", "label": "Game", "type": "text", "suggest": true, "placeholder": "Pick from the list"}]))
            .on_press(move |ctx| { let me = m3.clone(); async move {
                let lib = me.lib.borrow().clone();
                launch(&lib, &lib.find(&ctx.str("game")).ok_or_else(|| anyhow!("Pick a game in the key's settings"))?)
            } }), paint_game),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: &str) -> i64 {
        Local.from_local_datetime(&NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").unwrap()).earliest().unwrap().timestamp()
    }

    #[test]
    fn reads_valve_files() {
        let v = parse_vdf("\"AppState\"\n{\n\t\"appid\"\t\t\"42\"\n\t\"name\"\t\t\"A \\\"B\\\"\"\n\t\"Sub\"\n\t{\n\t\t\"x\" \"1\"\n\t}\n\t\"z\" \"2\"\n}");
        assert_eq!(v, json!({"AppState": {"appid": "42", "name": "A \"B\"", "Sub": {"x": "1"}, "z": "2"}}));
        assert_eq!(parse_vdf("\"a\" { \"b\" \"c\"")["a"]["b"], "c");
        assert_eq!(parse_vdf("} }"), json!({}));
    }

    #[test]
    fn follows_games_in_the_log() {
        let log = "[2026-03-02 23:00:00] Client version: 1\n[2026-03-02 23:30:00] AppID 42 adding PID 10 as a tracked process \"/x -- y\"\n[2026-03-02 23:30:02] AppID 42 adding PID 11 as a tracked process\n\
            [2026-03-03 00:10:00] AppID 42 no longer tracking PID 11, exit code -1\n[2026-03-03 00:30:00] AppID 42 no longer tracking PID 10, exit code 0\n\
            [2026-03-03 00:33:00] AppID 42 adding PID 12 as a tracked process\n[2026-03-03 00:43:00] Remove 42 from running list\n[2026-03-03 01:00:00] Client version: 2\n[2026-03-03 02:00:00] AppID 7 adding PID 13 as a tracked process\n";
        let now = at("2026-03-03 02:10:00");
        let s = sessions(log, now, |pid, _| pid == 13);
        assert_eq!(s.iter().map(|s| (s.app.as_str(), s.end - s.start, s.running)).collect::<Vec<_>>(), vec![("42", 3600, false), ("42", 600, false), ("7", 600, true)]);
        let mut lib = Library { found: true, sessions: s, ..Default::default() };
        lib.totals.insert("42".into(), (100, at("2026-03-03 00:30:00")));
        assert_eq!(lib.session("42", now), (4200, false)); // restarted after three minutes: the same session
        assert_eq!((lib.current().as_deref(), lib.running().is_some()), (Some("7"), true));
        // half of the first one was before midnight
        assert_eq!(lib.between(Some("42"), day_start(now, 0, 0), now, now), 1800 + 600);
        assert_eq!(lib.between(Some("42"), day_start(now, 5, 0), now, now), 4200); // a day that starts at 5
        assert_eq!(lib.between(None, day_start(now, 0, 0), now + 60, now + 60), 2400 + 660);
        assert_eq!(lib.total("42", now), 6000 + 600); // Steam hadn't counted the second one yet
        // Steam was killed, and the game with it
        assert!(sessions(log, now, |_, _| false).iter().all(|s| !s.running));
    }

    #[test]
    fn remembers_sessions() {
        let one = |app: &str, start, end, running| Session { app: app.into(), start, end, running };
        // the log starts at 500; game 2 was cut off at its first line, but was seen running until 900
        let mut all = vec![one("1", 500, 600, false), one("2", 700, 700, false), one("3", 950, 1000, true)];
        add_kept(&mut all, &[one("9", 10, 20, false), one("1", 100, 200, false), one("1", 500, 590, false), one("2", 700, 900, false), one("3", 950, 990, false)], 50);
        assert_eq!(all, vec![one("1", 100, 200, false), one("1", 500, 600, false), one("2", 700, 900, false), one("3", 950, 1000, true)]);
    }

    #[test]
    fn writes_times() {
        assert_eq!((span(1513, true), span(1513, false), span(5100, true), span(8_403_420, false), span(720_000, false)), ("25:13".into(), "25m".into(), "1h 25m".into(), "2,334h".into(), "200h".into()));
    }
}
