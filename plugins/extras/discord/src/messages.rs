//! Discord messages as alerts, by an allowlist: direct messages, messages that mention you, and every
//! message in the servers you tick. Anything else is ignored.
//!
//! With Vesktop, messages are picked out inside the app (through its debug port), so ones that aren't
//! on the list never leave it. The Discord app sends the notifications it shows, and we pick from those.
//! Messages are never saved or logged; the last few alerts stay in memory for Recent Alerts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use regex::{Captures, Regex};
use serde_json::{json, Value};

use super::{Discord, Link};
use phosphor_sdk::alerts::{self, Alert};

const KINDS: [&str; 3] = ["dm", "mention", "server"];
/// How long alerts that leave the deck usable stay up after the last message.
const SHOWN: Duration = Duration::from_secs(20);

/// For each kind its style ("off" or a look), sound ({url, name}) and repeat; and one volume.
pub fn rules(settings: &Value) -> Value {
    let saved = &settings["message_alerts"];
    let mut out = json!({"volume": saved["volume"].as_f64().unwrap_or(80.0)});
    for k in KINDS {
        let mut r = json!({"style": "off", "sound": null, "repeat": false});
        for (f, v) in saved[k].as_object().into_iter().flatten() {
            r[f] = v.clone();
        }
        out[k] = r;
    }
    out
}

/// What to look for: null when every kind is off (or only servers are on, with none ticked).
pub fn wanted(settings: &Value) -> Value {
    let rules = rules(settings);
    let on = |k: &str| alerts::style(rules[k]["style"].as_str()).is_some();
    let servers: Vec<&str> = settings["servers"].as_array().into_iter().flatten().filter_map(|s| s["value"].as_str()).filter(|_| on("server")).collect();
    if !on("dm") && !on("mention") && servers.is_empty() {
        return Value::Null;
    }
    json!({"dm": on("dm"), "mention": on("mention"), "servers": servers, "quiet": settings["quiet_dnd"] != false})
}

/// A message, from either app.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Msg {
    pub channel: String,
    pub channel_name: String,
    /// Empty for a direct message
    pub server: String,
    pub server_name: String,
    pub group: bool,
    pub author: String,
    pub image: String,
    pub text: String,
    pub mentions_me: bool,
}

/// Which alert a message gets, if any. A mention beats its server's own alert.
pub fn kind(m: &Msg, want: &Value) -> Option<&'static str> {
    if m.server.is_empty() {
        return (want["dm"] == true || (m.mentions_me && want["mention"] == true)).then_some(if want["dm"] == true { "dm" } else { "mention" });
    }
    if m.mentions_me && want["mention"] == true {
        return Some("mention");
    }
    want["servers"].as_array()?.iter().any(|s| *s == json!(m.server)).then_some("server")
}

/// A message's text as people read it: names for mentions, emoji by name, spoilers hidden.
pub fn readable(raw: &Value) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(@!?|@&|#|a?:\w+:)(\d+)>").unwrap());
    static SPOILER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\|\|.+?\|\|").unwrap());
    let text = raw["content"].as_str().unwrap_or("");
    let text = SPOILER.replace_all(text, "[spoiler]");
    let text = TAG.replace_all(&text, |c: &Captures| match &c[1] {
        "@" | "@!" => format!("@{}", raw["mentions"].as_array().into_iter().flatten().find(|u| u["id"] == json!(&c[2])).map_or("someone".into(), name)),
        "@&" => "@role".into(),
        "#" => "#channel".into(),
        emoji => format!(":{}", emoji.trim_start_matches('a').trim_start_matches(':')),
    });
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        let some = |k: &str| raw[k].as_array().is_some_and(|a| !a.is_empty());
        return if some("attachments") { "sent a file" } else if some("sticker_items") { "sent a sticker" } else { "" }.into();
    }
    if text.chars().count() > 200 { text.chars().take(199).chain(['…']).collect() } else { text }
}

fn name(user: &Value) -> String {
    ["global_name", "globalName", "username"].iter().find_map(|k| user[*k].as_str().filter(|s| !s.is_empty())).unwrap_or("Someone").to_string()
}

/// A message as Discord writes it. Who it's from, and where, come separately.
fn read(raw: &Value, me: &str) -> Msg {
    let a = &raw["author"];
    let image = match (a["id"].as_str(), a["avatar"].as_str()) {
        (Some(id), Some(hash)) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=256"),
        _ => String::new(),
    };
    // the Discord app may give the people mentioned as ids
    let mentions_me = !me.is_empty() && raw["mentions"].as_array().into_iter().flatten().any(|u| u["id"] == me || *u == json!(me));
    Msg { author: name(a), image, text: readable(raw), mentions_me, ..Default::default() }
}

/// The alert's second line.
pub fn detail(m: &Msg, kind: &str, show_text: bool) -> String {
    let place = if !m.server.is_empty() {
        [Some(format!("#{}", m.channel_name)).filter(|c| c.len() > 1), Some(m.server_name.clone()).filter(|s| !s.is_empty())].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    } else if m.group && !m.channel_name.is_empty() {
        m.channel_name.clone()
    } else if m.group {
        "a group chat".into()
    } else {
        String::new()
    };
    if show_text && !m.text.is_empty() {
        return if place.is_empty() { m.text.clone() } else { format!("{} ({place})", m.text) };
    }
    match (kind, place.is_empty()) {
        ("mention", true) => "mentioned you".into(),
        ("mention", false) => format!("mentioned you in {place}"),
        (_, true) => "sent you a message".into(),
        (_, false) => format!("wrote in {place}"),
    }
}

/// Alerts up now: how many messages each stands for, and when its last one came.
static UP: LazyLock<Mutex<HashMap<String, (u32, Instant)>>> = LazyLock::new(Default::default);

/// The last of Vesktop's messages we have (they're numbered by time), so it can let go of them.
static RECEIVED: AtomicI64 = AtomicI64::new(0);
pub(super) fn received() -> i64 {
    RECEIVED.load(Ordering::Relaxed)
}

impl Discord {
    /// Puts a message on the decks, if it's on the list. More from the same place update its alert
    /// (without its sound again) while that's still up.
    pub(super) fn message(&self, m: Msg) {
        let s = self.api.settings();
        let Some(kind) = kind(&m, &wanted(&s)) else { return };
        let rules = rules(&s);
        let r = &rules[kind];
        let Some(style) = alerts::style(r["style"].as_str()) else { return };
        let sound = r["sound"]["url"].as_str().unwrap_or("");
        let repeat = !sound.is_empty() && r["repeat"] == true;
        let volume = phosphor_sdk::num(&rules["volume"]).unwrap_or(80.0).clamp(0.0, 100.0) as u8;
        let id = format!("discord:{kind}:{}", m.channel);
        let api = self.api.clone();
        let now = Instant::now();
        let n = {
            let mut up = UP.lock();
            up.retain(|id, _| alerts::raised(&api, id)); // dismissed ones start over
            let e = up.entry(id.clone()).or_insert((0, now));
            *e = (e.0 + 1, now);
            e.0
        };
        let value = if n > 1 { format!("{n} new") } else { String::new() };
        alerts::raise(&api, Alert { id: &id, title: &m.author, detail: &detail(&m, kind, s["message_text"] == true), value: &value, level: "done", style,
                                    image: &m.image, sound, volume, repeat, buttons: vec![] });
        if alerts::rank(style) < 3 && !repeat {
            tokio::spawn(async move {
                tokio::time::sleep(SHOWN).await;
                let last = UP.lock().get(&id).is_some_and(|e| e.1 == now); // nothing newer in it
                if last {
                    alerts::clear(&api, &id);
                }
            });
        }
    }

    // ───────────── Vesktop ─────────────

    /// What Vesktop's page handed over: messages that came in, and the servers when asked for.
    pub(super) fn from_vesktop(&self, r: &Value, me: &str) {
        if let Some(e) = r["error2"].as_str() {
            tracing::debug!("Discord messages: {e}");
        }
        if let Some(list) = r["servers"].as_array() {
            *self.servers.lock() = Some((Instant::now(), list.clone()));
        }
        for v in r["msgs"].as_array().into_iter().flatten() {
            let seq = v["seq"].as_i64().unwrap_or(0);
            if RECEIVED.fetch_max(seq, Ordering::Relaxed) >= seq {
                continue; // had it already
            }
            let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
            self.message(Msg { channel: s("channel"), channel_name: s("name"), server: s("guild"), server_name: s("guildName"), group: v["group"] == true, ..read(&v["message"], me) });
        }
    }

    // ───────────── the Discord app ─────────────

    /// A notification Discord showed. It has no server or channel name: look those up.
    pub(super) async fn from_discord(self: Arc<Self>, d: Value) {
        let me = self.st.lock().me.clone();
        if d["message"]["author"]["id"] == me.as_str() {
            return;
        }
        let channel = d["channel_id"].as_str().unwrap_or("").to_string();
        let mut m = Msg { channel: channel.clone(), ..read(&d["message"], &me) };
        match self.cmd("GET_CHANNEL", json!({"channel_id": channel})).await {
            Ok(c) => {
                m.channel_name = c["name"].as_str().unwrap_or("").into();
                m.server = c["guild_id"].as_str().unwrap_or("").into();
                m.group = c["type"] == 3;
            }
            // a server's notifications are titled "Sam (#general, Text Channels)", a direct message's "Sam"
            Err(_) if !d["title"].as_str().unwrap_or("(#").contains("(#") => {}
            // which server isn't known, so only a mention can count
            Err(_) => m.server = "?".into(),
        }
        if !m.server.is_empty() && m.server != "?" {
            m.server_name = self.server_list().await.iter().find(|s| s["value"] == m.server.as_str()).and_then(|s| s["label"].as_str()).unwrap_or("").into();
        }
        self.message(m);
    }

    /// The servers you're in, as {value, label}. Vesktop's come with its state.
    async fn server_list(&self) -> Vec<Value> {
        let known = self.servers.lock().clone();
        if self.st.lock().vesktop || known.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(60)) {
            return known.map(|k| k.1).unwrap_or_default();
        }
        match self.cmd("GET_GUILDS", json!({})).await {
            Ok(v) => {
                let list: Vec<Value> = v["guilds"].as_array().into_iter().flatten().map(|g| json!({"value": g["id"], "label": g["name"]})).collect();
                *self.servers.lock() = Some((Instant::now(), list.clone()));
                list
            }
            Err(_) => known.map(|k| k.1).unwrap_or_default(),
        }
    }

    /// For the settings page: the servers to choose from, or what's in the way.
    pub(super) async fn servers_json(&self) -> Value {
        let (link, vesktop, live) = { let st = self.st.lock(); (st.link.clone(), st.vesktop, st.vesktop_live) };
        let note = match link {
            Link::Ready if vesktop && !live => "Vesktop is running, but not with its live status port open, so no message alerts can come through. Close it fully and start it with --remote-debugging-port=9223 (the number set above).",
            Link::Ready if !vesktop && !wanted(&self.api.settings()).is_null() && !self.may_read() => "Discord hasn't let Phosphor see notifications yet. Press Save, then click Authorize in the Discord window.",
            Link::Ready => "",
            Link::Authorizing => "Click Authorize in the Discord window, then open this page again.",
            _ => "Start Vesktop or the Discord app (set up above) to see your servers here.",
        };
        let options = if link == Link::Ready { self.server_list().await } else { vec![] };
        json!({"options": options, "note": note})
    }

    /// Did the saved sign-in include reading notifications? (Older ones didn't.)
    pub(super) fn may_read(&self) -> bool {
        self.api.storage.get("scope").as_str().is_some_and(|s| s.split(' ').any(|x| x == super::NOTIFY_SCOPE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(dm: &str, mention: &str, server: &str) -> Value {
        json!({"message_alerts": {"dm": {"style": dm}, "mention": {"style": mention}, "server": {"style": server}}, "servers": [{"value": "10", "label": "Friends"}]})
    }

    #[test]
    fn only_what_is_on_the_list() {
        assert!(wanted(&json!({})).is_null());
        assert!(wanted(&settings("off", "off", "off")).is_null());
        assert!(wanted(&json!({"message_alerts": {"server": {"style": "card"}}})).is_null()); // no servers ticked
        let msg = |server: &str, me: bool| Msg { server: server.into(), mentions_me: me, ..Default::default() };
        let all = wanted(&settings("card", "full", "banner"));
        assert_eq!(kind(&msg("", false), &all), Some("dm"));
        assert_eq!(kind(&msg("10", false), &all), Some("server"));
        assert_eq!(kind(&msg("10", true), &all), Some("mention"));
        assert_eq!(kind(&msg("99", true), &all), Some("mention"));
        assert_eq!(kind(&msg("99", false), &all), None);
        let servers = wanted(&settings("off", "off", "banner"));
        assert_eq!(kind(&msg("", false), &servers), None);
        assert_eq!(kind(&msg("", true), &servers), None);
        assert_eq!(kind(&msg("99", true), &servers), None);
        assert_eq!(kind(&msg("10", true), &servers), Some("server"));
        let mentions = wanted(&settings("off", "card", "off"));
        assert_eq!(kind(&msg("10", false), &mentions), None);
        assert_eq!(kind(&msg("", true), &mentions), Some("mention"));
    }

    #[test]
    fn text_reads_well() {
        let m = json!({"content": "hey <@5>  <:wave:123> <a:party:9> see <#7>\n||the twist||", "mentions": [{"id": "5", "username": "sam_1", "global_name": "Sam"}]});
        assert_eq!(readable(&m), "hey @Sam :wave: :party: see #channel [spoiler]");
        assert_eq!(readable(&json!({"content": "", "attachments": [{}]})), "sent a file");
        assert_eq!(readable(&json!({"content": "é".repeat(300)})).chars().count(), 200);
        let r = read(&json!({"content": "hi", "author": {"id": "1", "username": "kim", "avatar": "abc"}, "mentions": ["5"]}), "5");
        assert!(r.mentions_me && r.author == "kim" && r.image.contains("/avatars/1/abc.png"));
        assert!(!read(&json!({"mentions": []}), "").mentions_me);
    }

    #[test]
    fn details_hide_the_text_unless_asked() {
        let m = Msg { channel_name: "general".into(), server: "10".into(), server_name: "Friends".into(), text: "secret".into(), ..Default::default() };
        assert_eq!(detail(&m, "mention", false), "mentioned you in #general · Friends");
        assert_eq!(detail(&m, "server", true), "secret (#general · Friends)");
        assert_eq!(detail(&Msg { text: "secret".into(), ..Default::default() }, "dm", false), "sent you a message");
    }
}
