//! Discord: mute and deafen keys that turn red to match Discord, with a light while you speak.
//!
//! Talks to the Discord desktop app over its local RPC socket (discord-ipc-N). Each frame is
//! [opcode u32 LE][length u32 LE][JSON]. Opcodes: 0 handshake, 1 frame, 2 close, 3 ping, 4 pong.
//!
//! Controlling voice needs the rpc.voice.* scopes, which Discord only grants to an app you own.
//! So the user makes an app at discord.com/developers and pastes its Client ID and Secret into
//! the plugin settings. The first time, Discord shows an "Authorize" window; after that the
//! token is kept (and refreshed) in the plugin's storage.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};

use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

mod messages;

/// Form fields for a token request.
type Form<'a> = &'a [(&'a str, &'a str)];

const SCOPES: [&str; 3] = ["rpc", "rpc.voice.read", "rpc.voice.write"];
/// Asked for as well once message alerts are on.
const NOTIFY_SCOPE: &str = "rpc.notifications.read";

#[derive(Default, Clone, PartialEq)]
enum Link {
    #[default]
    Offline, // Discord isn't running (or no socket found)
    Setup,   // no Client ID / Secret yet
    Authorizing,
    Denied(String),
    SignIn, // needs the Authorize window, which only opens when the user asks (presses a key)
    Ready,
}

/// Sign-in needs the user to approve it in Discord, but we may not open the window by ourselves.
#[derive(Debug)]
struct NeedsSignIn;
impl std::fmt::Display for NeedsSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("press a Discord key to sign in")
    }
}
impl std::error::Error for NeedsSignIn {}

/// What went wrong with sign-in, in words that say how to fix it.
fn explain(e: &str) -> String {
    if e.contains("redirect_uri") {
        "Discord needs a redirect URL. In the Developer Portal open your app → OAuth2 → Redirects, add http://localhost and Save Changes. Then press a Discord key to try again.".into()
    } else if e.to_lowercase().contains("cancel") {
        "you closed the Authorize window. Press a Discord key when you want to sign in.".into()
    } else if e.contains("invalid_client") {
        "Discord didn't accept the Client Secret. Copy it again from OAuth2 → Client Secret (Reset Secret), then save.".into()
    } else {
        e.to_string()
    }
}

/// Catches the usual mix-ups before bothering Discord.
fn check_credentials(id: &str, secret: &str) -> Result<()> {
    if !(17..=20).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_digit()) {
        bail!("the Client ID should be a long number (OAuth2 → Client ID), not a name or key");
    }
    if secret.matches('.').count() >= 2 || secret.len() > 40 {
        bail!("the Client Secret looks like a bot token. Use OAuth2 → Client Secret instead (32 characters; Reset Secret shows it)");
    }
    Ok(())
}

#[derive(Default)]
struct State {
    link: Link,
    mute: bool,
    deaf: bool,
    me: String,
    channel: Option<String>,
    channel_name: String,
    speaking: HashSet<String>,
    vesktop: bool,      // talking to Vesktop instead of the Discord app
    vesktop_live: bool, // …and reading its real state through its debug port
}

struct Discord {
    api: Arc<PluginApi>,
    st: Mutex<State>,
    out: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    nonce: AtomicU64,
    changed: watch::Sender<u64>,
    /// May sign-in open Discord's Authorize window? Once per settings change, then only on a key press.
    may_ask: std::sync::atomic::AtomicBool,
    retry: tokio::sync::Notify,
    /// The servers you're in ({value, label}), and when they were read.
    servers: Mutex<Option<(std::time::Instant, Vec<Value>)>>,
}

// ───────────── framing ─────────────

pub fn encode(op: u32, body: &Value) -> Vec<u8> {
    let json = body.to_string();
    let mut b = Vec::with_capacity(8 + json.len());
    b.extend_from_slice(&op.to_le_bytes());
    b.extend_from_slice(&(json.len() as u32).to_le_bytes());
    b.extend_from_slice(json.as_bytes());
    b
}

async fn read_frame<R: AsyncReadExt + Unpin>(r: &mut R) -> Result<(u32, Value)> {
    let mut head = [0u8; 8];
    r.read_exact(&mut head).await?;
    let op = u32::from_le_bytes(head[..4].try_into()?);
    let len = u32::from_le_bytes(head[4..].try_into()?) as usize;
    if len > 4 << 20 {
        bail!("frame too big ({len} bytes)");
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// Where Discord's socket may be: plain, Flatpak and Snap installs, ipc-0 … ipc-9.
fn socket_paths() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![];
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Some(d) = std::env::var_os(var) {
            let d = PathBuf::from(d);
            dirs.push(d.join("app/com.discordapp.Discord"));
            dirs.push(d.join("app/com.discordapp.DiscordCanary"));
            dirs.push(d.join("snap.discord"));
            dirs.push(d.clone());
        }
    }
    dirs.push("/tmp".into());
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    // the plain runtime dir first: Flatpak Discord links its socket there too
    dirs.sort_by_key(|d| d.to_string_lossy().contains("/app/") || d.to_string_lossy().contains("snap."));
    dirs.iter().flat_map(|d| (0..10).map(move |i| d.join(format!("discord-ipc-{i}")))).filter(|p| p.exists()).collect()
}

// ───────────── Vesktop ─────────────
//
// Vesktop (vencord.dev) doesn't have Discord's RPC voice control, but it listens on its own
// socket for one-line commands: "run-shortcut toggleMute" → "ok". It can't tell us whether
// you're muted, so Vesktop keys don't light up to match.

/// Vesktop's shortcuts that make sense on a key: (id, label).
const VESKTOP_SHORTCUTS: [(&str, &str); 8] = [
    ("toggleMute", "Toggle mute"), ("toggleDeafen", "Toggle deafen"), ("disconnectFromVoiceChannel", "Leave the voice channel"),
    ("toggleCamera", "Toggle camera"), ("toggleVAD", "Switch push-to-talk / voice activity"), ("toggleStreamerMode", "Toggle streamer mode"),
    ("navigateBack", "Go back"), ("navigateForward", "Go forward"),
];

/// Vesktop's socket, if Vesktop is running (normal or Flatpak install).
#[cfg(unix)]
async fn vesktop_socket() -> Option<PathBuf> {
    let mut paths = vec![];
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        paths.push(d.join("vesktop.sock"));
        paths.push(d.join("app/dev.vencord.Vesktop/vesktop.sock"));
    }
    // no XDG_RUNTIME_DIR (e.g. macOS): $TMPDIR/vesktop-<uid>.sock
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("vesktop-") && n.ends_with(".sock") {
            paths.push(e.path());
        }
    }
    for p in paths {
        if tokio::net::UnixStream::connect(&p).await.is_ok() {
            return Some(p);
        }
    }
    None
}

#[cfg(not(unix))]
async fn vesktop_socket() -> Option<PathBuf> {
    None
}

/// Runs one of Vesktop's shortcuts.
#[cfg(unix)]
async fn vesktop_run(shortcut: &str) -> Result<()> {
    let path = vesktop_socket().await.ok_or_else(|| anyhow!("Vesktop isn't running"))?;
    let mut sock = tokio::net::UnixStream::connect(&path).await?;
    sock.write_all(format!("run-shortcut {shortcut}\n").as_bytes()).await?;
    let mut reply = Vec::new();
    let mut buf = [0u8; 256];
    let read = async {
        while !reply.contains(&b'\n') {
            let n = sock.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            reply.extend_from_slice(&buf[..n]);
        }
        Ok::<_, std::io::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(3), read).await.map_err(|_| anyhow!("Vesktop did not answer"))??;
    let reply = String::from_utf8_lossy(&reply).trim().to_string();
    if reply != "ok" {
        bail!("Vesktop: {}", if reply.is_empty() { "no answer (is Vesktop up to date?)" } else { &reply });
    }
    Ok(())
}

// Vesktop's state (muted, deafened, call, who's speaking) can only be read from inside the app.
// When Vesktop runs with --remote-debugging-port, we ask Discord's own stores for it a few times
// a second through the Chrome DevTools protocol. Read-only: commands still go through the socket.
//
// With message alerts on, it also listens for new messages in there and keeps the ones on the list
// (WANT, see messages.rs) until we say we have them (ACK), so an answer that gets lost loses no message. It
// calls NUDGE when one comes, so we ask at once. It stops by itself once nobody asks any more.
const NUDGE: &str = "__phosphorNudge";
const VESKTOP_STATE_JS: &str = r#"(() => { const WANT = __WANT__, SERVERS = __SERVERS__, ACK = __ACK__; try {
  const P = (window.__phosphor ??= {});
  if (!P.s) {
    const f = Vencord.Webpack.findStore;
    P.s = { m: f("MediaEngineStore"), sp: f("SpeakingStore"), sc: f("SelectedChannelStore"), c: f("ChannelStore"), u: f("UserStore"), vs: f("VoiceStateStore") };
  }
  const { m, sp, sc, c, u, vs } = P.s;
  const me = u.getCurrentUser()?.id ?? "";
  const ch = sc.getVoiceChannelId() ?? null;
  const speaking = ch ? Object.keys(vs.getVoiceStatesForChannel(ch) ?? {}).filter((id) => sp.isSpeaking(id)) : [];
  const out = { ok: true, me, mute: m.isSelfMute(), deaf: m.isSelfDeaf(), channel: ch, name: ch ? (c.getChannel(ch)?.name ?? "") : "", speaking };
  try {
    if (WANT || SERVERS) P.g ??= Vencord.Webpack.findStore("GuildStore");
    if (SERVERS) out.servers = Object.values(P.g.getGuilds()).map((g) => ({ value: g.id, label: g.name }));
    if (P.n && P.n.v !== 2) P.n.stop(); // left by an older Phosphor
    if (!WANT) P.n?.stop();
    else {
      if (!P.n) {
        const f = Vencord.Webpack.findStore, F = Vencord.Webpack.Common.FluxDispatcher;
        const rel = f("RelationshipStore"), pres = f("PresenceStore"), mutes = f("UserGuildSettingsStore");
        const n = { v: 2, q: [], seq: 0, want: WANT, at: Date.now() };
        const hear = (e) => {
          if (Date.now() - n.at > 30000) return n.stop();
          const w = n.want, x = e.message, mine = u.getCurrentUser()?.id;
          if (!x?.author || e.optimistic || x.author.id === mine || ![0, 19, 20, 23].includes(x.type ?? 0) || (x.flags & 4096)) return;
          const chan = c.getChannel(e.channelId ?? x.channel_id);
          if (!chan || rel?.isBlocked?.(x.author.id)) return;
          const guild = chan.guild_id || "", named = (x.mentions ?? []).some((p) => (p.id ?? p) === mine);
          if (!((named && w.mention) || (guild ? w.servers.includes(guild) : w.dm))) return;
          if (!(named && w.mention) && mutes?.isChannelMuted?.(guild || null, chan.id)) return;
          if (w.quiet && pres?.getStatus?.(mine) === "dnd") return;
          if (document.hasFocus() && sc.getChannelId?.() === chan.id) return;
          const who = (p) => (p?.id ? { id: p.id, username: p.username, global_name: p.global_name ?? p.globalName, avatar: p.avatar } : { id: p });
          n.seq = Math.max(n.seq + 1, Date.now());
          n.q.push({ seq: n.seq, channel: chan.id, name: chan.name ?? "", group: chan.type === 3, guild, guildName: guild ? (P.g.getGuild(guild)?.name ?? "") : "",
            message: { content: x.content ?? "", author: who(x.author), mentions: (x.mentions ?? []).map(who), attachments: (x.attachments ?? []).map(() => 1), sticker_items: (x.sticker_items ?? []).map(() => 1) } });
          if (n.q.length > 50) n.q.shift();
          window.__phosphorNudge?.("");
        };
        const on = (e) => { try { hear(e); } catch {} };
        n.stop = () => { F.unsubscribe("MESSAGE_CREATE", on); if (P.n === n) P.n = null; };
        F.subscribe("MESSAGE_CREATE", on);
        P.n = n;
      }
      P.n.want = WANT; P.n.at = Date.now();
      P.n.q = P.n.q.filter((x) => x.seq > ACK);
      out.msgs = P.n.q.slice();
    }
  } catch (e) { out.error2 = String(e); }
  return out;
} catch (e) { try { window.__phosphor?.n?.stop(); } catch {} window.__phosphor = {}; return { ok: false, error: String(e) }; } })()"#;

#[cfg(not(unix))]
async fn vesktop_run(_shortcut: &str) -> Result<()> {
    bail!("Vesktop control is Linux and macOS only for now")
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Discord {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    fn set_link(&self, link: Link) {
        let mut st = self.st.lock();
        if st.link != link {
            st.link = link;
            drop(st);
            self.emit();
        }
    }

    async fn request(&self, cmd: &str, args: Value, evt: Option<&str>, wait: Duration) -> Result<Value> {
        let out = self.out.lock().clone().ok_or_else(|| anyhow!("Discord isn't running"))?;
        let nonce = self.nonce.fetch_add(1, Ordering::Relaxed).to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(nonce.clone(), tx);
        let mut body = json!({"cmd": cmd, "args": args, "nonce": nonce});
        if let Some(e) = evt {
            body["evt"] = json!(e);
        }
        let _ = out.send(encode(1, &body));
        let r = tokio::time::timeout(wait, rx).await;
        self.pending.lock().remove(&nonce);
        match r {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(anyhow!(e)),
            _ => Err(anyhow!("Discord did not answer")),
        }
    }

    async fn cmd(&self, cmd: &str, args: Value) -> Result<Value> {
        self.request(cmd, args, None, Duration::from_secs(5)).await
    }

    fn ready(&self) -> Result<()> {
        match &self.st.lock().link {
            Link::Ready => Ok(()),
            Link::Offline => bail!("Discord isn't running"),
            Link::Setup => bail!("Set up Discord first: Settings → Plugins → Discord"),
            Link::Authorizing => bail!("Approve Phosphor in the Discord window first"),
            Link::Denied(why) => bail!("Discord: {why}"),
            Link::SignIn => bail!("Discord: press again to sign in"),
        }
    }

    /// For key presses: when sign-in failed or is waiting, a press (re)opens the Authorize window.
    fn ready_or_sign_in(&self, ctx: &Ctx) -> Result<bool> {
        let link = self.st.lock().link.clone();
        match link {
            Link::Denied(_) | Link::SignIn => {
                self.may_ask.store(true, Ordering::Relaxed);
                self.retry.notify_one();
                ctx.toast("Discord: check the Discord app and click Authorize", "info");
                Ok(false)
            }
            _ => self.ready().map(|_| true),
        }
    }

    // ───────────── sign-in ─────────────

    async fn token_request(&self, pairs: &[(&str, &str)]) -> Result<()> {
        let r = self.api.http().post("https://discord.com/api/oauth2/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form(pairs)).send().await.context("can't reach discord.com")?;
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let why = v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("sign-in failed").to_string();
            bail!("{why} (HTTP {})", status.as_u16());
        }
        let token = v["access_token"].as_str().ok_or_else(|| anyhow!("no token in Discord's answer"))?;
        let s = &self.api.storage;
        s.set("access_token", json!(token));
        s.set("refresh_token", v["refresh_token"].clone());
        s.set("expires_at", json!(now() + v["expires_in"].as_i64().unwrap_or(604_800)));
        if let Some(scope) = v["scope"].as_str() {
            s.set("scope", json!(scope));
        }
        s.set("client_id", json!(pairs.iter().find(|p| p.0 == "client_id").map(|p| p.1)));
        Ok(())
    }

    /// Signs in: the saved token, else a refreshed one, else Discord's "Authorize" window.
    async fn sign_in(&self, client_id: &str, secret: &str) -> Result<()> {
        let s = &self.api.storage;
        if s.get("client_id").as_str() != Some(client_id) {
            for k in ["access_token", "refresh_token", "expires_at", "scope", "asked_notify"] {
                s.set(k, Value::Null);
            }
        }
        // signed in before message alerts were turned on: ask for those too, once. If that's turned
        // down, the mute keys carry on with the sign-in they have.
        let signed_in_before = s.get("refresh_token").is_string();
        if signed_in_before && self.wants_messages() && !self.may_read() && s.get("asked_notify") != json!(true) && self.may_ask.swap(false, Ordering::Relaxed) {
            s.set("asked_notify", json!(true));
            match self.authorize(client_id, secret).await {
                Ok(()) => return Ok(()),
                Err(e) => self.api.notify(&format!("Discord: no message alerts ({e:#})"), "error"),
            }
        }
        let fresh = s.get("expires_at").as_i64().is_some_and(|t| t > now() + 3600);
        if let (Some(tok), true) = (s.get("access_token").as_str().map(String::from), fresh)
            && let Ok(v) = self.cmd("AUTHENTICATE", json!({"access_token": tok})).await {
                return self.signed_in(&v);
            }
        if let Some(rt) = s.get("refresh_token").as_str().map(String::from) {
            let r = self.token_request(&[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", client_id), ("client_secret", secret)]).await;
            if r.is_ok() {
                let tok = s.get("access_token").as_str().unwrap_or("").to_string();
                if let Ok(v) = self.cmd("AUTHENTICATE", json!({"access_token": tok})).await {
                    return self.signed_in(&v);
                }
            }
        }
        // ask in Discord (a window pops up there), but only once unless the user asks again
        if !self.may_ask.swap(false, Ordering::Relaxed) {
            return Err(NeedsSignIn.into());
        }
        self.authorize(client_id, secret).await
    }

    fn wants_messages(&self) -> bool {
        !messages::wanted(&self.api.settings()).is_null()
    }

    /// Discord's "Authorize" window, and signing in with what it gives.
    async fn authorize(&self, client_id: &str, secret: &str) -> Result<()> {
        let s = &self.api.storage;
        let messages = self.wants_messages();
        self.set_link(Link::Authorizing);
        self.api.notify(if messages { "Discord: click Authorize in the Discord window to let Phosphor control your mic and see notifications." }
                        else { "Discord: click Authorize in the Discord window to let Phosphor control your mic." }, "info");
        let mut scopes = SCOPES.to_vec();
        if messages {
            scopes.push(NOTIFY_SCOPE);
        }
        let mut args = json!({"client_id": client_id, "scopes": scopes});
        if s.get("send_redirect") == json!(true) {
            args["redirect_uri"] = json!("http://localhost"); // Discord asked for it last time
        }
        let v = match self.request("AUTHORIZE", args, None, Duration::from_secs(120)).await {
            Ok(v) => v,
            Err(e) => {
                if e.to_string().contains("redirect_uri") {
                    s.set("send_redirect", json!(true));
                }
                bail!("{}", explain(&e.to_string()));
            }
        };
        let code = v["code"].as_str().ok_or_else(|| anyhow!("Discord sent no code"))?;
        let base = [("grant_type", "authorization_code"), ("code", code), ("client_id", client_id), ("client_secret", secret)];
        let mut with = base.to_vec();
        with.push(("redirect_uri", "http://localhost"));
        // with the redirect URL first if Discord wanted it for Authorize, else without it first
        let (first, second): (Form, Form) = if s.get("send_redirect") == json!(true) { (&with, &base) } else { (&base, &with) };
        if let Err(e) = self.token_request(first).await {
            self.token_request(second).await.map_err(|e2| anyhow!("{}", explain(&format!("{e2} (first try: {e})"))))?;
        }
        let tok = s.get("access_token").as_str().unwrap_or("").to_string();
        let v = self.cmd("AUTHENTICATE", json!({"access_token": tok})).await?;
        self.signed_in(&v)
    }

    fn signed_in(&self, v: &Value) -> Result<()> {
        self.st.lock().me = v["user"]["id"].as_str().unwrap_or("").to_string();
        Ok(())
    }

    // ───────────── voice state ─────────────

    fn apply_voice(&self, d: &Value) {
        let mut st = self.st.lock();
        if let Some(m) = d["mute"].as_bool() {
            st.mute = m;
        }
        if let Some(m) = d["deaf"].as_bool() {
            st.deaf = m;
        }
    }

    /// Follow the voice channel we're in, so we hear who's speaking in it.
    async fn follow_channel(&self, channel: Option<String>, name: String) {
        let old = {
            let mut st = self.st.lock();
            if st.channel == channel {
                st.channel_name = name;
                drop(st);
                self.emit();
                return;
            }
            st.speaking.clear();
            st.channel_name = name;
            std::mem::replace(&mut st.channel, channel.clone())
        };
        self.emit();
        if let Some(old) = old {
            for e in ["SPEAKING_START", "SPEAKING_STOP"] {
                let _ = self.request("UNSUBSCRIBE", json!({"channel_id": old}), Some(e), Duration::from_secs(3)).await;
            }
        }
        if let Some(ch) = channel {
            for e in ["SPEAKING_START", "SPEAKING_STOP"] {
                let _ = self.request("SUBSCRIBE", json!({"channel_id": ch}), Some(e), Duration::from_secs(3)).await;
            }
        }
    }

    async fn after_sign_in(self: Arc<Self>) -> Result<()> {
        let v = self.cmd("GET_VOICE_SETTINGS", json!({})).await?;
        self.apply_voice(&v);
        self.request("SUBSCRIBE", json!({}), Some("VOICE_SETTINGS_UPDATE"), Duration::from_secs(5)).await?;
        let _ = self.request("SUBSCRIBE", json!({}), Some("VOICE_CHANNEL_SELECT"), Duration::from_secs(5)).await;
        if self.wants_messages() && let Err(e) = self.request("SUBSCRIBE", json!({}), Some("NOTIFICATION_CREATE"), Duration::from_secs(5)).await {
            tracing::warn!("Discord message alerts: {e:#}");
        }
        self.set_link(Link::Ready);
        if let Ok(ch) = self.cmd("GET_SELECTED_VOICE_CHANNEL", json!({})).await {
            let id = ch["id"].as_str().map(String::from);
            self.follow_channel(id, ch["name"].as_str().unwrap_or("").to_string()).await;
        }
        tracing::info!("Discord connected");
        Ok(())
    }

    fn on_event(self: &Arc<Self>, evt: &str, d: &Value) {
        match evt {
            "VOICE_SETTINGS_UPDATE" => self.apply_voice(d),
            "SPEAKING_START" | "SPEAKING_STOP" => {
                let uid = d["user_id"].as_str().unwrap_or("").to_string();
                let mut st = self.st.lock();
                if evt == "SPEAKING_START" { st.speaking.insert(uid); } else { st.speaking.remove(&uid); }
            }
            "NOTIFICATION_CREATE" => {
                tokio::spawn(self.clone().from_discord(d.clone()));
                return;
            }
            "VOICE_CHANNEL_SELECT" => {
                let me = self.clone();
                let id = d["channel_id"].as_str().map(String::from);
                tokio::spawn(async move {
                    // the event has no channel name: look it up
                    let name = match &id {
                        Some(c) => me.cmd("GET_CHANNEL", json!({"channel_id": c})).await.ok()
                            .and_then(|v| v["name"].as_str().map(String::from)).unwrap_or_default(),
                        None => String::new(),
                    };
                    me.follow_channel(id, name).await;
                });
                return;
            }
            _ => return,
        }
        self.emit();
    }

    // ───────────── connection ─────────────

    async fn connection(self: Arc<Self>) {
        loop {
            let s = self.api.settings();
            let client = s["client"].as_str().unwrap_or("auto").to_string();
            let auto = client == "auto";
            if client != "discord" {
                if vesktop_socket().await.is_some() {
                    tracing::info!("Discord: using Vesktop");
                    self.st.lock().vesktop = true;
                    self.set_link(Link::Ready);
                    self.emit();
                    let port = phosphor_sdk::num(&s["vesktop_port"]).unwrap_or(9223.0) as u16;
                    let mut live = tokio::task::JoinSet::new(); // ends with this task too, when the settings change
                    live.spawn(self.clone().vesktop_live(port));
                    while vesktop_socket().await.is_some() {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                    drop(live);
                    tracing::info!("Vesktop closed");
                    {
                        let mut st = self.st.lock();
                        st.vesktop = false;
                        st.vesktop_live = false;
                        st.channel = None;
                        st.speaking.clear();
                    }
                    self.set_link(Link::Offline);
                    continue;
                }
                if !auto {
                    self.set_link(Link::Offline); // waiting for Vesktop to start
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }
            }
            self.st.lock().vesktop = false;
            let client_id = s["client_id"].as_str().unwrap_or("").trim().to_string();
            let secret = s["client_secret"].as_str().unwrap_or("").trim().to_string();
            // in Automatic mode keep looking for Vesktop meanwhile
            let wait_for_settings = || async move {
                if auto { tokio::time::sleep(Duration::from_secs(3)).await } else { std::future::pending::<()>().await }
            };
            if client_id.is_empty() || secret.is_empty() {
                // Automatic with no Discord app details: probably a Vesktop user whose Vesktop is closed
                self.set_link(if auto { Link::Offline } else { Link::Setup });
                wait_for_settings().await;
                continue;
            }
            if let Err(e) = check_credentials(&client_id, &secret) {
                let msg = format!("{e:#}");
                if self.st.lock().link != Link::Denied(msg.clone()) {
                    tracing::warn!("Discord settings: {msg}");
                    self.api.notify(&format!("Discord: {msg}"), "error");
                }
                self.set_link(Link::Denied(msg));
                wait_for_settings().await;
                continue;
            }
            if let Err(e) = self.clone().session(&client_id, &secret).await {
                *self.out.lock() = None;
                self.pending.lock().clear();
                if e.downcast_ref::<NeedsSignIn>().is_some() {
                    // keep showing why the last try failed, if it did
                    if !matches!(self.st.lock().link, Link::Denied(_)) {
                        self.set_link(Link::SignIn);
                    }
                } else {
                    let msg = format!("{e:#}");
                    tracing::warn!("Discord sign-in failed: {msg}");
                    if self.st.lock().link != Link::Denied(msg.clone()) {
                        self.api.notify(&format!("Discord: {msg}"), "error");
                    }
                    self.set_link(Link::Denied(msg));
                }
                // never reopen the Authorize window by ourselves: wait for a key press (or new settings).
                // Checking again now and then is safe (it won't ask), and notices Vesktop starting.
                tokio::select! {
                    _ = self.retry.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                }
                continue;
            }
            *self.out.lock() = None;
            self.pending.lock().clear();
            {
                let mut st = self.st.lock();
                st.channel = None;
                st.speaking.clear();
            }
            self.set_link(Link::Offline);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    #[cfg(unix)]
    async fn session(self: Arc<Self>, client_id: &str, secret: &str) -> Result<()> {
        let mut stream = None;
        for p in socket_paths() {
            if let Ok(s) = tokio::net::UnixStream::connect(&p).await {
                tracing::debug!("Discord socket {}", p.display());
                stream = Some(s);
                break;
            }
        }
        let Some(stream) = stream else { return Ok(()) }; // not running: try again later
        let (mut rd, mut wr) = stream.into_split();
        wr.write_all(&encode(0, &json!({"v": 1, "client_id": client_id}))).await?;
        let (op, first) = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut rd)).await.map_err(|_| anyhow!("Discord did not answer"))??;
        if op == 2 || first["evt"] == "ERROR" {
            let why = first["message"].as_str().or(first["data"]["message"].as_str()).unwrap_or("refused").to_string();
            bail!("Discord refused the connection: {why}. Is the Client ID right?");
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        *self.out.lock() = Some(tx.clone());
        let writer = tokio::spawn(async move {
            while let Some(b) = rx.recv().await {
                if wr.write_all(&b).await.is_err() {
                    break;
                }
            }
        });
        let me = self.clone();
        let reader = tokio::spawn(async move {
            while let Ok((op, m)) = read_frame(&mut rd).await {
                match op {
                    1 => {
                        if let Some(n) = m["nonce"].as_str()
                            && let Some(tx) = me.pending.lock().remove(n) {
                                let _ = tx.send(if m["evt"] == "ERROR" {
                                    Err(m["data"]["message"].as_str().unwrap_or("Discord error").to_string())
                                } else {
                                    Ok(m["data"].clone())
                                });
                                continue;
                            }
                        if m["cmd"] == "DISPATCH" {
                            me.on_event(m["evt"].as_str().unwrap_or(""), &m["data"]);
                        }
                    }
                    3 => {
                        if let Some(o) = me.out.lock().as_ref() {
                            let _ = o.send(encode(4, &m));
                        }
                    }
                    2 => break,
                    _ => {}
                }
            }
        });
        let r = async {
            self.sign_in(client_id, secret).await?;
            self.clone().after_sign_in().await
        }.await;
        if r.is_ok() {
            let _ = reader.await; // until Discord closes
        } else {
            reader.abort();
        }
        writer.abort();
        r
    }

    #[cfg(not(unix))]
    async fn session(self: Arc<Self>, _client_id: &str, _secret: &str) -> Result<()> {
        self.set_link(Link::Denied("Discord control is Linux and macOS only for now".into()));
        std::future::pending::<()>().await;
        Ok(())
    }

    /// Repaint a key whenever Discord changes, until the key goes away.
    /// Keeps reading Vesktop's state through its debug port, while Vesktop runs.
    async fn vesktop_live(self: Arc<Self>, port: u16) {
        if port == 0 {
            return;
        }
        let mut said = false;
        loop {
            let r = self.clone().devtools_session(port, &mut said).await;
            if let Err(e) = r {
                tracing::debug!("Vesktop live status: {e:#}");
            }
            if std::mem::replace(&mut self.st.lock().vesktop_live, false) {
                tracing::info!("Vesktop live status lost");
                self.emit();
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    async fn devtools_session(self: Arc<Self>, port: u16, said: &mut bool) -> Result<()> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let list: Value = self.api.http().get(format!("http://127.0.0.1:{port}/json/list")).timeout(Duration::from_secs(2))
            .send().await?.json().await?;
        let target = list.as_array().into_iter().flatten()
            .find(|t| t["type"] == "page" && t["url"].as_str().is_some_and(|u| u.starts_with("https://discord.com/") || u.contains(".discord.com/")))
            .ok_or_else(|| anyhow!("no Discord window behind port {port}"))?;
        let url = target["webSocketDebuggerUrl"].as_str().ok_or_else(|| anyhow!("the Discord window is already being debugged"))?;
        let (ws, _) = tokio_tungstenite::connect_async(url).await?;
        let (mut tx, mut rx) = ws.split();
        let mut id = 1u64;
        tx.send(Message::text(json!({"id": id, "method": "Runtime.addBinding", "params": {"name": NUDGE}}).to_string())).await?;
        loop {
            id += 1;
            let mut nudged = false;
            let want = messages::wanted(&self.api.settings());
            let servers = self.servers.lock().as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(60));
            let js = VESKTOP_STATE_JS.replace("__WANT__", &want.to_string()).replace("__SERVERS__", &servers.to_string())
                .replace("__ACK__", &messages::received().to_string());
            let req = json!({"id": id, "method": "Runtime.evaluate", "params": {"expression": js, "returnByValue": true}});
            tx.send(Message::text(req.to_string())).await?;
            let reply = tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(m) = rx.next().await {
                    if let Message::Text(t) = m? {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap_or(Value::Null);
                        if v["id"] == json!(id) {
                            return Ok(v);
                        }
                        nudged |= v["method"] == "Runtime.bindingCalled";
                    }
                }
                Err(anyhow!("Vesktop closed the debug connection"))
            }).await.map_err(|_| anyhow!("Vesktop did not answer"))??;
            let r = &reply["result"]["result"]["value"];
            if r["ok"] == true {
                if !*said {
                    tracing::info!("Vesktop live status connected (port {port})");
                    *said = true;
                }
                let changed = {
                    let mut st = self.st.lock();
                    let speaking: HashSet<String> = r["speaking"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
                    let channel = r["channel"].as_str().map(String::from);
                    let name = r["name"].as_str().unwrap_or("").to_string();
                    let me = r["me"].as_str().unwrap_or("").to_string();
                    let (mute, deaf) = (r["mute"] == true, r["deaf"] == true);
                    let changed = !st.vesktop_live || st.mute != mute || st.deaf != deaf || st.channel != channel
                        || st.channel_name != name || st.speaking != speaking || st.me != me;
                    (st.vesktop_live, st.mute, st.deaf, st.channel, st.channel_name, st.speaking, st.me) = (true, mute, deaf, channel, name, speaking, me);
                    changed
                };
                if changed {
                    self.emit();
                }
                self.from_vesktop(r, r["me"].as_str().unwrap_or(""));
            } else {
                // Discord is still loading, or a store wasn't found
                tracing::debug!("Vesktop live status: {}", r["error"].as_str().or(reply["result"]["exceptionDetails"]["text"].as_str()).unwrap_or("no answer"));
                if std::mem::replace(&mut self.st.lock().vesktop_live, false) {
                    self.emit();
                }
            }
            // who's talking changes fast: read it often only while a deck shows a Discord key
            let quick = self.api.status().watched && self.api.any_mounted();
            let pause = tokio::time::sleep(Duration::from_millis(if quick { 200 } else if want.is_null() { 2000 } else { 1000 }));
            tokio::pin!(pause);
            while !nudged {
                tokio::select! {
                    _ = &mut pause => break,
                    m = rx.next() => match m {
                        Some(Ok(Message::Text(t))) => nudged = serde_json::from_str::<Value>(t.as_str()).is_ok_and(|v| v["method"] == "Runtime.bindingCalled"),
                        Some(Ok(_)) => {}
                        _ => bail!("Vesktop closed the debug connection"),
                    },
                }
            }
        }
    }

    /// `vesktop`: how the key looks with Vesktop, which can't report mute / call state.
    async fn watch(&self, ctx: &Ctx, vesktop: Value, paint: impl Fn(&State) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            let patch = {
                let st = self.st.lock();
                let off = |sub: &str| json!({"active": null, "alert": null, "led": null, "sub": sub});
                match &st.link {
                    Link::Ready if st.vesktop && !st.vesktop_live => vesktop.clone(),
                    Link::Ready => paint(&st),
                    Link::Offline => off("OFFLINE"),
                    Link::Setup => off("SET UP"),
                    Link::Authorizing => off("AUTHORIZE"),
                    Link::Denied(_) => off("NO ACCESS"),
                    Link::SignIn => off("SIGN IN"),
                }
            };
            ctx.set(patch);
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Vesktop only has toggle shortcuts. "Turn on" / "Turn off" work when we know the current state
/// (live status): toggle only if it isn't already that way.
async fn vesktop_toggle(ctx: &Ctx, shortcut: &str, current: Option<bool>) -> Result<()> {
    let want = match ctx.str("mode").as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    match (want, current) {
        (None, _) => vesktop_run(shortcut).await,
        (Some(w), Some(c)) if w == c => Ok(()),
        (Some(_), Some(_)) => vesktop_run(shortcut).await,
        (Some(_), None) => bail!("With Vesktop, “Turn on” / “Turn off” need live status (see Settings → Plugins → Discord). Or set “Do” to Toggle."),
    }
}

fn opt(b: bool) -> Value {
    if b { json!(true) } else { Value::Null }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let dc = Arc::new(Discord { api: api.clone(), st: Mutex::default(), out: Mutex::new(None), pending: Mutex::default(), nonce: AtomicU64::new(1), changed: tx,
        may_ask: std::sync::atomic::AtomicBool::new(true), retry: tokio::sync::Notify::new(), servers: Mutex::default() });
    {
        let (d, mut rx) = (dc.clone(), api.watch_settings());
        api.task(async move {
            loop {
                let conn = tokio::spawn(d.clone().connection());
                let _ = rx.changed().await;
                conn.abort(); // settings changed: start over with the new ones
                d.may_ask.store(true, Ordering::Relaxed); // new settings may ask once more
                d.api.storage.set("asked_notify", Value::Null);
                *d.out.lock() = None;
                d.set_link(Link::Offline);
            }
        });
    }
    let d = dc.clone();
    api.route("message-alerts", move |_q: HashMap<String, String>| {
        let v = messages::rules(&d.api.settings());
        async move { Ok(RouteResponse::json(&v)) }
    });
    let d = dc.clone();
    api.route("servers", move |_q: HashMap<String, String>| {
        let d = d.clone();
        async move { Ok(RouteResponse::json(&d.servers_json().await)) }
    });
    let c = |x: &Arc<Discord>| x.clone();
    let (m1, m2, d1, d2, v1, v2) = (c(&dc), c(&dc), c(&dc), c(&dc), c(&dc), c(&dc));
    let mode = json!([{"key": "mode", "label": "Do", "type": "select", "default": "toggle",
                       "options": [{"value": "toggle", "label": "Toggle"}, {"value": "on", "label": "Turn on"}, {"value": "off", "label": "Turn off"}]}]);
    let want = |ctx: &Ctx, cur: bool| match ctx.str("mode").as_str() { "on" => true, "off" => false, _ => !cur };
    vec![
        Action::new("mute", "Discord Mute").icon("i:mic").desc("Mutes your mic in Discord. Red while muted; a green light blinks while you're speaking.")
            .fields(mode.clone())
            .on_press(move |ctx| {
                let d = m1.clone();
                async move {
                    if !d.ready_or_sign_in(&ctx)? {
                        return Ok(()); // opened the Authorize window instead
                    }
                    if d.st.lock().vesktop {
                        let cur = { let st = d.st.lock(); st.vesktop_live.then_some(st.mute) };
                        return vesktop_toggle(&ctx, "toggleMute", cur).await;
                    }
                    let on = want(&ctx, d.st.lock().mute);
                    let v = d.cmd("SET_VOICE_SETTINGS", json!({"mute": on})).await?;
                    d.apply_voice(&v);
                    d.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let d = m2.clone();
                async move {
                    d.watch(&ctx, json!({"icon": "i:mic", "alert": null, "active": null, "led": null, "sub": null}), |st| {
                        let muted = st.mute || st.deaf;
                        let talking = !muted && !st.me.is_empty() && st.speaking.contains(&st.me);
                        json!({"icon": if muted { "i:mic-off" } else { "i:mic" }, "alert": opt(muted),
                               "sub": if st.deaf { json!("DEAF") } else if st.mute { json!("MUTED") } else { json!("LIVE") },
                               "led": if talking { json!("green") } else { Value::Null }})
                    }).await
                }
            }),
        Action::new("deafen", "Discord Deafen").icon("i:headphones").desc("Deafens you in Discord (you can't hear or be heard). Red while deafened.")
            .fields(mode)
            .on_press(move |ctx| {
                let d = d1.clone();
                async move {
                    if !d.ready_or_sign_in(&ctx)? {
                        return Ok(()); // opened the Authorize window instead
                    }
                    if d.st.lock().vesktop {
                        let cur = { let st = d.st.lock(); st.vesktop_live.then_some(st.deaf) };
                        return vesktop_toggle(&ctx, "toggleDeafen", cur).await;
                    }
                    let on = want(&ctx, d.st.lock().deaf);
                    let v = d.cmd("SET_VOICE_SETTINGS", json!({"deaf": on})).await?;
                    d.apply_voice(&v);
                    d.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let d = d2.clone();
                async move {
                    d.watch(&ctx, json!({"icon": "i:headphones", "alert": null, "led": null, "sub": null}), |st| json!({"alert": opt(st.deaf), "icon": if st.deaf { "i:headphones-off" } else { "i:headphones" },
                                              "sub": if st.deaf { json!("DEAF") } else { Value::Null }, "led": null})).await
                }
            }),
        Action::new("vesktop", "Vesktop Shortcut").icon("i:keyboard")
            .desc("Runs one of Vesktop's shortcuts: camera, streamer mode, push-to-talk / voice activity and more. (Vesktop only)")
            .fields(json!([{"key": "shortcut", "label": "Shortcut", "type": "select", "default": "toggleCamera",
                "options": VESKTOP_SHORTCUTS.iter().map(|(v, l)| json!({"value": v, "label": l})).collect::<Vec<_>>()}]))
            .on_press(|ctx| async move { vesktop_run(&ctx.str("shortcut")).await }),
        Action::new("voice", "Discord Call").icon("i:phone")
            .desc("Shows the voice channel you're in and how many people are talking. Press to leave the call.")
            .on_press(move |ctx| {
                let d = v1.clone();
                async move {
                    if !d.ready_or_sign_in(&ctx)? {
                        return Ok(()); // opened the Authorize window instead
                    }
                    if d.st.lock().vesktop {
                        return vesktop_run("disconnectFromVoiceChannel").await;
                    }
                    if d.st.lock().channel.is_none() {
                        bail!("You're not in a voice channel");
                    }
                    d.cmd("SELECT_VOICE_CHANNEL", json!({"channel_id": null, "force": true})).await?;
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let d = v2.clone();
                async move {
                    d.watch(&ctx, json!({"title": null, "active": null, "led": null, "sub": "HANG UP"}), |st| match &st.channel {
                        None => json!({"title": null, "active": null, "led": null, "sub": "NO CALL"}),
                        Some(_) => {
                            let n = st.speaking.len();
                            json!({"title": if st.channel_name.is_empty() { Value::Null } else { json!(st.channel_name) },
                                   "active": true, "led": if n > 0 { json!("green") } else { Value::Null },
                                   "sub": if n > 0 { format!("{n} TALKING") } else { "IN CALL".into() }})
                        }
                    }).await
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_round_trip() {
        let b = encode(1, &json!({"cmd": "GET_VOICE_SETTINGS", "nonce": "7"}));
        assert_eq!(u32::from_le_bytes(b[..4].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize, b.len() - 8);
        let (op, v) = read_frame(&mut &b[..]).await.unwrap();
        assert_eq!((op, v["nonce"].as_str()), (1, Some("7")));
        assert_eq!(form(&[("a", "b c"), ("x", "&")]), "a=b+c&x=%26");
    }
}
