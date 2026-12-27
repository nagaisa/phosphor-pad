//! News & RSS: headlines from RSS and Atom feeds on a key, and alerts for new ones (all of them, or
//! only those with certain words). Press the key to see them all and open one.
//!
//! Feeds are fetched from this computer, at most as often as the keys ask; keys reading the same
//! feed share one download.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::open_on_computer;
use phosphor_sdk::alerts::{self, Alert, Button};
use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub link: String,
    pub source: String,
    pub at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct Feed {
    items: Vec<Item>,
    fetched: Option<Instant>,
    error: String,
    /// Item ids seen so far (to tell what's new); None until the first read.
    seen: Option<HashSet<String>>,
}

struct News {
    api: Arc<PluginApi>,
    feeds: Mutex<HashMap<String, Feed>>,
    changed: watch::Sender<u64>,
    /// Feeds being fetched right now.
    busy: Mutex<HashSet<String>>,
}

/// Text of an element, without tags or entities, on one line.
fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&nbsp;", " ");
    // numeric entities (&#8217; &#x2019;)
    let re = regex::Regex::new(r"&#(x?)([0-9a-fA-F]+);").unwrap();
    let out = re.replace_all(&out, |c: &regex::Captures| {
        let n = if &c[1] == "x" { u32::from_str_radix(&c[2], 16).ok() } else { c[2].parse().ok() };
        n.and_then(char::from_u32).map(String::from).unwrap_or_default()
    });
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn date(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    DateTime::parse_from_rfc2822(s).or_else(|_| DateTime::parse_from_rfc3339(s)).ok().map(|d| d.with_timezone(&Utc))
        // "Tue, 10 Jun 2025 04:00:00 EST" style zones chrono doesn't know
        .or_else(|| DateTime::parse_from_rfc2822(&regex::Regex::new(r"\s[A-Z]{3,4}$").unwrap().replace(s, " +0000")).ok().map(|d| d.with_timezone(&Utc)))
}

/// RSS 2.0, RSS 1.0 (RDF) and Atom.
pub fn parse(xml: &str) -> Result<(String, Vec<Item>)> {
    let doc = roxmltree::Document::parse_with_options(xml, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() })
        .map_err(|e| anyhow!("Not a feed ({e})"))?;
    let root = doc.root_element();
    let name = |n: &roxmltree::Node| n.tag_name().name().to_ascii_lowercase();
    let child_text = |n: &roxmltree::Node, want: &str| -> String {
        n.children().filter(|c| c.is_element() && name(c) == want).map(|c| c.descendants().filter(|d| d.is_text()).map(|d| d.text().unwrap_or("")).collect::<String>()).next().unwrap_or_default()
    };
    let feed_title = {
        let chan = root.descendants().find(|n| n.is_element() && (name(n) == "channel" || name(n) == "feed"));
        let t = chan.map(|c| child_text(&c, "title")).unwrap_or_default();
        clean(if t.is_empty() { "" } else { &t })
    };
    let mut items = vec![];
    for n in root.descendants().filter(|n| n.is_element() && (name(n) == "item" || name(n) == "entry")) {
        let title = clean(&child_text(&n, "title"));
        // Atom: <link rel="alternate" href>; RSS: <link>text</link>
        let link = n.children().filter(|c| c.is_element() && name(c) == "link")
            .find_map(|c| match c.attribute("href") {
                Some(h) if matches!(c.attribute("rel"), None | Some("alternate")) => Some(h.to_string()),
                Some(_) => None,
                None => c.text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
            })
            .or_else(|| Some(child_text(&n, "guid")).filter(|g| g.starts_with("http")))
            .unwrap_or_default();
        let at = ["pubdate", "published", "updated", "date"].iter().find_map(|k| date(&child_text(&n, k)));
        let mut id = child_text(&n, "guid");
        if id.trim().is_empty() { id = child_text(&n, "id"); }
        if id.trim().is_empty() { id = if link.is_empty() { title.clone() } else { link.clone() }; }
        if title.is_empty() && link.is_empty() { continue; }
        items.push(Item { id: id.trim().to_string(), title: if title.is_empty() { link.clone() } else { title }, link, source: feed_title.clone(), at });
    }
    if items.is_empty() && !matches!(name(&root).as_str(), "rss" | "feed" | "rdf") {
        bail!("Not a feed (no RSS or Atom inside)");
    }
    Ok((feed_title, items))
}

/// "5m", "3h", "2d"
fn ago(at: Option<DateTime<Utc>>) -> String {
    let Some(at) = at else { return String::new() };
    let s = (Utc::now() - at).num_seconds().max(0);
    if s < 3600 { format!("{}m", (s / 60).max(1)) } else if s < 86400 { format!("{}h", s / 3600) } else { format!("{}d", s / 86400) }
}

fn urls(s: &str) -> Vec<String> {
    s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| if l.contains("://") { l.to_string() } else { format!("https://{l}") }).collect()
}

fn words(s: &str) -> Vec<String> {
    s.split([',', '\n']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect()
}

fn wanted(i: &Item, only: &[String], hide: &[String]) -> bool {
    let t = i.title.to_lowercase();
    (only.is_empty() || only.iter().any(|w| t.contains(w))) && !hide.iter().any(|w| t.contains(w))
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

impl News {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Download one feed (unless it was read within `every`). Returns the items that are new since last time.
    async fn fetch(&self, url: &str, every: Duration) -> Vec<Item> {
        {
            let f = self.feeds.lock();
            if f.get(url).and_then(|f| f.fetched).is_some_and(|t| t.elapsed() < every) { return vec![]; }
        }
        if !self.busy.lock().insert(url.to_string()) { return vec![]; }
        let r: Result<(String, Vec<Item>)> = async {
            let resp = self.api.http().get(url).header("Accept", "application/rss+xml, application/atom+xml, application/xml, text/xml;q=0.9, */*;q=0.5")
                .timeout(Duration::from_secs(20)).send().await.map_err(|e| anyhow!("Can't reach the feed ({})", e.without_url()))?;
            if !resp.status().is_success() { bail!("The feed answered {}", resp.status()); }
            let body = resp.bytes().await?;
            if body.len() > 8 * 1024 * 1024 { bail!("The feed is too big"); }
            parse(&String::from_utf8_lossy(&body))
        }.await;
        self.busy.lock().remove(url);
        let mut feeds = self.feeds.lock();
        let f = feeds.entry(url.to_string()).or_default();
        f.fetched = Some(Instant::now());
        let mut fresh = vec![];
        match r {
            Ok((_, items)) => {
                f.error.clear();
                match &mut f.seen {
                    None => f.seen = Some(items.iter().map(|i| i.id.clone()).collect()), // the first read: nothing is "new"
                    Some(seen) => {
                        for i in &items {
                            if seen.insert(i.id.clone()) { fresh.push(i.clone()); }
                        }
                        if seen.len() > 5000 { *seen = items.iter().map(|i| i.id.clone()).collect(); }
                    }
                }
                f.items = items;
            }
            Err(e) => f.error = format!("{e:#}"),
        }
        drop(feeds);
        self.emit();
        fresh
    }

    /// A key's headlines: all its feeds together, newest first, filtered.
    fn items(&self, s: &Value) -> (Vec<Item>, Vec<String>) {
        let feeds = self.feeds.lock();
        let (only, hide) = (words(s["only"].as_str().unwrap_or("")), words(s["hide"].as_str().unwrap_or("")));
        let mut all = vec![];
        let mut errors = vec![];
        for u in urls(s["feeds"].as_str().unwrap_or("")) {
            if let Some(f) = feeds.get(&u) {
                all.extend(f.items.iter().filter(|i| wanted(i, &only, &hide)).cloned());
                if !f.error.is_empty() { errors.push(f.error.clone()); }
            }
        }
        // newest first; undated ones keep the feed's own order
        all.sort_by_key(|i| std::cmp::Reverse(i.at));
        let mut ids = HashSet::new();
        all.retain(|i| ids.insert(i.id.clone()));
        (all, errors)
    }

    fn every(s: &Value) -> Duration {
        Duration::from_secs(60 * s["every"].as_str().and_then(|m| m.parse::<u64>().ok()).unwrap_or(15).max(1))
    }

    /// Fetches every feed the keys use, when due, and raises alerts for new headlines.
    async fn run(self: Arc<Self>) {
        loop {
            let keys = self.api.keys_using("headlines");
            for (_, k) in &keys {
                let s = &k["settings"];
                let every = Self::every(s);
                for u in urls(s["feeds"].as_str().unwrap_or("")) {
                    let fresh = self.fetch(&u, every).await;
                    if fresh.is_empty() { continue; }
                    let Some(style) = alerts::style(s["alert"].as_str()) else { continue };
                    let (only, hide) = (words(s["only"].as_str().unwrap_or("")), words(s["hide"].as_str().unwrap_or("")));
                    // at most three at once (a feed coming back after a while can have dozens)
                    for i in fresh.iter().filter(|i| wanted(i, &only, &hide)).take(3) {
                        let id = format!("news:{}", i.id);
                        let buttons = if i.link.is_empty() { vec![] } else { vec![Button::new("Read", "core.open-url", json!({"url": i.link, "where": "computer"}))] };
                        alerts::raise(&self.api, Alert { id: &id, title: &i.title, detail: &i.source, value: "NEWS", level: "done", style, buttons, ..Default::default() });
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(if keys.is_empty() { 60 } else { 20 })).await;
        }
    }

    fn paint(&self, ctx: &Ctx) -> Value {
        let s = &ctx.settings;
        let list = urls(s["feeds"].as_str().unwrap_or(""));
        if list.is_empty() {
            return json!({"view": null, "sub": "ADD A FEED", "dim": true});
        }
        let (items, errors) = self.items(s);
        let loading = { let f = self.feeds.lock(); list.iter().all(|u| f.get(u).is_none_or(|f| f.fetched.is_none())) };
        let head = s["name"].as_str().filter(|n| !n.trim().is_empty()).map(|n| n.to_uppercase())
            .or_else(|| items.first().map(|i| i.source.to_uppercase()).filter(|x| !x.is_empty() && list.len() == 1))
            .unwrap_or_else(|| "NEWS".into());
        if items.is_empty() {
            let why = if loading { "LOADING…" } else if !errors.is_empty() { "CAN'T READ FEED" } else { "NOTHING YET" };
            return json!({"view": "list", "head": head, "title": why, "rows": [], "state": if errors.is_empty() { "idle" } else { "error" }, "dim": null});
        }
        let rows: Vec<Value> = items.iter().take(12).map(|i| json!({"label": i.title, "value": ago(i.at)})).collect();
        json!({"view": "list", "head": head, "title": null, "rows": rows, "state": "idle", "dim": null,
               "foot": if errors.is_empty() { Value::Null } else { json!("! A FEED FAILED") }})
    }

    /// The chooser shown on the deck: every headline; picking one opens it.
    fn chooser(&self, ctx: &Ctx) -> Value {
        let (items, errors) = self.items(&ctx.settings);
        let device = ctx.str("open") == "device";
        let options: Vec<Value> = items.iter().take(40).map(|i| {
            let note = [i.source.clone(), ago(i.at)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            if device { json!({"label": i.title, "note": note, "href": i.link}) } else { json!({"label": i.title, "note": note, "value": i.link}) }
        }).collect();
        let name = ctx.str("name");
        json!({"t": "pick", "title": if name.trim().is_empty() { "Headlines".to_string() } else { name },
               "help": if options.is_empty() { errors.first().cloned().unwrap_or_else(|| "Nothing yet.".into()) } else if device { "Opens here.".into() } else { "Opens on the host computer.".into() },
               "options": options, "route": "/p/news/open"})
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let n = Arc::new(News { api: api.clone(), feeds: Mutex::default(), changed: tx, busy: Mutex::default() });
    api.task(n.clone().run());
    api.route("open", |q: HashMap<String, String>| async move {
        let url = q.get("value").cloned().unwrap_or_default();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return reply(&json!({"ok": false, "message": "This headline has no link"}));
        }
        open_on_computer(&url)?;
        reply(&json!({"ok": true}))
    });
    let styles = alerts::options(&[("off", "No alerts")]);
    let (n1, n3, n4) = (n.clone(), n.clone(), n.clone());
    vec![
        Action::new("headlines", "Headlines").icon("i:list").size(2, 2)
            .desc("The newest headlines from your feeds, with how long ago. Press to see them all and open one.")
            .fields(json!([
                {"key": "feeds", "label": "Feeds", "type": "textarea", "default": "", "placeholder": "One feed address per line",
                 "help": "Any RSS or Atom feed: most news sites and blogs have one. YouTube: https://www.youtube.com/feeds/videos.xml?channel_id=… · Reddit: https://www.reddit.com/r/…/.rss"},
                {"key": "name", "label": "Name on the key", "type": "text", "default": "", "placeholder": "The feed's own name"},
                {"key": "only", "label": "Only headlines with", "type": "text", "default": "", "placeholder": "words, separated by commas",
                 "help": "Leave empty for everything."},
                {"key": "hide", "label": "Hide headlines with", "type": "text", "default": "", "placeholder": "words, separated by commas"},
                {"key": "every", "label": "Check every", "type": "select", "default": "15",
                 "options": [{"value": "5", "label": "5 minutes"}, {"value": "15", "label": "15 minutes"}, {"value": "30", "label": "30 minutes"}, {"value": "60", "label": "Hour"}, {"value": "180", "label": "3 hours"}]},
                {"key": "alert", "label": "New headlines", "type": "select", "default": "off", "options": styles},
                {"key": "open", "label": "Open headlines on", "type": "select", "default": "computer",
                 "options": [{"value": "computer", "label": "The host computer"}, {"value": "device", "label": "The deck device"}]},
            ]))
            .on_press(move |ctx| {
                let n = n1.clone();
                async move {
                    if urls(&ctx.str("feeds")).is_empty() { bail!("Add a feed to this key first"); }
                    if let Some(c) = &ctx.client { c.send(&n.chooser(&ctx)); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let n = n3.clone();
                async move {
                    // read now if it hasn't been yet (a key just added)
                    let n2 = n.clone();
                    let s = ctx.settings.clone();
                    tokio::spawn(async move { for u in urls(s["feeds"].as_str().unwrap_or("")) { n2.fetch(&u, News::every(&s)).await; } });
                    let mut rx = n.changed.subscribe();
                    loop {
                        ctx.set(n.paint(&ctx));
                        // "5m ago" moves on by itself
                        tokio::select! {
                            r = rx.changed() => if r.is_err() { return Ok(()) },
                            _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                        }
                    }
                }
            }),
        Action::new("latest", "Latest Headline").icon("i:megaphone").size(3, 1)
            .desc("The single newest headline, rolling along. Press to open it.")
            .fields(json!([
                {"key": "feeds", "label": "Feeds", "type": "textarea", "default": "", "placeholder": "One feed address per line"},
                {"key": "only", "label": "Only headlines with", "type": "text", "default": "", "placeholder": "words, separated by commas"},
                {"key": "hide", "label": "Hide headlines with", "type": "text", "default": "", "placeholder": "words, separated by commas"},
                {"key": "every", "label": "Check every", "type": "select", "default": "15",
                 "options": [{"value": "5", "label": "5 minutes"}, {"value": "15", "label": "15 minutes"}, {"value": "30", "label": "30 minutes"}, {"value": "60", "label": "Hour"}]},
                {"key": "open", "label": "Open it on", "type": "select", "default": "computer",
                 "options": [{"value": "computer", "label": "The host computer"}, {"value": "device", "label": "The deck device"}]},
            ]))
            .on_press(move |ctx| {
                let n = n4.clone();
                async move {
                    let (items, _) = n.items(&ctx.settings);
                    let i = items.first().ok_or_else(|| anyhow!("No headline yet"))?;
                    if i.link.is_empty() { bail!("This headline has no link"); }
                    if ctx.str("open") == "device" { ctx.open_on_device(&i.link); } else { open_on_computer(&i.link)?; }
                    Ok(())
                }
            })
            .on_mount({
                let n = n.clone();
                move |ctx| {
                    let n = n.clone();
                    async move {
                        let s = ctx.settings.clone();
                        let n2 = n.clone();
                        // this key's feeds are fetched by its own loop (the background one only reads Headlines keys)
                        let feeder = tokio::spawn(async move {
                            loop {
                                for u in urls(s["feeds"].as_str().unwrap_or("")) { n2.fetch(&u, News::every(&s)).await; }
                                tokio::time::sleep(Duration::from_secs(30)).await;
                            }
                        });
                        struct Stop(tokio::task::JoinHandle<()>);
                        impl Drop for Stop { fn drop(&mut self) { self.0.abort(); } }
                        let _stop = Stop(feeder);
                        let mut rx = n.changed.subscribe();
                        loop {
                            let (items, errors) = n.items(&ctx.settings);
                            ctx.set(match items.first() {
                                Some(i) => {
                                    let sub = [i.source.to_uppercase(), ago(i.at)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                                    json!({"view": "text", "big": i.title, "sub": sub, "dim": null})
                                }
                                None if urls(&ctx.str("feeds")).is_empty() => json!({"view": null, "sub": "ADD A FEED", "dim": true}),
                                None => json!({"view": "text", "big": "…", "sub": if errors.is_empty() { "LOADING" } else { "CAN'T READ FEED" }, "dim": true}),
                            });
                            tokio::select! {
                                r = rx.changed() => if r.is_err() { return Ok(()) },
                                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                            }
                        }
                    }
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rss_and_atom() {
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Daily &amp; Co</title>
            <item><title><![CDATA[Big <b>news</b> &#8217;today&#8217;]]></title><link>https://ex.org/a</link><guid>a1</guid><pubDate>Fri, 18 Dec 2026 10:00:00 GMT</pubDate></item>
            <item><title>Second</title><link>https://ex.org/b</link><pubDate>Thu, 17 Dec 2026 10:00:00 EST</pubDate></item></channel></rss>"#;
        let (t, items) = parse(rss).unwrap();
        assert_eq!(t, "Daily & Co");
        assert_eq!(items[0].title, "Big news \u{2019}today\u{2019}");
        assert_eq!(items[0].id, "a1");
        assert!(items[0].at.is_some() && items[1].at.is_some());
        assert_eq!(items[1].id, "https://ex.org/b");
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title>
            <entry><title>Post</title><link rel="replies" href="https://ex.org/c#comments"/><link href="https://ex.org/c"/><id>tag:c</id><updated>2026-12-18T10:00:00Z</updated></entry></feed>"#;
        let (t, items) = parse(atom).unwrap();
        assert_eq!((t.as_str(), items[0].link.as_str(), items[0].id.as_str()), ("Blog", "https://ex.org/c", "tag:c"));
        assert!(parse("<html><body>hi</body></html>").is_err());
    }
    #[test]
    fn filters() {
        let i = Item { title: "Rust 2.0 released".into(), ..Default::default() };
        assert!(wanted(&i, &words("rust, linux"), &[]));
        assert!(!wanted(&i, &words("linux"), &[]));
        assert!(!wanted(&i, &[], &words("released")));
    }
}
