//! Chatterino: chat activity, the last message, mentions and chat commands, through the Chatterino you
//! already use (so no separate Twitch sign-in for any of it).
//!
//! Chatterino can't be reached from outside, so Phosphor installs a small Lua plugin into it (Chatterino
//! 2.5.2 or newer, with plugins turned on). The plugin posts what it sees and long-polls for commands, on
//! public routes guarded by a secret token written into the plugin, the same way the YouTube Music
//! userscript works. Chatterino runs commands like /marker or /slow 30 with its own login.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{oneshot, watch, Notify};

use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

const PLUGIN_VERSION: &str = "1.1.0";
const ONLINE_FOR: Duration = Duration::from_secs(45);
const POLL_HOLD: Duration = Duration::from_secs(25);

fn reply(status: u16, v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn opt(b: bool) -> Value {
    if b { json!(true) } else { Value::Null }
}

/// Chatterino's data folders on this computer: the normal one (AppImage, packages) and the Flatpak's.
fn data_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return vec![] };
    let xdg = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    [xdg.join("chatterino"), home.join(".var/app/com.chatterino.chatterino/data/chatterino")]
        .into_iter().filter(|d| d.join("Settings").is_dir()).collect()
}

/// Is a Chatterino running on this computer?
fn running() -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim().eq_ignore_ascii_case("chatterino"))
    })
}

/// How to start Chatterino: the setting, else an AppImage in the usual places, the program on PATH, or the Flatpak.
fn program(setting: &str) -> Option<Vec<String>> {
    if !setting.trim().is_empty() {
        return Some(vec![setting.trim().to_string()]);
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    for dir in ["Applications", "AppImages", "Downloads", ".local/bin", "bin"] {
        let mut found: Vec<PathBuf> = std::fs::read_dir(home.join(dir)).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_lowercase().starts_with("chatterino") && n.to_lowercase().ends_with(".appimage")))
            .collect();
        found.sort();
        if let Some(p) = found.pop() {
            return Some(vec![p.to_string_lossy().into()]);
        }
    }
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if dir.join("chatterino").is_file() {
            return Some(vec![dir.join("chatterino").to_string_lossy().into()]);
        }
    }
    let flatpak = [PathBuf::from("/var/lib/flatpak/app/com.chatterino.chatterino"), home.join(".local/share/flatpak/app/com.chatterino.chatterino")];
    if flatpak.iter().any(|p| p.is_dir()) {
        return Some(vec!["flatpak".into(), "run".into(), "com.chatterino.chatterino".into()]);
    }
    None
}

struct Chat {
    api: Arc<PluginApi>,
    token: String,
    /// What the Chatterino plugin last said: account, channels (name, total, rate, last, stream), selected, mentions, mention.
    state: Mutex<Value>,
    seen: Mutex<Option<Instant>>,
    cmds: Mutex<VecDeque<String>>,
    wake: Notify,
    changed: watch::Sender<u64>,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<(), String>>>>,
    next: AtomicU64,
}

impl Chat {
    fn online(&self) -> bool {
        self.seen.lock().is_some_and(|t| t.elapsed() < ONLINE_FOR)
    }
    fn ok_token(&self, q: &HashMap<String, String>) -> bool {
        q.get("t").is_some_and(|t| ct_eq(t, &self.token))
    }

    /// One line per command for the Lua side, which has no JSON reader: id, command, channel, text.
    fn line(id: u64, cmd: &str, channel: &str, text: &str) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        format!("{id}\t{cmd}\t{}\t{}", clean(channel), clean(text))
    }

    /// Run a command in Chatterino and wait for how it went.
    async fn send(&self, channel: &str, text: &str) -> Result<()> {
        if !self.online() {
            bail!("{}", if running() {
                "Chatterino isn't talking to Phosphor. Install the plugin (Settings → Plugins → Chatterino), then turn it on in Chatterino: Settings → Plugins."
            } else {
                "Chatterino isn't running"
            });
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().insert(id, tx);
        {
            let mut q = self.cmds.lock();
            q.push_back(Self::line(id, "send", channel, text));
            while q.len() > 20 {
                q.pop_front();
            }
        }
        self.wake.notify_one();
        let r = tokio::time::timeout(Duration::from_secs(8), rx).await;
        self.waiting.lock().remove(&id);
        match r {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(anyhow!("{e}")),
            _ => Err(anyhow!("Chatterino didn't answer")),
        }
    }

    /// The Lua side asks for commands; held open until there are some, or a while passes.
    async fn poll(&self) -> String {
        let deadline = tokio::time::Instant::now() + POLL_HOLD;
        loop {
            *self.seen.lock() = Some(Instant::now());
            let mut lines: Vec<String> = self.cmds.lock().drain(..).collect();
            if !lines.is_empty() {
                // channels on keys, so it can follow them even without a window it can look through
                lines.push(Self::line(0, "watch", &self.watched().join(","), ""));
                return lines.join("\n");
            }
            if tokio::time::timeout_at(deadline, self.wake.notified()).await.is_err() {
                return Self::line(0, "watch", &self.watched().join(","), "");
            }
        }
    }

    fn watched(&self) -> Vec<String> {
        let mut v: Vec<String> = ["activity", "last", "live", "command"].iter().flat_map(|a| self.api.keys_using(a))
            .filter_map(|(_, k)| k["settings"]["channel"].as_str().map(|c| c.trim().trim_start_matches('#').to_lowercase()))
            .filter(|c| !c.is_empty()).collect();
        v.sort();
        v.dedup();
        v
    }

    fn report(&self, mut st: Value) {
        *self.seen.lock() = Some(Instant::now());
        for r in st["results"].as_array().cloned().unwrap_or_default() {
            let Some(id) = r["id"].as_u64() else { continue };
            if let Some(tx) = self.waiting.lock().remove(&id) {
                let _ = tx.send(if r["ok"] == true { Ok(()) } else { Err(r["error"].as_str().unwrap_or("it didn't work").to_string()) });
            }
        }
        if let Some(o) = st.as_object_mut() {
            o.remove("results");
        }
        // Chatterino restarted: its counts start again
        for kind in ["mentions", "highlights"] {
            let seen = format!("{kind}_seen");
            if st[kind].as_i64().unwrap_or(0) < self.api.storage.get(&seen).as_i64().unwrap_or(0) {
                self.api.storage.set(&seen, json!(0));
            }
        }
        let changed = *self.state.lock() != st;
        *self.state.lock() = st;
        if changed {
            self.changed.send_modify(|n| *n += 1);
        }
    }

    /// A channel's numbers: the key's channel, or the one selected in Chatterino.
    fn channel(&self, ctx: &Ctx) -> (String, Value) {
        let st = self.state.lock();
        let want = ctx.str("channel").trim().trim_start_matches('#').to_lowercase();
        let name = if want.is_empty() { st["selected"].as_str().unwrap_or("").to_string() } else { want };
        let c = st["channels"].as_array().and_then(|a| a.iter().find(|c| c["name"] == name.as_str()).cloned()).unwrap_or_default();
        (name, c)
    }

    fn install(&self) -> Result<String> {
        let dirs = data_dirs();
        if dirs.is_empty() {
            bail!("Couldn't find Chatterino's settings folder. Start Chatterino once, then try again.");
        }
        let base = format!("http://127.0.0.1:{}", self.api.port);
        let lua = LUA.replace("__BASE__", &base).replace("__TOKEN__", &self.token).replace("__VERSION__", PLUGIN_VERSION);
        let info = json!({
            "name": "Phosphor", "description": "Lets your Phosphor deck see chat activity and mentions, and send chat commands.",
            "authors": ["Phosphor"], "homepage": "", "tags": ["phosphor"], "version": PLUGIN_VERSION, "license": "MIT",
            "permissions": [{"type": "Network"}],
        });
        let mut done = vec![];
        for d in dirs {
            let p = d.join("Plugins").join("phosphor");
            std::fs::create_dir_all(&p)?;
            std::fs::write(p.join("init.lua"), &lua)?;
            std::fs::write(p.join("info.json"), serde_json::to_string_pretty(&info)?)?;
            done.push(if d.to_string_lossy().contains("com.chatterino.chatterino") { "the Flatpak" } else { "Chatterino" });
        }
        Ok(format!("Installed into {}. In Chatterino: Settings → Plugins → turn on plugins, then enable Phosphor (it asks to use the network: allow it). Then restart Chatterino.", done.join(" and ")))
    }

    /// Repaint a key whenever Chatterino reports something, and now and then to notice it going quiet.
    async fn follow(&self, ctx: &Ctx, paint: impl Fn(&Chat, &Ctx) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            ctx.set(if self.online() { paint(self, ctx) } else { json!({"view": "text", "big": "CHATTERINO", "sub": "NOT CONNECTED", "active": null, "alert": null}) });
            tokio::select! {
                r = rx.changed() => if r.is_err() { return Ok(()) },
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            }
        }
    }
}

/// Which count a Mentions key shows.
fn count_kind(ctx: &Ctx) -> &'static str {
    if ctx.str("count") == "highlights" { "highlights" } else { "mentions" }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let token = match api.storage.get("token").as_str() {
        Some(t) if t.len() >= 32 => t.to_string(),
        _ => {
            let t = hex::encode(rand::random::<[u8; 20]>());
            api.storage.set("token", json!(t));
            t
        }
    };
    let (tx, _) = watch::channel(0);
    let ch = Arc::new(Chat { api: api.clone(), token, state: Mutex::new(json!({})), seen: Mutex::new(None), cmds: Mutex::default(), wake: Notify::new(),
        changed: tx, waiting: Mutex::default(), next: AtomicU64::new(0) });

    let c = ch.clone();
    api.route("install", move |_q: HashMap<String, String>| {
        let c = c.clone();
        async move {
            match c.install() {
                Ok(m) => reply(200, &json!({"message": m})),
                Err(e) => reply(400, &json!({"error": format!("{e:#}")})),
            }
        }
    });
    let c = ch.clone();
    api.route("status", move |_q: HashMap<String, String>| {
        let c = c.clone();
        async move {
            let st = c.state.lock().clone();
            let installed = data_dirs().iter().any(|d| d.join("Plugins/phosphor/init.lua").is_file());
            let status = if c.online() {
                let who = st["account"].as_str().filter(|a| !a.is_empty()).map(|a| format!(" as {a}")).unwrap_or_default();
                let n = st["channels"].as_array().map_or(0, Vec::len);
                let old = if st["v"].as_str() != Some(PLUGIN_VERSION) {
                    ". An update is ready: press Install or update above, then restart Chatterino"
                } else { "" };
                format!("Connected{who}, {n} channel{}{old}", if n == 1 { "" } else { "s" })
            } else if !installed {
                "Not installed".into()
            } else if running() {
                "Installed, not connected yet: enable it in Chatterino (Settings → Plugins), then restart Chatterino".into()
            } else {
                "Installed. Chatterino isn't running".into()
            };
            reply(200, &json!({"href": "https://wiki.chatterino.com/Plugins/", "label": "About Chatterino plugins", "status": status, "ok": c.online()}))
        }
    });
    let c = ch.clone();
    api.public_route("poll", move |q, _b| {
        let c = c.clone();
        async move {
            if !c.ok_token(&q) {
                return reply(403, &json!({"error": "bad token"}));
            }
            let text = c.poll().await;
            Ok(RouteResponse { status: 200, content_type: "text/plain; charset=utf-8".into(), body: text.into_bytes(), cache: None })
        }
    });
    let c = ch.clone();
    api.public_route("state", move |q, body| {
        let c = c.clone();
        async move {
            if !c.ok_token(&q) {
                return reply(403, &json!({"error": "bad token"}));
            }
            let st: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if !st.is_object() {
                return reply(400, &json!({"error": "expected JSON"}));
            }
            c.report(st);
            reply(200, &json!({"ok": true}))
        }
    });

    let channel_field = json!({"key": "channel", "label": "Channel", "type": "text", "default": "", "placeholder": "The one selected in Chatterino"});
    let x = |c: &Arc<Chat>| c.clone();
    let (cm, a1, l1, mn1, mn2, s1, s2, lv1) = (x(&ch), x(&ch), x(&ch), x(&ch), x(&ch), x(&ch), x(&ch), x(&ch));
    vec![
        Action::new("command", "Chat Command").icon("i:terminal")
            .desc("Sends a message or runs a command in a channel open in Chatterino, as you: /marker, /clip, /slow 30, /emoteonly, /announce Hi, /shoutout name and so on.")
            .fields(json!([{"key": "text", "label": "Message or command", "type": "text", "default": "", "placeholder": "/marker"}, channel_field.clone()]))
            .on_press(move |ctx| {
                let c = cm.clone();
                async move {
                    let text = ctx.str("text");
                    if text.trim().is_empty() {
                        bail!("This key has nothing to send yet");
                    }
                    let channel = ctx.str("channel").trim().trim_start_matches('#').to_lowercase();
                    c.send(&channel, text.trim()).await?;
                    ctx.set(json!({"sub": "SENT", "active": true}));
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    ctx.set(json!({"sub": null, "active": null}));
                    Ok(())
                }
            }),
        Action::new("activity", "Chat Activity").icon("i:message")
            .desc("Messages per minute in a chat, and who wrote last. Lit while chat is moving.")
            .fields(json!([channel_field.clone()]))
            .on_mount(move |ctx| {
                let c = a1.clone();
                async move {
                    c.follow(&ctx, |c, ctx| {
                        let (name, ch) = c.channel(ctx);
                        if ch.is_null() {
                            return json!({"view": "text", "big": "–", "sub": if name.is_empty() { "NO CHANNEL".into() } else { format!("#{} NOT OPEN", name.to_uppercase()) }});
                        }
                        let rate = ch["rate"].as_i64().unwrap_or(0);
                        json!({"view": "text", "big": format!("{rate}/min"), "active": opt(rate > 0),
                               "sub": ch["last"]["name"].as_str().map(|n| n.to_uppercase()).unwrap_or_else(|| format!("#{}", name.to_uppercase()))})
                    }).await
                }
            }),
        Action::new("last", "Last Message").icon("i:message").size(2, 1)
            .desc("The newest message in a chat, and who sent it.")
            .fields(json!([channel_field.clone()]))
            .on_mount(move |ctx| {
                let c = l1.clone();
                async move {
                    c.follow(&ctx, |c, ctx| {
                        let (name, ch) = c.channel(ctx);
                        let last = &ch["last"];
                        if last.is_null() {
                            return json!({"view": "text", "big": "–", "sub": if name.is_empty() { "NO CHANNEL".into() } else { format!("#{}", name.to_uppercase()) }});
                        }
                        json!({"view": "text", "big": last["text"], "sub": last["name"].as_str().unwrap_or("").to_uppercase()})
                    }).await
                }
            }),
        Action::new("mentions", "Mentions").icon("i:bell")
            .desc("Messages that say your name, since you last pressed it. Press to clear.")
            .fields(json!([{"key": "count", "label": "Count", "type": "select", "default": "me",
                "options": [{"value": "me", "label": "Messages that say my name (with or without @)"},
                            {"value": "highlights", "label": "Those, plus everything Chatterino highlights (my highlight words, first-time chatters, subs, redemptions...)"}]}]))
            .on_press(move |ctx| {
                let c = mn1.clone();
                async move {
                    let kind = count_kind(&ctx);
                    let total = c.state.lock()[kind].as_i64().unwrap_or(0);
                    c.api.storage.set(&format!("{kind}_seen"), json!(total));
                    c.changed.send_modify(|n| *n += 1);
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let c = mn2.clone();
                async move {
                    c.follow(&ctx, |c, ctx| {
                        let st = c.state.lock().clone();
                        let kind = count_kind(ctx);
                        let n = (st[kind].as_i64().unwrap_or(0) - c.api.storage.get(&format!("{kind}_seen")).as_i64().unwrap_or(0)).max(0);
                        let last = if kind == "mentions" { "mention" } else { "highlight" };
                        let who = st[last]["name"].as_str().unwrap_or("").to_uppercase();
                        let old = c.online() && st["v"].as_str() != Some(PLUGIN_VERSION);
                        json!({"view": "text", "big": n.to_string(), "alert": opt(n > 0),
                               "sub": if old { "UPDATE PLUGIN".into() } else if n > 0 && !who.is_empty() { format!("LAST: {who}") } else { "MENTIONS".into() }})
                    }).await
                }
            }),
        Action::new("status", "Chatterino").icon("i:message")
            .desc("Whether Chatterino is connected, and as whom. Press to start Chatterino if it isn't running (opening a channel, if you pick one).")
            .fields(json!([{"key": "channel", "label": "Open channel when starting", "type": "text", "default": ""}]))
            .on_press(move |ctx| {
                let c = s1.clone();
                async move {
                    if running() {
                        bail!("Chatterino is already running");
                    }
                    let prog = program(&c.api.setting_str("program")).ok_or_else(|| anyhow!("Couldn't find Chatterino. Set where it is in Settings → Plugins → Chatterino"))?;
                    let mut args: Vec<String> = prog[1..].to_vec();
                    let channel = ctx.str("channel").trim().trim_start_matches('#').to_lowercase();
                    if !channel.is_empty() {
                        args.push("-a".into());
                        args.push(format!("t:{channel}"));
                    }
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    phosphor_sdk::spawn_detached(&prog[0], &refs)?;
                    ctx.set(json!({"sub": "STARTING"}));
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let c = s2.clone();
                async move {
                    let mut rx = c.changed.subscribe();
                    loop {
                        let st = c.state.lock().clone();
                        ctx.set(if c.online() {
                            json!({"view": "text", "big": "ONLINE", "active": true, "sub": st["account"].as_str().filter(|a| !a.is_empty()).map(|a| a.to_uppercase()).unwrap_or_else(|| "ANONYMOUS".into())})
                        } else if running() {
                            json!({"view": "text", "big": "RUNNING", "active": null, "sub": "PLUGIN NOT ON"})
                        } else {
                            json!({"view": "text", "big": "OFF", "active": null, "sub": "PRESS TO START"})
                        });
                        tokio::select! {
                            r = rx.changed() => if r.is_err() { return Ok(()) },
                            _ = async { tokio::time::sleep(Duration::from_secs(10)).await; ctx.rest().await; } => {}
                        }
                    }
                }
            }),
        Action::new("live", "Channel Live (Chatterino)").icon("i:radio")
            .desc("Whether a channel open in Chatterino is live, with viewers and the game. No Twitch sign-in needed. Needs a Chatterino new enough to share stream status with plugins.")
            .fields(json!([channel_field]))
            .on_mount(move |ctx| {
                let c = lv1.clone();
                async move {
                    c.follow(&ctx, |c, ctx| {
                        let (name, ch) = c.channel(ctx);
                        let s = &ch["stream"];
                        if ch.is_null() {
                            return json!({"view": "text", "big": "–", "sub": if name.is_empty() { "NO CHANNEL".into() } else { format!("#{} NOT OPEN", name.to_uppercase()) }});
                        }
                        if !s.is_object() {
                            return json!({"view": "text", "big": "–", "sub": "NO STREAM INFO"});
                        }
                        let live = s["live"] == true;
                        let viewers = s["viewer_count"].as_i64().or(s["viewers"].as_i64()).unwrap_or(0);
                        let game = s["game"].as_str().or(s["game_name"].as_str()).unwrap_or("");
                        json!({"view": "text", "active": opt(live), "big": if live { viewers.to_string() } else { "OFFLINE".into() },
                               "sub": if live { if game.is_empty() { format!("LIVE {}", s["uptime"].as_str().unwrap_or("")) } else { game.to_uppercase() } } else { format!("#{}", name.to_uppercase()) }})
                    }).await
                }
            }),
    ]
}

/// The plugin Phosphor installs into Chatterino. Written for Lua 5.4 (Chatterino) but kept to what
/// Lua 5.1 also understands, so it can be tested with any Lua. Every Chatterino call is guarded, since
/// the plugin API is still changing between versions.
const LUA: &str = r#"-- Phosphor ⇄ Chatterino, version __VERSION__.
-- Written by Phosphor (Settings → Plugins → Chatterino → Install or update). Lets your deck see chat
-- activity and mentions, and send chat commands through this Chatterino.
local BASE = "__BASE__"
local TOKEN = "__TOKEN__"
local VERSION = "__VERSION__"

local channels = {}   -- name -> { total, times, last, stream, handle }
local wanted = {}     -- channels on deck keys
local mentions = 0    -- messages that say your name
local mention = nil
local highlights = 0  -- those, plus anything Chatterino highlights for you
local highlight = nil
local results = {}
local dirty = true
local last_post = 0
local ticks = 0
local ARRAY = {}      -- marks a table as a JSON array

local function now_ms()
  local ok, v = pcall(function() return c2.DateTime.current_utc():to_unix_milliseconds() end)
  if ok and type(v) == "number" then return v end
  if os and os.time then return os.time() * 1000 end
  return 0
end

local function log(...)
  pcall(c2.log, c2.LogLevel.Debug, "[Phosphor]", ...)
end

-- ── JSON out (Chatterino has no JSON writer for plugins in every version) ──
local function str(s)
  s = tostring(s)
  s = s:gsub('[%c"\\]', function(c)
    if c == '"' then return '\\"' elseif c == '\\' then return '\\\\'
    elseif c == '\n' then return '\\n' elseif c == '\r' then return '\\r' elseif c == '\t' then return '\\t' end
    return string.format('\\u%04x', c:byte())
  end)
  return '"' .. s .. '"'
end

local function enc(v, depth)
  depth = depth or 0
  local t = type(v)
  if t == "nil" or depth > 6 then return "null" end
  if t == "boolean" then return v and "true" or "false" end
  if t == "number" then
    if v ~= v or v == math.huge or v == -math.huge then return "null" end
    if v == math.floor(v) and math.abs(v) < 1e15 then return string.format("%d", v) end
    return string.format("%.14g", v)
  end
  if t == "string" then return str(v) end
  if t ~= "table" then return "null" end
  local out = {}
  if getmetatable(v) == ARRAY or v[1] ~= nil then
    for i = 1, #v do out[#out + 1] = enc(v[i], depth + 1) end
    return "[" .. table.concat(out, ",") .. "]"
  end
  for k, x in pairs(v) do
    local tx = type(x)
    if type(k) == "string" and tx ~= "function" and tx ~= "userdata" and tx ~= "thread" then
      out[#out + 1] = str(k) .. ":" .. enc(x, depth + 1)
    end
  end
  return "{" .. table.concat(out, ",") .. "}"
end

local function array(t) return setmetatable(t or {}, ARRAY) end

-- ── reading Chatterino ──
local function flag(name)
  local ok, v = pcall(function() return c2.MessageFlag[name] end)
  if ok and type(v) == "number" and v > 0 then return v end
  return nil
end

local function has(flags, name)
  local f = flag(name)
  if not f or type(flags) ~= "number" then return false end
  return math.floor(flags / f) % 2 == 1
end

local function field(obj, key)
  local ok, v = pcall(function() return obj[key] end)
  if ok then return v end
  return nil
end

local function me()
  local ok, acc = pcall(c2.current_account)
  if not ok or not acc then return "" end
  local ok2, anon = pcall(function() return acc:is_anon() end)
  if ok2 and anon then return "" end
  local ok3, login = pcall(function() return acc:login() end)
  if ok3 and type(login) == "string" then return login end
  return ""
end

-- Whether the text says this login as a word, with or without @.
local function says(text, login)
  if type(text) ~= "string" or login == "" then return false end
  local pat = "%f[%w_]" .. login:lower():gsub("%W", "%%%0") .. "%f[^%w_]"
  return text:lower():find(pat) ~= nil
end

local function name_of(ch)
  local ok, n = pcall(function() return ch:get_name() end)
  if ok and type(n) == "string" then return n end
  return nil
end

local function on_message(name, msg)
  local c = channels[name]
  if not c then return end
  local flags = field(msg, "flags")
  if has(flags, "System") or has(flags, "RecentMessage") or has(flags, "Timeout") or has(flags, "Debug") then return end
  local login = field(msg, "login_name")
  if type(login) ~= "string" or login == "" then return end
  local t = now_ms()
  local who = field(msg, "display_name")
  if type(who) ~= "string" or who == "" then who = login end
  local text = field(msg, "message_text")
  if type(text) ~= "string" then text = field(msg, "search_text") or "" end
  c.total = c.total + 1
  c.times[#c.times + 1] = t
  c.last = { name = who, text = text, ts = t }
  local mine = me()
  if login ~= mine then
    local named = says(text, mine)
    if named then
      mentions = mentions + 1
      mention = { channel = name, name = who, text = text, ts = t }
    end
    if named or has(flags, "Highlighted") or has(flags, "ShowInMentions") then
      highlights = highlights + 1
      highlight = { channel = name, name = who, text = text, ts = t }
    end
  end
  dirty = true
end

local function hook(ch)
  local name = name_of(ch)
  if not name or name == "" or name:sub(1, 1) == "/" or channels[name] then return end
  local ok, tw = pcall(function() return ch:is_twitch_channel() end)
  if ok and not tw then return end
  local c = { total = 0, times = {}, last = nil, stream = nil }
  channels[name] = c
  local ok2, handle = pcall(function() return ch:on_message_appended(function(msg) on_message(name, msg) end) end)
  if ok2 then c.handle = handle else log("can't follow", name, handle) end
  dirty = true
end

local function each_window_channel(fn)
  local ok, wins = pcall(function() return c2.windows:all() end)
  if not ok or type(wins) ~= "table" then return end
  for _, w in ipairs(wins) do
    pcall(function()
      local nb = w.notebook
      for i = 0, nb.page_count - 1 do
        local page = nb:page_at(i)
        for _, sp in ipairs(page:splits()) do
          local ch = field(sp, "channel")
          if ch then fn(ch) end
        end
      end
    end)
  end
end

local function selected()
  local ok, n = pcall(function()
    local w = c2.windows.last_selected_window or c2.windows.main_window
    return w.notebook.selected_page.selected_split.channel:get_name()
  end)
  if ok and type(n) == "string" then return n end
  return ""
end

local function stream_of(name)
  local ok, ch = pcall(c2.Channel.by_name, name)
  if not ok or not ch then return nil end
  local ok2, s = pcall(function() return ch:get_stream_status() end)
  if not ok2 or s == nil then return nil end
  if type(s) == "table" then return s end
  local out = {}
  for _, k in ipairs({ "live", "viewer_count", "title", "game", "game_name", "uptime", "rerun" }) do
    local v = field(s, k)
    if type(v) ~= "userdata" and type(v) ~= "function" then out[k] = v end
  end
  return out
end

local function scan()
  each_window_channel(hook)
  for _, n in ipairs(wanted) do
    local ok, ch = pcall(c2.Channel.by_name, n)
    if ok and ch then hook(ch) end
  end
  -- forget channels that were closed
  for n, c in pairs(channels) do
    local ok, ch = pcall(c2.Channel.by_name, n)
    if not ok or not ch then
      if c.handle then pcall(function() c.handle:disconnect() end) end
      channels[n] = nil
      dirty = true
    else
      local s = stream_of(n)
      if enc(s) ~= enc(c.stream) then c.stream = s; dirty = true end
    end
  end
end

-- ── talking to Phosphor ──
local function post()
  local t = now_ms()
  local list = array()
  for n, c in pairs(channels) do
    local recent = {}
    for _, x in ipairs(c.times) do if t - x < 60000 then recent[#recent + 1] = x end end
    if #recent ~= #c.times then c.times = recent; dirty = true end
    list[#list + 1] = { name = n, total = c.total, rate = #recent, last = c.last, stream = c.stream }
  end
  local body = enc({ v = VERSION, account = me(), selected = selected(), channels = list, mentions = mentions, mention = mention, highlights = highlights, highlight = highlight, results = array(results) })
  results = {}
  dirty = false
  last_post = t
  local ok, req = pcall(c2.HTTPRequest.create, c2.HTTPMethod.Post, BASE .. "/pub/chatterino/state?t=" .. TOKEN)
  if not ok then log("no HTTP for plugins:", req); return end
  req:set_header("Content-Type", "application/json")
  req:set_payload(body)
  req:set_timeout(5000)
  req:on_error(function(res) dirty = true end)
  req:execute()
end

local function run(id, cmd, chan, text)
  if cmd == "watch" then
    wanted = {}
    for n in string.gmatch(chan or "", "[^,]+") do wanted[#wanted + 1] = n end
    return
  end
  if cmd ~= "send" then return end
  if chan == nil or chan == "" then chan = selected() end
  local ok, ch = pcall(c2.Channel.by_name, chan)
  local r = { id = tonumber(id), ok = false }
  if chan == "" then
    r.error = "No channel is selected in Chatterino"
  elseif not ok or not ch then
    r.error = "Open #" .. chan .. " in Chatterino first"
  else
    local sent, err = pcall(function() ch:send_message(text, true) end)
    r.ok = sent
    if not sent then r.error = tostring(err) end
  end
  results[#results + 1] = r
  post()
end

local poll
local function handle(data)
  for line in string.gmatch(data or "", "[^\n]+") do
    local id, cmd, chan, text = line:match("^([^\t]*)\t([^\t]*)\t([^\t]*)\t(.*)$")
    if id then
      local ok, err = pcall(run, id, cmd, chan, text)
      if not ok then log("command failed:", err) end
    end
  end
end

poll = function()
  local ok, req = pcall(c2.HTTPRequest.create, c2.HTTPMethod.Get, BASE .. "/pub/chatterino/poll?t=" .. TOKEN)
  if not ok then log("no HTTP for plugins:", req); return end
  req:set_timeout(35000)
  req:on_success(function(res) handle(res:data()); c2.later(poll, 50) end)
  req:on_error(function(res)
    local st = nil
    pcall(function() st = res:status() end)
    c2.later(poll, st == 403 and 60000 or 3000)  -- wrong token (reinstall from Phosphor) / Phosphor not running
  end)
  req:execute()
end

local function tick()
  ticks = ticks + 1
  if ticks % 5 == 1 then pcall(scan) end
  if dirty or now_ms() - last_post > 20000 then pcall(post) end
  c2.later(tick, 2000)
end

pcall(function()
  c2.register_command("/phosphor", function(ctx)
    local n = 0
    for _ in pairs(channels) do n = n + 1 end
    ctx.channel:add_system_message("Phosphor plugin " .. VERSION .. ": following " .. n .. " channel(s), sending to " .. BASE)
  end)
end)

tick()
poll()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_stay_on_one_line() {
        assert_eq!(Chat::line(3, "send", "some\tchan", "a\nb\tc"), "3\tsend\tsome chan\ta b c");
    }
}
