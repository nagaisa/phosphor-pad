//! YouTube Music (in the browser): like / dislike, shuffle, repeat, volume and "up next", with live state.
//!
//! The browser can't be reached from outside, so a small userscript (Tampermonkey / Violentmonkey) runs in
//! the music.youtube.com tab and talks to Phosphor: it posts what the player shows, and long-polls for
//! commands. It uses public routes (no PIN, since the script can't log in) guarded by a secret token that
//! is baked into the script, which you can only download from a deck that's signed in.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

const SCRIPT_VERSION: &str = "1.1.0";
const ONLINE_FOR: Duration = Duration::from_secs(40); // no word from the tab for this long: offline
const POLL_HOLD: Duration = Duration::from_secs(25);

struct Yt {
    api: Arc<PluginApi>,
    token: String,
    state: Mutex<Value>,
    tab: Mutex<Option<(String, Instant)>>, // the tab we follow, and when it last spoke
    cmds: Mutex<VecDeque<Value>>,
    wake: Notify,
    changed: watch::Sender<u64>,
}

fn reply(status: u16, v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Yt {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
        self.share();
    }
    /// What's playing, for the media plugin's Now Playing keys (browsers often leave out the artist): title,
    /// artist, album, art, playing, duration, position, and `at` (ms since 1970, when the position was read).
    /// Null while no tab is connected.
    fn share(&self) {
        let st = self.state.lock().clone();
        let on = self.online() && st["title"].as_str().is_some_and(|t| !t.is_empty());
        self.api.publish("now", if on { st } else { Value::Null });
    }
    fn ok_token(&self, q: &HashMap<String, String>) -> bool {
        q.get("t").is_some_and(|t| ct_eq(t, &self.token))
    }
    fn online(&self) -> bool {
        self.tab.lock().as_ref().is_some_and(|(_, at)| at.elapsed() < ONLINE_FOR)
    }

    /// A tab reported its player. With several YouTube Music tabs, follow the one that's playing.
    fn report(&self, tab: &str, st: Value) {
        {
            let mut cur = self.tab.lock();
            let ours = cur.as_ref().is_none_or(|(id, at)| id == tab || at.elapsed() > ONLINE_FOR);
            let takes_over = st["playing"] == true && self.state.lock()["playing"] != true;
            if !ours && !takes_over {
                return;
            }
            *cur = Some((tab.to_string(), Instant::now()));
        }
        let mut st = st;
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        st["at"] = json!(now_ms);
        let same = |a: &Value, b: &Value| {
            let strip = |v: &Value| { let mut v = v.clone(); if let Some(o) = v.as_object_mut() { o.remove("at"); } v };
            strip(a) == strip(b)
        };
        let changed = !same(&self.state.lock(), &st);
        *self.state.lock() = st;
        if changed {
            self.emit();
        }
    }

    fn send(&self, cmd: Value) -> Result<()> {
        if !self.online() {
            bail!("YouTube Music isn't connected. Open music.youtube.com in your browser with the Phosphor userscript (Settings → Plugins → YouTube Music).");
        }
        let mut q = self.cmds.lock();
        q.push_back(cmd);
        while q.len() > 20 {
            q.pop_front();
        }
        drop(q);
        self.wake.notify_one();
        Ok(())
    }

    /// The tab asks for commands; held open until there are some (or a while passes).
    async fn poll(&self, tab: &str) -> Value {
        let follows = |me: &Yt| me.tab.lock().as_ref().is_none_or(|(id, at)| id == tab || at.elapsed() > ONLINE_FOR);
        let deadline = tokio::time::Instant::now() + POLL_HOLD;
        loop {
            if follows(self) {
                if let Some((id, at)) = self.tab.lock().as_mut()
                    && id == tab {
                        *at = Instant::now();
                    }
                let cmds: Vec<Value> = self.cmds.lock().drain(..).collect();
                if !cmds.is_empty() {
                    return json!({"cmds": cmds});
                }
            }
            if tokio::time::timeout_at(deadline, self.wake.notified()).await.is_err() {
                return json!({"cmds": []});
            }
        }
    }

    fn script(&self) -> String {
        let base = format!("http://127.0.0.1:{}", self.api.port);
        USERSCRIPT.replace("__BASE__", &base).replace("__TOKEN__", &self.token).replace("__VERSION__", SCRIPT_VERSION)
    }

    /// Repaint a key whenever the player changes (or goes offline), until the key goes away.
    async fn follow(&self, ctx: &Ctx, paint: impl Fn(&Value) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            let patch = if self.online() {
                paint(&self.state.lock())
            } else {
                json!({"active": null, "alert": null, "sub": "OFFLINE", "value": null})
            };
            ctx.set(patch);
            tokio::select! {
                r = rx.changed() => if r.is_err() { return Ok(()) },
                _ = tokio::time::sleep(Duration::from_secs(10)) => {} // notice when the tab goes quiet
            }
        }
    }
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
    let yt = Arc::new(Yt { api: api.clone(), token, state: Mutex::new(json!({})), tab: Mutex::new(None), cmds: Mutex::default(), wake: Notify::new(), changed: tx });
    {
        // the tab went quiet
        let y = yt.clone();
        api.task(async move {
            let mut was = false;
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if std::mem::replace(&mut was, y.online()) != was {
                    y.share();
                }
            }
        });
    }

    // for the settings page (signed in): the install link and whether a tab is connected
    let y = yt.clone();
    api.route("install", move |_q: HashMap<String, String>| {
        let y = y.clone();
        async move {
            let st = y.state.lock().clone();
            let status = if y.online() {
                format!("Connected{}", st["title"].as_str().filter(|t| !t.is_empty()).map(|t| format!(": {t}")).unwrap_or_default())
            } else {
                "Not connected: install the script, then open or reload music.youtube.com".into()
            };
            reply(200, &json!({"href": format!("/pub/ytmusic/phosphor-ytmusic.user.js?t={}", y.token), "label": "Install the userscript",
                               "status": status, "ok": y.online()}))
        }
    });
    // the userscript itself (the token is the key to get it)
    let y = yt.clone();
    api.public_route("phosphor-ytmusic.user.js", move |q, _b| {
        let y = y.clone();
        async move {
            if !y.ok_token(&q) {
                return reply(403, &json!({"error": "bad token"}));
            }
            Ok(RouteResponse { status: 200, content_type: "text/javascript; charset=utf-8".into(), body: y.script().into_bytes(), cache: None })
        }
    });
    let y = yt.clone();
    api.public_route("state", move |q, body| {
        let y = y.clone();
        async move {
            if !y.ok_token(&q) {
                return reply(403, &json!({"error": "bad token"}));
            }
            let st: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if !st.is_object() {
                return reply(400, &json!({"error": "expected JSON"}));
            }
            y.report(q.get("tab").map(String::as_str).unwrap_or(""), st);
            reply(200, &json!({"ok": true}))
        }
    });
    let y = yt.clone();
    api.public_route("poll", move |q, _b| {
        let y = y.clone();
        async move {
            if !y.ok_token(&q) {
                return reply(403, &json!({"error": "bad token"}));
            }
            let v = y.poll(q.get("tab").map(String::as_str).unwrap_or("")).await;
            reply(200, &v)
        }
    });

    let simple = |id: &'static str, name: &'static str, icon: &'static str, desc: &'static str, cmd: &'static str, paint: fn(&Value) -> Value, yt: &Arc<Yt>| {
        let (y1, y2) = (yt.clone(), yt.clone());
        Action::new(id, name).icon(icon).desc(desc)
            .on_press(move |_ctx| {
                let y = y1.clone();
                async move { y.send(json!({"cmd": cmd})) }
            })
            .on_mount(move |ctx| {
                let y = y2.clone();
                async move { y.follow(&ctx, paint).await }
            })
    };
    let (yv1, yv2, yn1, yn2) = (yt.clone(), yt.clone(), yt.clone(), yt.clone());
    vec![
        simple("like", "Like", "i:thumbs-up", "Likes the song (press again to remove the like). Lit while liked.", "like",
            |st| json!({"active": if st["like"] == "LIKE" { json!(true) } else { Value::Null }, "sub": if st["like"] == "LIKE" { json!("LIKED") } else { Value::Null }}), &yt),
        simple("dislike", "Dislike", "i:thumbs-down", "Dislikes the song (press again to undo). Lit while disliked.", "dislike",
            |st| json!({"active": if st["like"] == "DISLIKE" { json!(true) } else { Value::Null }, "sub": Value::Null}), &yt),
        simple("shuffle", "Shuffle", "i:shuffle", "Turns shuffle on or off. Lit while on.", "shuffle",
            |st| json!({"active": if st["shuffle"] == true { json!(true) } else { Value::Null }, "sub": if st["shuffle"] == true { "ON" } else { "OFF" }}), &yt),
        simple("repeat", "Repeat", "i:repeat", "Steps through repeat off → all → one, like the button in YouTube Music.", "repeat",
            |st| {
                let mode = st["repeat"].as_str().unwrap_or("NONE");
                json!({"active": if mode != "NONE" { json!(true) } else { Value::Null }, "icon": if mode == "ONE" { "i:repeat-1" } else { "i:repeat" },
                       "sub": match mode { "ALL" => "ALL", "ONE" => "ONE", _ => "OFF" }})
            }, &yt),
        Action::new("volume", "YT Music Volume").icon("i:sliders").size(1, 2)
            .desc("A fader for YouTube Music's own volume (not the system volume).")
            .on_value(move |ctx| {
                let y = yv1.clone();
                async move { y.send(json!({"cmd": "volume", "value": ctx.value.unwrap_or(0.0).round()})) }
            })
            .on_mount(move |ctx| {
                let y = yv2.clone();
                async move {
                    y.follow(&ctx, |st| {
                        let v = st["volume"].as_f64().unwrap_or(0.0);
                        json!({"value": v.round(), "sub": if st["muted"] == true { json!("MUTED") } else { Value::Null }})
                    }).await
                }
            }),
        Action::new("upnext", "Up Next").icon("i:skip-forward")
            .desc("Shows the next song in the queue. Press to skip to it.")
            .on_press(move |_ctx| {
                let y = yn1.clone();
                async move { y.send(json!({"cmd": "next"})) }
            })
            .on_mount(move |ctx| {
                let y = yn2.clone();
                async move {
                    y.follow(&ctx, |st| {
                        let t = st["next"]["title"].as_str().unwrap_or("");
                        if t.is_empty() {
                            json!({"title": "Up next", "sub": "END OF QUEUE"})
                        } else {
                            json!({"title": t, "sub": st["next"]["artist"].as_str().unwrap_or("UP NEXT")})
                        }
                    }).await
                }
            }),
    ]
}

/// Runs in the music.youtube.com tab (Tampermonkey / Violentmonkey).
const USERSCRIPT: &str = r#"// ==UserScript==
// @name         Phosphor ⇄ YouTube Music
// @namespace    phosphor
// @version      __VERSION__
// @description  Lets your Phosphor deck see and control YouTube Music: like, dislike, shuffle, repeat, volume, up next.
// @match        https://music.youtube.com/*
// @grant        GM_xmlhttpRequest
// @grant        unsafeWindow
// @connect      127.0.0.1
// @connect      localhost
// @run-at       document-idle
// @noframes
// @downloadURL  __BASE__/pub/ytmusic/phosphor-ytmusic.user.js?t=__TOKEN__
// @updateURL    __BASE__/pub/ytmusic/phosphor-ytmusic.user.js?t=__TOKEN__
// ==/UserScript==
(function () {
  'use strict';
  const BASE = '__BASE__';
  const TOKEN = '__TOKEN__';
  const TAB = Math.random().toString(36).slice(2, 10);
  const page = typeof unsafeWindow !== 'undefined' ? unsafeWindow : window;
  const $ = (sel) => document.querySelector(sel);
  const first = (sels) => { for (const s of sels) { const el = $(s); if (el) return el; } return null; };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  function player() {
    const p = page.document.getElementById('movie_player');
    return p ? (p.wrappedJSObject || p) : null;
  }
  const bar = () => $('ytmusic-player-bar');

  function likeStatus() {
    const r = first(['ytmusic-player-bar #like-button-renderer', '#like-button-renderer']);
    const s = r && (r.getAttribute('like-status') || (r.wrappedJSObject || r).likeStatus);
    if (s) return String(s).toUpperCase();
    const up = likeButton('like');
    const down = likeButton('dislike');
    if (up && up.getAttribute('aria-pressed') === 'true') return 'LIKE';
    if (down && down.getAttribute('aria-pressed') === 'true') return 'DISLIKE';
    return up ? 'INDIFFERENT' : null;
  }

  // like is the button inside .like-button-wrapper, dislike the renderer's own yt-button-shape
  function likeButton(which) {
    const r = first(['ytmusic-player-bar #like-button-renderer', '#like-button-renderer']);
    if (!r) return null;
    const byLabel = [...r.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') || '').toLowerCase() === which);
    if (byLabel) return byLabel;
    return which === 'like' ? r.querySelector('.like-button-wrapper yt-button-shape button, #button-shape-like button')
      : r.querySelector(':scope > yt-button-shape button, #button-shape-dislike button');
  }

  function upNext() {
    const items = [...document.querySelectorAll('ytmusic-player-queue-item')];
    const i = items.findIndex((el) => el.hasAttribute('selected'));
    const n = i >= 0 ? items[i + 1] : null;
    if (!n) return null;
    const text = (sel) => (n.querySelector(sel)?.textContent || '').replace(/\s+/g, ' ').trim();
    return { title: text('.song-title'), artist: text('.byline') };
  }

  // What the player bar shows. Some browsers (e.g. a Firefox web app) don't pass the song details on to the
  // system, and then the page's media session can be empty too, so read the bar as well.
  function barSong() {
    const b = bar();
    if (!b) return {};
    const text = (el) => (el ? el.textContent || el.getAttribute('title') || '' : '').replace(/\s+/g, ' ').trim();
    const title = text(b.querySelector('.content-info-wrapper .title, .title.ytmusic-player-bar'));
    const byline = b.querySelector('.content-info-wrapper .byline, .byline.ytmusic-player-bar');
    let artist = ''; let album = '';
    if (byline) {
      const links = [...byline.querySelectorAll('a')];
      const artists = links.filter((a) => /channel\//.test(a.getAttribute('href') || '')).map(text).filter(Boolean);
      const alb = links.find((a) => /browse\/MPRE/.test(a.getAttribute('href') || ''));
      const parts = text(byline).split(' • ').map((x) => x.trim()).filter(Boolean);
      artist = artists.length ? artists.join(', ') : (parts[0] || '');
      album = alb ? text(alb) : (parts.length >= 3 && !/views|likes|plays/i.test(parts[1]) ? parts[1] : '');
    }
    const img = b.querySelector('.thumbnail-image-wrapper img, img.image, #song-image img');
    let art = img && img.src && !img.src.startsWith('data:') ? img.src : null;
    if (art) art = art.replace(/=w\d+-h\d+[^/?]*$/, '=w544-h544-l90-rj'); // the big version of the thumbnail
    return { title, artist, album, art };
  }

  function snapshot() {
    const v = $('video');
    const p = player();
    let md = page.navigator.mediaSession && page.navigator.mediaSession.metadata;
    const fromBar = barSong();
    if (md && (!md.title || (fromBar.title && md.title !== fromBar.title))) md = null; // stale or empty
    const mdArt = md && md.artwork && md.artwork.length ? md.artwork[md.artwork.length - 1].src : null;
    const art = mdArt || fromBar.art || null;
    let volume = null; let muted = null;
    try { if (p && p.getVolume) { volume = p.getVolume(); muted = p.isMuted(); } } catch (e) { /* page not ready */ }
    if (volume == null) { const s = $('#volume-slider'); if (s) volume = Number(s.getAttribute('value')); }
    const b = bar();
    return {
      title: (md && md.title) || fromBar.title || '', artist: (md && md.artist) || fromBar.artist || '',
      album: (md && md.album) || fromBar.album || '', art,
      playing: !!(v && !v.paused), duration: v && isFinite(v.duration) ? Math.round(v.duration) : null,
      position: v && isFinite(v.currentTime) ? Math.round(v.currentTime * 10) / 10 : null,
      like: likeStatus(),
      shuffle: b ? (b.hasAttribute('shuffle-on') || $('ytmusic-player-bar .shuffle')?.getAttribute('aria-pressed') === 'true') : null,
      repeat: b ? (b.getAttribute('repeat-mode') || 'NONE').toUpperCase() : null,
      volume, muted, next: upNext(),
    };
  }

  function click(sels) { const el = first(sels); if (el) { el.click(); return true; } return false; }

  function run(c) {
    const p = player();
    switch (c.cmd) {
      case 'like': likeButton('like')?.click(); break;
      case 'dislike': likeButton('dislike')?.click(); break;
      case 'shuffle': click(['ytmusic-player-bar .shuffle', 'ytmusic-player-bar tp-yt-paper-icon-button.shuffle', '.shuffle.ytmusic-player-bar']); break;
      case 'repeat': click(['ytmusic-player-bar .repeat', 'ytmusic-player-bar tp-yt-paper-icon-button.repeat', '.repeat.ytmusic-player-bar']); break;
      case 'volume':
        if (p && p.setVolume) { p.setVolume(Math.max(0, Math.min(100, c.value))); if (c.value > 0 && p.isMuted && p.isMuted()) p.unMute(); }
        break;
      case 'mute': if (p && p.isMuted) { if (p.isMuted()) p.unMute(); else p.mute(); } break;
      case 'playpause': click(['ytmusic-player-bar #play-pause-button', '#play-pause-button']); break;
      case 'next': click(['ytmusic-player-bar .next-button', '.next-button']); break;
      case 'previous': click(['ytmusic-player-bar .previous-button', '.previous-button']); break;
    }
  }

  function send(method, path, body) {
    return new Promise((resolve) => GM_xmlhttpRequest({
      method, url: `${BASE}/pub/ytmusic/${path}?t=${TOKEN}&tab=${TAB}`,
      data: body ? JSON.stringify(body) : undefined, headers: body ? { 'Content-Type': 'application/json' } : {},
      timeout: 35000,
      onload: (r) => { let j = null; try { j = JSON.parse(r.responseText); } catch (e) { /* not JSON */ } resolve({ status: r.status, json: j }); },
      onerror: () => resolve(null), ontimeout: () => resolve(null),
    }));
  }

  // Send when something changes. The position moves all the time, so it only counts when it jumps (a seek).
  let last = ''; let lastAt = 0; let pos = null;
  async function push(force) {
    const snap = snapshot();
    const { position, ...rest } = snap;
    const s = JSON.stringify(rest);
    const expected = pos == null ? null : pos.at + (pos.playing ? (Date.now() - pos.t) / 1000 : 0);
    const jumped = position != null && (expected == null || Math.abs(position - expected) > 2);
    if (!force && !jumped && s === last && Date.now() - lastAt < 10000) return;
    last = s; lastAt = Date.now(); pos = { at: position || 0, t: Date.now(), playing: snap.playing };
    await send('POST', 'state', snap);
  }

  async function pollLoop() {
    for (;;) {
      const r = await send('GET', 'poll');
      if (r && r.status === 200 && r.json && Array.isArray(r.json.cmds)) {
        for (const c of r.json.cmds) { try { run(c); } catch (e) { console.warn('[Phosphor]', e); } }
        if (r.json.cmds.length) { await sleep(350); push(true); }
      } else {
        await sleep(r && r.status === 403 ? 60000 : 3000); // wrong token (reinstall the script) / Phosphor not running
      }
    }
  }

  setInterval(() => push(false), 700);
  push(true);
  pollLoop();
})();
"#;
