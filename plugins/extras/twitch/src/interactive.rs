//! Twitch, interactive: channel points (rewards set up on the deck, redemptions and their queue),
//! polls, predictions and hype trains on your own channel.
//!
//! Twitch only lets an app change the rewards it made itself, so a Channel Reward key makes its reward
//! (and keeps it matching the key); redemptions of any reward still show up as events and alerts.
//! Viewers' side of these (voting in someone else's poll) isn't in Twitch's public API.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use super::{armed, count, flash, now, opt, reply, Event, Tw};
use phosphor_sdk::alerts::Button;
use phosphor_sdk::{Action, Ctx, PluginApi};

/// What's going on with the interactive parts of your channel.
#[derive(Default)]
pub(super) struct Live {
    /// The poll running now, or the last one: id, title, status (active, completed, terminated,
    /// archived), choices [{id, title, votes}], ends (unix seconds).
    pub poll: Value,
    /// The prediction: id, title, status (active, locked, resolved, canceled), outcomes [{id, title,
    /// users, points}], locks (unix seconds), winner (outcome id).
    pub prediction: Value,
    /// The hype train: active, level, total, progress, goal, expires (unix seconds), golden, top, cooldown.
    pub hype: Value,
    /// Rewards Phosphor made (the ones it may change): id, title, cost, is_paused, is_enabled.
    pub rewards: Vec<Value>,
    /// Redemptions waiting to be marked done, by reward id, oldest first: id, user, input, at.
    pub queue: HashMap<String, Vec<Value>>,
    /// Why a part doesn't work on this channel (e.g. polls need Affiliate), by part.
    pub errors: HashMap<&'static str, String>,
    /// When this was last asked of Twitch (unix seconds).
    pub loaded: i64,
}

/// The extra permissions these need. A sign-in from before them is asked to sign in again.
pub(super) const SCOPES: [&str; 4] = ["channel:manage:redemptions", "channel:manage:polls", "channel:manage:predictions", "channel:read:hype_train"];

/// EventSub topics for these: (type, version).
pub(super) const TOPICS: [(&str, &str); 12] = [
    ("channel.channel_points_custom_reward_redemption.add", "1"), ("channel.channel_points_custom_reward_redemption.update", "1"),
    ("channel.poll.begin", "1"), ("channel.poll.progress", "1"), ("channel.poll.end", "1"),
    ("channel.prediction.begin", "1"), ("channel.prediction.progress", "1"), ("channel.prediction.lock", "1"), ("channel.prediction.end", "1"),
    ("channel.hype_train.begin", "2"), ("channel.hype_train.progress", "2"), ("channel.hype_train.end", "2"),
];

fn secs(t: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(t.as_str()?).ok().map(|d| d.timestamp())
}

/// "1:05" (minutes:seconds) left until a time.
fn left(until: i64) -> String {
    let s = (until - now()).max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

fn lines(text: &str) -> Vec<String> {
    text.lines().flat_map(|l| l.split('|')).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// A poll from EventSub or Helix, in one shape.
fn poll_of(p: &Value, status: Option<&str>) -> Value {
    let choices: Vec<Value> = p["choices"].as_array().into_iter().flatten()
        .map(|c| json!({"id": c["id"], "title": c["title"], "votes": c["votes"].as_i64().unwrap_or(0)})).collect();
    let ends = secs(&p["ends_at"]).or_else(|| Some(secs(&p["started_at"])? + p["duration"].as_i64()?));
    json!({"id": p["id"], "title": p["title"], "status": status.map(String::from).unwrap_or_else(|| p["status"].as_str().unwrap_or("active").to_lowercase()),
           "choices": choices, "ends": ends})
}

fn prediction_of(p: &Value, status: Option<&str>) -> Value {
    let outcomes: Vec<Value> = p["outcomes"].as_array().into_iter().flatten()
        .map(|o| json!({"id": o["id"], "title": o["title"], "users": o["users"].as_i64().unwrap_or(0), "points": o["channel_points"].as_i64().unwrap_or(0)})).collect();
    let locks = secs(&p["locks_at"]).or_else(|| Some(secs(&p["created_at"])? + p["prediction_window"].as_i64()?));
    json!({"id": p["id"], "title": p["title"], "status": status.map(String::from).unwrap_or_else(|| p["status"].as_str().unwrap_or("active").to_lowercase()),
           "outcomes": outcomes, "locks": locks, "winner": p["winning_outcome_id"]})
}

/// A hype train (EventSub version 1 or 2, or Helix's status) in one shape.
fn hype_of(h: &Value, active: bool) -> Value {
    let top = h["top_contributions"].as_array().and_then(|t| t.iter().max_by_key(|c| c["total"].as_i64().unwrap_or(0)))
        .map(|c| c["user_name"].as_str().unwrap_or("").to_string());
    json!({"active": active, "level": h["level"].as_i64().unwrap_or(1), "total": h["total"].as_i64().unwrap_or(0),
           "progress": h["progress"].as_i64().unwrap_or(0), "goal": h["goal"].as_i64().unwrap_or(0),
           "expires": secs(&h["expires_at"]), "cooldown": secs(&h["cooldown_ends_at"]),
           "golden": h["type"] == "golden_kappa" || h["is_golden_kappa_train"] == true, "top": top})
}

impl Tw {
    /// Whether the sign-in allows these (a sign-in from before them doesn't).
    pub(super) fn has_live_scopes(&self) -> bool {
        let have = self.api.storage.get("scopes");
        let Some(have) = have.as_array() else { return true }; // not known yet: assume so until checked
        SCOPES.iter().all(|s| have.iter().any(|h| h == s))
    }

    /// The permissions a sign-in from before they were stored has, asked of Twitch once.
    pub(super) async fn check_scopes(&self) {
        if !self.api.storage.get("scopes").is_null() {
            return;
        }
        let Some(tok) = self.api.storage.get("access_token").as_str().map(String::from) else { return };
        let Ok(r) = self.api.http().get(format!("{}/oauth2/validate", super::id_url())).header("Authorization", format!("OAuth {tok}")).send().await else { return };
        if let Ok(v) = r.json::<Value>().await
            && v["scopes"].is_array() {
                self.api.storage.set("scopes", v["scopes"].clone());
                self.api.storage.flush();
                self.emit();
            }
    }

    /// What's running now, asked of Twitch (at sign-in and now and then; events keep it current between).
    pub(super) async fn load_live(&self) {
        let Ok(me) = self.me() else { return };
        let b = || ("broadcaster_id", me.id.clone());
        let mut errors = HashMap::new();
        let poll = match self.helix(reqwest::Method::GET, "/polls", &[b(), ("first", "1".into())], None).await {
            Ok(v) => v["data"].get(0).map(|p| poll_of(p, None)),
            Err(e) => { errors.insert("poll", format!("{e:#}")); None }
        };
        let prediction = match self.helix(reqwest::Method::GET, "/predictions", &[b(), ("first", "1".into())], None).await {
            Ok(v) => v["data"].get(0).map(|p| prediction_of(p, None)),
            Err(e) => { errors.insert("prediction", format!("{e:#}")); None }
        };
        let hype = self.helix(reqwest::Method::GET, "/hypetrain/status", &[b()], None).await.ok()
            .and_then(|v| v["data"].get(0).cloned())
            .map(|d| if d["current"].is_object() { hype_of(&d["current"], true) } else { json!({"active": false}) });
        let rewards = match self.helix(reqwest::Method::GET, "/channel_points/custom_rewards", &[b(), ("only_manageable_rewards", "true".into())], None).await {
            Ok(v) => Some(v["data"].as_array().cloned().unwrap_or_default()),
            Err(e) => { errors.insert("reward", format!("{e:#}")); None }
        };
        let mut queue = HashMap::new();
        for r in rewards.iter().flatten() {
            let id = r["id"].as_str().unwrap_or("").to_string();
            if r["should_redemptions_skip_request_queue"] == true || id.is_empty() {
                continue;
            }
            if let Ok(v) = self.helix(reqwest::Method::GET, "/channel_points/custom_rewards/redemptions",
                &[b(), ("reward_id", id.clone()), ("status", "UNFULFILLED".into()), ("sort", "OLDEST".into()), ("first", "50".into())], None).await {
                queue.insert(id, v["data"].as_array().into_iter().flatten().map(redemption_of).collect());
            }
        }
        {
            let mut l = self.live.lock();
            if let Some(p) = poll { l.poll = p; }
            if let Some(p) = prediction { l.prediction = p; }
            if let Some(h) = hype { l.hype = h; }
            if let Some(r) = rewards { l.rewards = r; l.queue = queue; }
            l.errors = errors;
            l.loaded = now();
        }
        self.emit();
    }

    /// An EventSub notification for one of these. Returns an event to list and alert on:
    /// what happened, who, and the amount its alert minimum is compared with.
    pub(super) fn on_live_event(&self, kind: &str, e: &Value) -> Option<Event> {
        let mut l = self.live.lock();
        match kind {
            "channel.channel_points_custom_reward_redemption.add" => {
                let reward = &e["reward"];
                let rid = reward["id"].as_str().unwrap_or("").to_string();
                let cost = reward["cost"].as_i64().unwrap_or(0);
                let input = e["user_input"].as_str().unwrap_or("").trim().to_string();
                let mut buttons = vec![];
                let mine = l.rewards.iter().any(|r| r["id"] == rid.as_str());
                if mine && e["status"] == "unfulfilled" {
                    l.queue.entry(rid.clone()).or_default().push(redemption_of(e));
                    let s = |what: &str| json!({"reward": rid, "redemption": e["id"], "do": what});
                    buttons = vec![Button::new("Done", "twitch.queue", s("fulfill")), Button::new("Refund", "twitch.queue", s("refund"))];
                }
                let detail = format!("redeemed {} ({} points){}", reward["title"].as_str().unwrap_or("a reward"), count(cost),
                    if input.is_empty() { String::new() } else { format!(": {input}") });
                Some(Event::new("redeem", e["user_name"].as_str().unwrap_or("Someone").to_string(), e["user_login"].as_str().map(String::from), detail, cost, buttons))
            }
            "channel.channel_points_custom_reward_redemption.update" => {
                let rid = e["reward"]["id"].as_str().unwrap_or("");
                if let Some(q) = l.queue.get_mut(rid) {
                    q.retain(|r| r["id"] != e["id"]);
                }
                None
            }
            "channel.poll.begin" | "channel.poll.progress" => {
                l.poll = poll_of(e, Some("active"));
                None
            }
            "channel.poll.end" => {
                let status = e["status"].as_str().unwrap_or("completed").to_lowercase();
                l.poll = poll_of(e, Some(&status));
                if status == "archived" {
                    return None;
                }
                let total: i64 = l.poll["choices"].as_array().into_iter().flatten().map(|c| c["votes"].as_i64().unwrap_or(0)).sum();
                if total == 0 {
                    return Some(Event::new("poll", "Poll ended".into(), None, format!("“{}”: nobody voted", e["title"].as_str().unwrap_or("")), 0, vec![]));
                }
                // the first of the most voted
                let best = l.poll["choices"].as_array().and_then(|c| c.iter().fold(None::<&Value>, |b, x| match b {
                    Some(b) if b["votes"].as_i64().unwrap_or(0) >= x["votes"].as_i64().unwrap_or(0) => Some(b),
                    _ => Some(x),
                }).cloned())?;
                let pct = if total > 0 { best["votes"].as_i64().unwrap_or(0) * 100 / total } else { 0 };
                Some(Event::new("poll", best["title"].as_str().unwrap_or("").to_string(), None,
                      format!("won the poll “{}” with {pct}% of {} votes", e["title"].as_str().unwrap_or(""), count(total)), total.max(1), vec![]))
            }
            "channel.prediction.begin" | "channel.prediction.progress" => {
                l.prediction = prediction_of(e, Some("active"));
                None
            }
            "channel.prediction.lock" => {
                l.prediction = prediction_of(e, Some("locked"));
                None
            }
            "channel.prediction.end" => {
                let status = e["status"].as_str().unwrap_or("resolved").to_lowercase();
                l.prediction = prediction_of(e, Some(&status));
                let title = e["title"].as_str().unwrap_or("").to_string();
                if status == "canceled" {
                    return Some(Event::new("prediction", "Prediction canceled".into(), None, format!("“{title}”: everyone got their points back"), 1, vec![]));
                }
                let win = l.prediction["outcomes"].as_array().and_then(|o| o.iter().find(|o| o["id"] == l.prediction["winner"]).cloned())?;
                let points: i64 = l.prediction["outcomes"].as_array().into_iter().flatten().map(|o| o["points"].as_i64().unwrap_or(0)).sum();
                Some(Event::new("prediction", win["title"].as_str().unwrap_or("").to_string(), None,
                      format!("won “{title}”: {} people share {} points", count(win["users"].as_i64().unwrap_or(0)), count(points)), points.max(1), vec![]))
            }
            "channel.hype_train.begin" | "channel.hype_train.progress" => {
                let before = if l.hype["active"] == true { l.hype["level"].as_i64() } else { None };
                l.hype = hype_of(e, true);
                let level = l.hype["level"].as_i64().unwrap_or(1);
                let golden = if l.hype["golden"] == true { "Golden Kappa train" } else { "Hype train" };
                match before {
                    None => Some(Event::new("hype", format!("{golden}!"), None, format!("level {level} · {} left", left(l.hype["expires"].as_i64().unwrap_or(0))), level, vec![])),
                    Some(b) if level > b => Some(Event::new("hype", format!("{golden} level {level}"), None, "keep it going".into(), level, vec![])),
                    _ => None,
                }
            }
            "channel.hype_train.end" => {
                let level = e["level"].as_i64().unwrap_or(1);
                l.hype = json!({"active": false, "level": level, "total": e["total"], "cooldown": secs(&e["cooldown_ends_at"]), "ended": now()});
                Some(Event::new("hype", "Hype train ended".into(), None, format!("at level {level}"), level, vec![]))
            }
            _ => None,
        }
    }

    /// The rewards Phosphor may change, asked of Twitch.
    async fn load_rewards(&self) -> Result<Vec<Value>> {
        let me = self.me()?;
        let v = self.helix(reqwest::Method::GET, "/channel_points/custom_rewards", &[("broadcaster_id", me.id), ("only_manageable_rewards", "true".into())], None).await?;
        let list = v["data"].as_array().cloned().unwrap_or_default();
        self.live.lock().rewards = list.clone();
        Ok(list)
    }

    /// Makes the key's reward on Twitch, or changes it to match the key. Returns its id.
    async fn sync_reward(&self, ctx: &Ctx) -> Result<String> {
        let me = self.me()?;
        let title = ctx.str("title").trim().to_string();
        if title.is_empty() {
            bail!("Give this reward a name");
        }
        let mut body = json!({
            "title": title, "cost": ctx.f64("cost", 500.0).max(1.0) as i64, "prompt": ctx.str("prompt").trim(),
            "is_user_input_required": ctx.bool("input", false),
            "should_redemptions_skip_request_queue": ctx.bool("skip_queue", false),
            "is_global_cooldown_enabled": ctx.f64("cooldown", 0.0) > 0.0, "global_cooldown_seconds": ctx.f64("cooldown", 0.0).max(0.0) as i64,
            "is_max_per_stream_enabled": ctx.f64("per_stream", 0.0) > 0.0, "max_per_stream": ctx.f64("per_stream", 0.0).max(0.0) as i64,
            "is_max_per_user_per_stream_enabled": ctx.f64("per_user", 0.0) > 0.0, "max_per_user_per_stream": ctx.f64("per_user", 0.0).max(0.0) as i64,
        });
        let color = ctx.str("color");
        if color.starts_with('#') && color.len() == 7 {
            body["background_color"] = json!(color.to_uppercase());
        }
        let rewards = self.load_rewards().await?;
        let mut map = self.api.storage.get("reward_keys");
        if !map.is_object() {
            map = json!({});
        }
        let known = map[&ctx.key_id].as_str().and_then(|id| rewards.iter().find(|r| r["id"] == id)).cloned()
            .or_else(|| rewards.iter().find(|r| r["title"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(&title))).cloned());
        let b = ("broadcaster_id", me.id.clone());
        let id = match known {
            Some(r) => {
                let id = r["id"].as_str().unwrap_or("").to_string();
                // only what differs, so a change on Twitch's side (paused) isn't undone
                let mut patch = json!({});
                for (k, v) in body.as_object().into_iter().flatten() {
                    if &r[k] != v && !(k == "global_cooldown_seconds" && r["global_cooldown_setting"]["global_cooldown_seconds"] == *v)
                        && !(k == "max_per_stream" && r["max_per_stream_setting"]["max_per_stream"] == *v)
                        && !(k == "max_per_user_per_stream" && r["max_per_user_per_stream_setting"]["max_per_user_per_stream"] == *v)
                        && !(k == "is_global_cooldown_enabled" && r["global_cooldown_setting"]["is_enabled"] == *v)
                        && !(k == "is_max_per_stream_enabled" && r["max_per_stream_setting"]["is_enabled"] == *v)
                        && !(k == "is_max_per_user_per_stream_enabled" && r["max_per_user_per_stream_setting"]["is_enabled"] == *v) {
                        patch[k] = v.clone();
                    }
                }
                if patch.as_object().is_some_and(|o| !o.is_empty()) {
                    self.helix(reqwest::Method::PATCH, "/channel_points/custom_rewards", &[b.clone(), ("id", id.clone())], Some(patch)).await?;
                }
                id
            }
            None => {
                let v = self.helix(reqwest::Method::POST, "/channel_points/custom_rewards", std::slice::from_ref(&b), Some(body)).await.map_err(|e| {
                    let m = format!("{e:#}");
                    if m.to_lowercase().contains("duplicate") {
                        anyhow!("There's already a reward called “{title}”, made on Twitch's site. Twitch only lets Phosphor change rewards it made itself: give this key another name, or delete that reward on Twitch")
                    } else { e }
                })?;
                tracing::info!("twitch: made the channel reward {title}");
                v["data"][0]["id"].as_str().unwrap_or("").to_string()
            }
        };
        map[&ctx.key_id] = json!(id);
        self.api.storage.set("reward_keys", map);
        self.api.storage.flush();
        self.load_rewards().await.ok();
        self.emit();
        Ok(id)
    }

    /// Marks a waiting redemption done, or refunds it.
    async fn settle(&self, reward: &str, redemption: &str, fulfill: bool) -> Result<()> {
        let me = self.me()?;
        self.helix(reqwest::Method::PATCH, "/channel_points/custom_rewards/redemptions",
            &[("broadcaster_id", me.id), ("reward_id", reward.into()), ("id", redemption.into())],
            Some(json!({"status": if fulfill { "FULFILLED" } else { "CANCELED" }}))).await?;
        if let Some(q) = self.live.lock().queue.get_mut(reward) {
            q.retain(|r| r["id"] != redemption);
        }
        self.emit();
        Ok(())
    }

    /// A reward chosen on a key: by id, or by its name.
    fn reward_named(&self, which: &str) -> Option<Value> {
        let l = self.live.lock();
        l.rewards.iter().find(|r| r["id"] == which || r["title"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(which.trim()))).cloned()
    }

    /// Ends the prediction with a winner ("cancel" refunds everyone).
    pub(super) async fn resolve(&self, id: &str, outcome: &str) -> Result<String> {
        let me = self.me()?;
        let body = if outcome == "cancel" {
            json!({"broadcaster_id": me.id, "id": id, "status": "CANCELED"})
        } else {
            json!({"broadcaster_id": me.id, "id": id, "status": "RESOLVED", "winning_outcome_id": outcome})
        };
        let v = self.helix(reqwest::Method::PATCH, "/predictions", &[], Some(body)).await?;
        if let Some(p) = v["data"].get(0) {
            self.live.lock().prediction = prediction_of(p, None);
            self.emit();
        }
        Ok(if outcome == "cancel" { "Prediction canceled: points refunded".into() } else { "Prediction resolved".into() })
    }

    /// Repaints a key from the live state: every second while something's counting down, otherwise
    /// when anything changes.
    async fn follow_live(&self, ctx: &Ctx, paint: impl Fn(&Tw, &Ctx) -> (Value, bool)) -> Result<()> {
        let mut rx = self.changed.subscribe();
        let mut was_note = true; // the key may still say SIGN IN from before
        loop {
            let (patch, ticking) = if self.me.lock().is_none() {
                was_note = true;
                (json!({"view": "text", "big": "TWITCH", "sub": "SIGN IN", "active": null, "alert": null}), false)
            } else if !self.has_live_scopes() {
                was_note = true;
                (json!({"view": "text", "big": "TWITCH", "sub": "SIGN IN AGAIN", "active": null, "alert": null}), false)
            } else {
                let (mut p, t) = paint(self, ctx);
                if std::mem::take(&mut was_note) && p.get("sub").is_none() {
                    p["sub"] = Value::Null;
                }
                (p, t)
            };
            ctx.set(patch);
            let wait = if ticking { 1 } else { 30 };
            tokio::select! {
                r = rx.changed() => if r.is_err() { return Ok(()) },
                _ = async { tokio::time::sleep(Duration::from_secs(wait)).await; if !ticking { ctx.rest().await; } } => {}
            }
        }
    }
}

fn redemption_of(r: &Value) -> Value {
    json!({"id": r["id"], "user": r["user_name"], "input": r["user_input"], "at": r["redeemed_at"]})
}

/// A poll or prediction as rows for the list view.
fn rows(items: &Value, value: &str, sub: impl Fn(&Value) -> String, winner: Option<&Value>) -> Vec<Value> {
    let list = items.as_array().cloned().unwrap_or_default();
    let total: i64 = list.iter().map(|c| c[value].as_i64().unwrap_or(0)).sum();
    let best = list.iter().map(|c| c[value].as_i64().unwrap_or(0)).max().unwrap_or(0);
    list.iter().map(|c| {
        let n = c[value].as_i64().unwrap_or(0);
        let pct = if total > 0 { n * 100 / total } else { 0 };
        let win = winner.map(|w| c["id"] == *w).unwrap_or(n == best && n > 0);
        json!({"label": c["title"], "value": format!("{pct}%"), "note": sub(c), "pct": pct, "win": win})
    }).collect()
}

pub(super) fn actions(tw: &Arc<Tw>, api: &Arc<PluginApi>) -> Vec<Action> {
    let c = |x: &Arc<Tw>| x.clone();
    let (p1, p2, d1, d2, h1, r1, r2, q1, q2, q3) = (c(tw), c(tw), c(tw), c(tw), c(tw), c(tw), c(tw), c(tw), c(tw), c(tw));
    let t = tw.clone();
    api.route("resolve", move |q: HashMap<String, String>| {
        let t = t.clone();
        async move {
            let id = q.get("id").cloned().unwrap_or_default();
            let outcome = q.get("value").cloned().unwrap_or_default();
            match t.resolve(&id, &outcome).await {
                Ok(m) => reply(&json!({"ok": true, "message": m})),
                Err(e) => reply(&json!({"ok": false, "message": format!("{e:#}")})),
            }
        }
    });
    let durations = |list: &[(i64, &str)]| -> Value { list.iter().map(|(v, l)| json!({"value": v.to_string(), "label": l})).collect() };
    vec![
        Action::new("poll", "Poll").icon("i:list").size(2, 2)
            .desc("Runs a poll in your chat and shows the votes as they come in, with the time left. Press twice to start it; while it runs, press twice to end it early. Shows any poll running on your channel, even one started on Twitch.")
            .fields(json!([
                {"key": "question", "label": "Question", "type": "text", "default": "", "placeholder": "Up to 60 characters"},
                {"key": "choices", "label": "Choices", "type": "textarea", "default": "", "placeholder": "One per line, 2 to 5", "help": "Up to 25 characters each."},
                {"key": "duration", "label": "Runs for", "type": "select", "default": "120",
                 "options": durations(&[(30, "30 seconds"), (60, "1 minute"), (120, "2 minutes"), (180, "3 minutes"), (300, "5 minutes"), (600, "10 minutes"), (1800, "30 minutes")])},
                {"key": "points", "label": "Extra votes for channel points", "type": "number", "default": 0, "min": 0, "help": "Points for each extra vote; 0 for one vote each."},
            ]))
            .on_press(move |ctx| {
                let t = p1.clone();
                async move {
                    let me = t.me()?;
                    let current = t.live.lock().poll.clone();
                    if current["status"] == "active" {
                        if !armed(&ctx) { return Ok(()); }
                        t.helix(reqwest::Method::PATCH, "/polls", &[], Some(json!({"broadcaster_id": me.id, "id": current["id"], "status": "TERMINATED"}))).await?;
                        flash(&ctx, "ENDED");
                        return Ok(());
                    }
                    let question = ctx.str("question").trim().to_string();
                    let choices = lines(&ctx.str("choices"));
                    if question.is_empty() || choices.len() < 2 { bail!("Give this poll a question and at least two choices"); }
                    if choices.len() > 5 { bail!("A poll can have up to five choices"); }
                    if !armed(&ctx) { return Ok(()); }
                    let points = ctx.f64("points", 0.0).max(0.0) as i64;
                    let mut body = json!({"broadcaster_id": me.id, "title": question, "duration": ctx.str("duration").parse::<i64>().unwrap_or(120),
                                          "choices": choices.iter().map(|c| json!({"title": c})).collect::<Vec<_>>()});
                    if points > 0 {
                        body["channel_points_voting_enabled"] = json!(true);
                        body["channel_points_per_vote"] = json!(points);
                    }
                    let v = t.helix(reqwest::Method::POST, "/polls", &[], Some(body)).await?;
                    if let Some(p) = v["data"].get(0) { t.live.lock().poll = poll_of(p, Some("active")); t.emit(); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = p2.clone();
                async move {
                    t.follow_live(&ctx, |t, ctx| {
                        let l = t.live.lock();
                        let p = &l.poll;
                        if !p.is_object() || p["id"].is_null() {
                            let err = l.errors.get("poll").cloned();
                            let q = ctx.str("question");
                            return (json!({"view": "list", "head": "POLL", "title": if q.is_empty() { "No poll yet".to_string() } else { q },
                                           "rows": lines(&ctx.str("choices")).iter().map(|c| json!({"label": c, "value": "", "pct": 0})).collect::<Vec<_>>(),
                                           "foot": err.unwrap_or_else(|| "PRESS TWICE TO START".into()), "state": "idle", "active": null}), false);
                        }
                        let active = p["status"] == "active";
                        let total: i64 = p["choices"].as_array().into_iter().flatten().map(|c| c["votes"].as_i64().unwrap_or(0)).sum();
                        let head = if active { format!("POLL · {}", left(p["ends"].as_i64().unwrap_or(0))) } else { "POLL · ENDED".into() };
                        (json!({"view": "list", "head": head, "title": p["title"], "state": if active { "active" } else { "done" },
                                "rows": rows(&p["choices"], "votes", |c| count(c["votes"].as_i64().unwrap_or(0)), None),
                                "foot": format!("{} VOTES{}", count(total), if active { "" } else { " · PRESS TWICE FOR A NEW ONE" }), "active": opt(active)}), active)
                    }).await
                }
            }),
        Action::new("prediction", "Prediction").icon("i:trending-up").size(2, 2)
            .desc("Runs a channel points prediction and shows the points on each outcome. Press twice to start it, press twice to lock it early, and once it's locked, press to pick the winner (or cancel and refund).")
            .fields(json!([
                {"key": "question", "label": "Question", "type": "text", "default": "", "placeholder": "Up to 45 characters"},
                {"key": "outcomes", "label": "Outcomes", "type": "textarea", "default": "", "placeholder": "One per line, 2 to 10", "help": "Up to 25 characters each."},
                {"key": "window", "label": "Open for", "type": "select", "default": "120",
                 "options": durations(&[(30, "30 seconds"), (60, "1 minute"), (120, "2 minutes"), (300, "5 minutes"), (600, "10 minutes"), (900, "15 minutes"), (1800, "30 minutes")])},
            ]))
            .on_press(move |ctx| {
                let t = d1.clone();
                async move {
                    let me = t.me()?;
                    let current = t.live.lock().prediction.clone();
                    match current["status"].as_str().unwrap_or("") {
                        "active" => {
                            if !armed(&ctx) { return Ok(()); }
                            t.helix(reqwest::Method::PATCH, "/predictions", &[], Some(json!({"broadcaster_id": me.id, "id": current["id"], "status": "LOCKED"}))).await?;
                            flash(&ctx, "LOCKED");
                            return Ok(());
                        }
                        "locked" => {
                            // pick the winner on the device that pressed it
                            let mut options: Vec<Value> = current["outcomes"].as_array().into_iter().flatten()
                                .map(|o| json!({"label": o["title"], "value": o["id"], "note": format!("{} people · {} points", count(o["users"].as_i64().unwrap_or(0)), count(o["points"].as_i64().unwrap_or(0)))})).collect();
                            options.push(json!({"label": "Cancel and refund everyone", "value": "cancel", "danger": true}));
                            let c = ctx.client.as_ref().ok_or_else(|| anyhow!("Press it on a deck to pick the winner"))?;
                            c.send(&json!({"t": "pick", "title": "Who won?", "help": current["title"], "options": options,
                                           "route": "/p/twitch/resolve", "query": {"id": current["id"]}}));
                            return Ok(());
                        }
                        _ => {}
                    }
                    let question = ctx.str("question").trim().to_string();
                    let outcomes = lines(&ctx.str("outcomes"));
                    if question.is_empty() || outcomes.len() < 2 { bail!("Give this prediction a question and at least two outcomes"); }
                    if outcomes.len() > 10 { bail!("A prediction can have up to ten outcomes"); }
                    if !armed(&ctx) { return Ok(()); }
                    let body = json!({"broadcaster_id": me.id, "title": question, "prediction_window": ctx.str("window").parse::<i64>().unwrap_or(120),
                                      "outcomes": outcomes.iter().map(|c| json!({"title": c})).collect::<Vec<_>>()});
                    let v = t.helix(reqwest::Method::POST, "/predictions", &[], Some(body)).await?;
                    if let Some(p) = v["data"].get(0) { t.live.lock().prediction = prediction_of(p, Some("active")); t.emit(); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = d2.clone();
                async move {
                    t.follow_live(&ctx, |t, ctx| {
                        let l = t.live.lock();
                        let p = &l.prediction;
                        if !p.is_object() || p["id"].is_null() {
                            let err = l.errors.get("prediction").cloned();
                            let q = ctx.str("question");
                            return (json!({"view": "list", "head": "PREDICTION", "title": if q.is_empty() { "No prediction yet".to_string() } else { q },
                                           "rows": lines(&ctx.str("outcomes")).iter().map(|c| json!({"label": c, "value": "", "pct": 0})).collect::<Vec<_>>(),
                                           "foot": err.unwrap_or_else(|| "PRESS TWICE TO START".into()), "state": "idle", "active": null, "alert": null}), false);
                        }
                        let status = p["status"].as_str().unwrap_or("");
                        let points: i64 = p["outcomes"].as_array().into_iter().flatten().map(|o| o["points"].as_i64().unwrap_or(0)).sum();
                        let (head, foot) = match status {
                            "active" => (format!("PREDICTION · {}", left(p["locks"].as_i64().unwrap_or(0))), format!("{} POINTS", count(points))),
                            "locked" => ("PREDICTION · LOCKED".into(), "PRESS TO PICK THE WINNER".into()),
                            "canceled" => ("PREDICTION · CANCELED".into(), "REFUNDED · PRESS TWICE FOR A NEW ONE".into()),
                            _ => ("PREDICTION · DONE".into(), format!("{} POINTS · PRESS TWICE FOR A NEW ONE", count(points))),
                        };
                        let winner = if status == "resolved" { Some(&p["winner"]) } else { None };
                        (json!({"view": "list", "head": head, "title": p["title"], "state": if status == "active" { "active" } else if status == "locked" { "locked" } else { "done" },
                                "rows": rows(&p["outcomes"], "points", |o| format!("{} · {}", count(o["points"].as_i64().unwrap_or(0)), count(o["users"].as_i64().unwrap_or(0))), winner),
                                "foot": foot, "active": opt(status == "active"), "alert": opt(status == "locked")}), status == "active" || status == "locked")
                    }).await
                }
            }),
        Action::new("hype", "Hype Train").icon("i:zap")
            .desc("Your hype train: its level, how close the next level is and the time left. Lit while one is running, gold for a Golden Kappa train.")
            .on_mount(move |ctx| {
                let t = h1.clone();
                async move {
                    t.follow_live(&ctx, |t, _ctx| {
                        let h = t.live.lock().hype.clone();
                        if h["active"] == true {
                            let pct = if h["goal"].as_i64().unwrap_or(0) > 0 { h["progress"].as_i64().unwrap_or(0) * 100 / h["goal"].as_i64().unwrap_or(1) } else { 0 };
                            let left_s = left(h["expires"].as_i64().unwrap_or(0));
                            return (json!({"view": "meter", "big": format!("LV {}", h["level"].as_i64().unwrap_or(1)), "sub": format!("{left_s} · {pct}%"),
                                           "value": pct.min(100), "active": true, "led": if h["golden"] == true { "amber" } else { "accent" }, "dim": null}), true);
                        }
                        let cool = h["cooldown"].as_i64().filter(|c| *c > now());
                        let sub = match (cool, h["level"].as_i64()) {
                            (Some(c), _) => format!("AGAIN IN {}", left(c)),
                            (None, Some(l)) if h["ended"].is_i64() => format!("LAST: LEVEL {l}"),
                            _ => "NONE RUNNING".into(),
                        };
                        (json!({"view": "meter", "big": "HYPE", "sub": sub, "value": 0, "active": null, "led": null, "dim": true}), cool.is_some_and(|c| c - now() < 120))
                    }).await
                }
            }),
        Action::new("reward", "Channel Reward").icon("i:gift")
            .desc("A channel points reward of your own, set up right here: Phosphor makes it on Twitch and keeps it matching this key. Press to pause it or turn it off. Shows the cost and how many are waiting. (Deleting the key leaves the reward on Twitch.)")
            .fields(json!([
                {"key": "title", "label": "Reward", "type": "text", "default": "", "placeholder": "e.g. Hydrate!"},
                {"key": "cost", "label": "Cost (points)", "type": "number", "default": 500, "min": 1},
                {"key": "prompt", "label": "Description", "type": "text", "default": ""},
                {"key": "input", "label": "Viewers type a message with it", "type": "toggle", "default": false},
                {"key": "skip_queue", "label": "Mark it done right away (no queue)", "type": "toggle", "default": false},
                {"key": "cooldown", "label": "Cooldown (seconds)", "type": "number", "default": 0, "min": 0},
                {"key": "per_stream", "label": "Most per stream", "type": "number", "default": 0, "min": 0, "help": "0 for no limit."},
                {"key": "per_user", "label": "Most per viewer per stream", "type": "number", "default": 0, "min": 0},
                {"key": "color", "label": "Colour", "type": "color", "default": ""},
                {"key": "press", "label": "Pressing it", "type": "select", "default": "pause",
                 "options": [{"value": "pause", "label": "Pauses / unpauses it (still shown, can't be redeemed)"}, {"value": "enable", "label": "Turns it off / on (hidden while off)"}]},
            ]))
            .on_press(move |ctx| {
                let t = r1.clone();
                async move {
                    let me = t.me()?;
                    let id = t.sync_reward(&ctx).await?;
                    let r = t.reward_named(&id).ok_or_else(|| anyhow!("Twitch didn't list the reward"))?;
                    let patch = if ctx.str("press") == "enable" { json!({"is_enabled": r["is_enabled"] != true}) } else { json!({"is_paused": r["is_paused"] != true}) };
                    t.helix(reqwest::Method::PATCH, "/channel_points/custom_rewards", &[("broadcaster_id", me.id), ("id", id)], Some(patch)).await?;
                    t.load_rewards().await.ok();
                    t.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = r2.clone();
                async move {
                    // make it, or bring it in line with the key, as soon as signed in; say so on the key if Twitch refuses
                    let (t3, c3) = (t.clone(), ctx.clone());
                    let problem = Arc::new(parking_lot::Mutex::new(None::<String>));
                    let p3 = problem.clone();
                    let syncing = tokio::spawn(async move {
                        let mut signed = t3.signed_in.subscribe();
                        loop {
                            if t3.me.lock().is_some() && t3.has_live_scopes() {
                                if let Err(e) = t3.sync_reward(&c3).await {
                                    tracing::warn!("twitch: reward key: {e:#}");
                                    c3.toast(&format!("{e:#}"), "error");
                                    *p3.lock() = Some(format!("{e:#}"));
                                    t3.emit();
                                }
                                return;
                            }
                            if signed.changed().await.is_err() { return; }
                        }
                    });
                    struct Stop(tokio::task::JoinHandle<()>);
                    impl Drop for Stop { fn drop(&mut self) { self.0.abort(); } }
                    let _stop = Stop(syncing);
                    t.follow_live(&ctx, |t, ctx| {
                        let map = t.api.storage.get("reward_keys");
                        let id = map[&ctx.key_id].as_str().unwrap_or("").to_string();
                        if problem.lock().is_some() {
                            return (json!({"view": "text", "big": "!", "sub": "CAN'T MAKE IT", "alert": true, "dim": null, "active": null}), false);
                        }
                        let Some(r) = t.reward_named(&id) else {
                            return (json!({"view": "text", "big": count(ctx.f64("cost", 500.0) as i64), "sub": "NOT ON TWITCH YET", "dim": true, "active": null}), false);
                        };
                        let waiting = t.live.lock().queue.get(&id).map(|q| q.len()).unwrap_or(0);
                        let sub = if r["is_enabled"] != true { "OFF".to_string() } else if r["is_paused"] == true { "PAUSED".into() }
                            else if waiting > 0 { format!("{waiting} WAITING") } else { "ON".into() };
                        (json!({"view": "text", "big": count(r["cost"].as_i64().unwrap_or(0)), "sub": sub,
                                "active": opt(r["is_enabled"] == true && r["is_paused"] != true), "dim": opt(r["is_enabled"] != true), "alert": null,
                                "badge": if waiting > 0 { json!(waiting.to_string()) } else { Value::Null }}), false)
                    }).await
                }
            })
            .background(), // starting it checks the reward with Twitch: once, not every time its layout opens
        Action::new("queue", "Reward Queue").icon("i:inbox")
            .desc("Redemptions of one of your Phosphor-made rewards waiting to be done: how many, and who's next. Press to mark the oldest done, or to refund it.")
            .fields(json!([
                {"key": "reward", "label": "Reward", "type": "text", "default": "", "suggest": true, "help": "One made by a Channel Reward key."},
                {"key": "do", "label": "Pressing it", "type": "select", "default": "fulfill",
                 "options": [{"value": "fulfill", "label": "Marks the oldest done"}, {"value": "refund", "label": "Refunds the oldest"}]},
            ]))
            .on_suggest(move |f, _| if f == "reward" { q3.live.lock().rewards.iter().map(|r| r["title"].clone()).collect() } else { vec![] })
            .on_press(move |ctx| {
                let t = q1.clone();
                async move {
                    let fulfill = ctx.str("do") != "refund";
                    let which = ctx.str("reward");
                    let r = t.reward_named(&which).ok_or_else(|| anyhow!("Pick a reward Phosphor made (with a Channel Reward key)"))?;
                    let rid = r["id"].as_str().unwrap_or("").to_string();
                    // a button on a redemption's alert names the redemption; the key takes the oldest
                    let redemption = match ctx.str("redemption") {
                        s if !s.is_empty() => s,
                        _ => t.live.lock().queue.get(&rid).and_then(|q| q.first()).and_then(|r| r["id"].as_str().map(String::from))
                            .ok_or_else(|| anyhow!("Nothing waiting"))?,
                    };
                    t.settle(&rid, &redemption, fulfill).await?;
                    if !ctx.key_id.is_empty() { flash(&ctx, if fulfill { "DONE" } else { "REFUNDED" }); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = q2.clone();
                async move {
                    t.follow_live(&ctx, |t, ctx| {
                        let Some(r) = t.reward_named(&ctx.str("reward")) else {
                            return (json!({"view": "text", "big": "–", "sub": "PICK A REWARD", "dim": true, "active": null}), false);
                        };
                        let l = t.live.lock();
                        let q = l.queue.get(r["id"].as_str().unwrap_or("")).cloned().unwrap_or_default();
                        let next = q.first().map(|n| {
                            let input = n["input"].as_str().unwrap_or("").trim();
                            if input.is_empty() { n["user"].as_str().unwrap_or("").to_uppercase() } else { format!("{}: {input}", n["user"].as_str().unwrap_or("")) }
                        });
                        (json!({"view": "text", "big": q.len().to_string(), "sub": next.unwrap_or_else(|| "ALL DONE".into()), "active": opt(!q.is_empty()), "dim": opt(q.is_empty())}), false)
                    }).await
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polls_and_predictions_read_the_same_from_events_and_the_api() {
        let ev = json!({"id": "p1", "title": "Best?", "choices": [{"id": "a", "title": "Cats", "votes": 3}, {"id": "b", "title": "Dogs", "votes": 1}],
                        "started_at": "2026-12-19T10:00:00Z", "ends_at": "2026-12-19T10:02:00Z"});
        let api = json!({"id": "p1", "title": "Best?", "status": "ACTIVE", "duration": 120, "started_at": "2026-12-19T10:00:00Z",
                         "choices": [{"id": "a", "title": "Cats", "votes": 3}, {"id": "b", "title": "Dogs", "votes": 1}]});
        assert_eq!(poll_of(&ev, Some("active")), poll_of(&api, None));
        let r = rows(&poll_of(&ev, Some("active"))["choices"], "votes", |_| String::new(), None);
        assert_eq!(r[0]["pct"], 75);
        assert_eq!(r[0]["win"], true);
        let pr = prediction_of(&json!({"id": "x", "title": "Win?", "status": "LOCKED", "outcomes": [{"id": "1", "title": "Yes", "users": 2, "channel_points": 900}]}), None);
        assert_eq!(pr["status"], "locked");
        assert_eq!(pr["outcomes"][0]["points"], 900);
    }

    #[test]
    fn choices_come_one_per_line() {
        assert_eq!(lines("  Cats \n\nDogs\nBirds | Fish"), vec!["Cats", "Dogs", "Birds", "Fish"]);
    }
}
