//! Stream Starter: going live (and ending) in one press, step by step, with the progress on the key.
//!
//! Start Stream: checks OBS is connected, sets the title and category, switches to the opening scene,
//! counts down on the key, starts streaming (and recording), waits until Twitch says you're live, then
//! places a marker, says something in chat and posts to Discord. End Stream: says goodbye, starts a
//! raid, waits, and stops streaming. Every step is optional; a press during the countdown or the wait
//! stops it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::{Action, Ctx, PluginApi};

mod streams;

/// What each key is doing: running (and its cancel flag), or the last result to show.
#[derive(Default)]
struct Runs {
    cancel: HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
}

static RUNS: std::sync::LazyLock<Mutex<Runs>> = std::sync::LazyLock::new(Default::default);
/// Press once to arm, again within a few seconds to go.
static ARMED: std::sync::LazyLock<Mutex<HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);

fn armed(ctx: &Ctx, what: &str) -> bool {
    let mut a = ARMED.lock();
    if a.get(&ctx.key_id).is_some_and(|t| t.elapsed() < Duration::from_secs(4)) {
        a.remove(&ctx.key_id);
        return true;
    }
    a.insert(ctx.key_id.clone(), std::time::Instant::now());
    let c = ctx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        if !RUNS.lock().cancel.contains_key(&c.key_id) {
            c.set(json!({"sub": null, "alert": null}));
        }
    });
    ctx.set(json!({"sub": format!("PRESS AGAIN TO {what}"), "alert": true}));
    false
}

/// Fills in {title}, {category} and {link} in a message.
fn fill(text: &str) -> String {
    let (title, category) = streams::info();
    let login = streams::login();
    text.replace("{title}", &title).replace("{category}", &category)
        .replace("{link}", &if login.is_empty() { String::new() } else { format!("https://twitch.tv/{login}") })
}

fn step(ctx: &Ctx, words: &str) {
    ctx.set(json!({"sub": words, "alert": null}));
    tracing::info!("stream starter: {}", words.to_lowercase());
}

/// Waits a second at a time, showing the count; false if the key was pressed to stop.
async fn count_down(ctx: &Ctx, stop: &std::sync::atomic::AtomicBool, secs: u64, words: &str) -> bool {
    for n in (1..=secs).rev() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        ctx.set(json!({"sub": format!("{words} {n}… (PRESS TO STOP)"), "big": n.to_string(), "alert": true}));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    !stop.load(std::sync::atomic::Ordering::Relaxed)
}

/// Posts a message to a Discord channel through its webhook.
async fn discord(api: &PluginApi, url: &str, text: &str) -> Result<()> {
    let url = url.trim();
    let ok_host = ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/", "https://canary.discord.com/api/webhooks/"];
    if !ok_host.iter().any(|h| url.starts_with(h)) {
        bail!("That isn't a Discord webhook address (it starts with https://discord.com/api/webhooks/)");
    }
    let r = api.http().post(url).json(&json!({"content": text, "allowed_mentions": {"parse": ["everyone", "roles"]}})).send().await?;
    if !r.status().is_success() {
        bail!("Discord said {}", r.status());
    }
    Ok(())
}

async fn start(ctx: &Ctx, api: &PluginApi, stop: &std::sync::atomic::AtomicBool) -> Result<()> {
    let (connected, streaming) = streams::obs();
    if !connected {
        bail!("Not connected to OBS: start OBS, or check the OBS plugin settings");
    }
    if streaming {
        bail!("OBS is already streaming");
    }
    let (title, category) = (ctx.str("title"), ctx.str("category"));
    if !title.trim().is_empty() || !category.trim().is_empty() {
        step(ctx, "SETTING TITLE");
        ctx.run("twitch.title", json!({"title": title, "category": category})).await?;
    }
    let scene = ctx.str("scene");
    if !scene.trim().is_empty() {
        step(ctx, "SWITCHING SCENE");
        ctx.run("obs.scene", json!({"scene": scene})).await?;
    }
    let secs = ctx.str("countdown").parse::<u64>().unwrap_or(5);
    if !count_down(ctx, stop, secs, "LIVE IN").await {
        bail!("stopped");
    }
    step(ctx, "STARTING OBS");
    ctx.set(json!({"big": "GO"}));
    ctx.run("obs.stream", json!({"mode": "start"})).await?;
    if ctx.bool("record", false) {
        ctx.run("obs.record", json!({"mode": "start"})).await.ok();
    }
    // Twitch takes a moment to notice
    step(ctx, "WAITING FOR TWITCH");
    let mut live = false;
    for _ in 0..36 {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped waiting (OBS is still streaming)");
        }
        streams::check_soon(api);
        tokio::time::sleep(Duration::from_secs(5)).await;
        if streams::live() == Some(true) {
            live = true;
            break;
        }
    }
    if !live {
        bail!("OBS is streaming, but Twitch hasn't shown you live after 3 minutes: check OBS's stream settings");
    }
    if ctx.bool("marker", true) {
        ctx.run("twitch.marker", json!({"note": "Stream start"})).await.ok();
    }
    let chat = ctx.str("chat");
    if !chat.trim().is_empty() {
        step(ctx, "SAYING HI");
        let what = if ctx.bool("announce", false) { "twitch.announce" } else { "twitch.chat" };
        if let Err(e) = ctx.run(what, json!({"text": fill(&chat)})).await {
            ctx.toast(&format!("Couldn't send the chat message: {e:#}"), "warn");
        }
    }
    let hook = ctx.str("discord");
    if !hook.trim().is_empty() {
        step(ctx, "POSTING TO DISCORD");
        let text = ctx.str("discord_text");
        let text = if text.trim().is_empty() { "I'm live: {title} {link}".to_string() } else { text };
        if let Err(e) = discord(api, &hook, &fill(&text)).await {
            ctx.toast(&format!("Couldn't post to Discord: {e:#}"), "warn");
        }
    }
    Ok(())
}

async fn end(ctx: &Ctx, stop: &std::sync::atomic::AtomicBool) -> Result<()> {
    let (connected, streaming) = streams::obs();
    if !connected {
        bail!("Not connected to OBS");
    }
    if !streaming {
        bail!("OBS isn't streaming");
    }
    let bye = ctx.str("chat");
    if !bye.trim().is_empty() {
        step(ctx, "SAYING BYE");
        ctx.run("twitch.chat", json!({"text": fill(&bye)})).await.ok();
    }
    let raid = ctx.str("raid");
    let wait = ctx.str("wait").parse::<u64>().unwrap_or(if raid.trim().is_empty() { 10 } else { 90 });
    if !raid.trim().is_empty() {
        step(ctx, "STARTING THE RAID");
        ctx.run("twitch.raid", json!({"channel": raid.trim(), "do": "start"})).await?;
    }
    if !count_down(ctx, stop, wait, "ENDING IN").await {
        bail!("stopped: still streaming");
    }
    step(ctx, "STOPPING OBS");
    ctx.run("obs.stream", json!({"mode": "stop"})).await?;
    if ctx.bool("record", false) {
        ctx.run("obs.record", json!({"mode": "stop"})).await.ok();
    }
    Ok(())
}

/// Runs Start or End on a key: press twice to go, press again while it runs to stop it.
async fn run(ctx: Ctx, api: Arc<PluginApi>, starting: bool) -> Result<()> {
    if let Some(flag) = RUNS.lock().cancel.get(&ctx.key_id) {
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        return Ok(());
    }
    if !armed(&ctx, if starting { "GO LIVE" } else { "END" }) {
        return Ok(());
    }
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    RUNS.lock().cancel.insert(ctx.key_id.clone(), flag.clone());
    let r = if starting { start(&ctx, &api, &flag).await } else { end(&ctx, &flag).await };
    RUNS.lock().cancel.remove(&ctx.key_id);
    match r {
        Ok(()) => {
            ctx.set(json!({"sub": if starting { "YOU'RE LIVE" } else { "STREAM ENDED" }, "alert": null, "big": null}));
            ctx.toast(if starting { "You're live" } else { "Stream ended" }, "success");
            Ok(())
        }
        Err(e) => {
            ctx.set(json!({"sub": "STOPPED", "alert": null, "big": null}));
            let m = format!("{e:#}");
            if m == "stopped" { Ok(()) } else { Err(e) }
        }
    }
}

/// The key between runs: whether you're live.
async fn show(ctx: Ctx, starting: bool) -> Result<()> {
    loop {
        if !RUNS.lock().cancel.contains_key(&ctx.key_id) {
            let (connected, streaming) = streams::obs();
            let live = streams::live() == Some(true) || streaming;
            let (big, sub) = match (starting, live, connected) {
                (true, true, _) => ("LIVE", "ON AIR"),
                (true, false, false) => ("GO LIVE", "OBS NOT CONNECTED"),
                (true, false, true) => ("GO LIVE", "PRESS TWICE"),
                (false, true, _) => ("END", "PRESS TWICE"),
                (false, false, _) => ("END", "NOT LIVE"),
            };
            ctx.set(json!({"view": "text", "big": big, "sub": sub, "active": if live { json!(true) } else { Value::Null },
                           "dim": if !starting && !live { json!(true) } else { Value::Null }}));
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        ctx.rest().await;
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    streams::follow(api);
    let (a1, a2) = (api.clone(), api.clone());
    vec![
        Action::new("start", "Start Stream").icon("i:play-circle")
            .desc("Press twice to go live: sets the title and category, switches to your opening scene, counts down, starts OBS, waits until Twitch shows you live, then places a marker, says hello in chat and posts to Discord. Press while it's counting down to stop. Lit while you're live.")
            .fields(json!([
                {"key": "title", "label": "Title", "type": "text", "default": "", "placeholder": "Leave empty to keep the current one"},
                {"key": "category", "label": "Category", "type": "text", "default": "", "placeholder": "e.g. Just Chatting"},
                {"key": "scene", "label": "Opening scene in OBS", "type": "text", "default": "", "placeholder": "e.g. Starting Soon"},
                {"key": "countdown", "label": "Countdown", "type": "select", "default": "5",
                 "options": [{"value": "0", "label": "None"}, {"value": "3", "label": "3 seconds"}, {"value": "5", "label": "5 seconds"}, {"value": "10", "label": "10 seconds"}, {"value": "30", "label": "30 seconds"}]},
                {"key": "record", "label": "Record too", "type": "toggle", "default": false},
                {"key": "marker", "label": "Place a stream marker at the start", "type": "toggle", "default": true},
                {"key": "chat", "label": "Chat message once live", "type": "text", "default": "", "placeholder": "e.g. We're live! {title}",
                 "help": "{title}, {category} and {link} are filled in."},
                {"key": "announce", "label": "Send it as an announcement", "type": "toggle", "default": false},
                {"key": "discord", "label": "Discord webhook", "type": "password", "default": "",
                 "help": "To post in a Discord channel: its settings → Integrations → Webhooks → New Webhook → Copy Webhook URL."},
                {"key": "discord_text", "label": "Discord message", "type": "text", "default": "I'm live: {title} {link}"},
            ]))
            .on_press(move |ctx| {
                let api = a1.clone();
                async move { run(ctx, api, true).await }
            })
            .on_mount(|ctx| async move { show(ctx, true).await }),
        Action::new("end", "End Stream").icon("i:x")
            .desc("Press twice to end: says goodbye in chat, starts a raid, counts down, then stops OBS. Press while it counts down to keep streaming.")
            .fields(json!([
                {"key": "chat", "label": "Goodbye in chat", "type": "text", "default": "", "placeholder": "e.g. Thanks for watching!"},
                {"key": "raid", "label": "Raid", "type": "text", "default": "", "placeholder": "A channel, or leave empty"},
                {"key": "wait", "label": "Then stop after", "type": "select", "default": "",
                 "options": [{"value": "", "label": "10 seconds, or 90 with a raid"}, {"value": "5", "label": "5 seconds"}, {"value": "30", "label": "30 seconds"}, {"value": "60", "label": "1 minute"}, {"value": "90", "label": "90 seconds"}]},
                {"key": "record", "label": "Stop recording too", "type": "toggle", "default": false},
            ]))
            .on_press(move |ctx| {
                let api = a2.clone();
                async move { run(ctx, api, false).await }
            })
            .on_mount(|ctx| async move { show(ctx, false).await }),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn messages_fill_in_without_a_stream() {
        assert_eq!(super::fill("Live: {title} {link}"), "Live:  ");
    }
}
