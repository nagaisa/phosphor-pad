//! Your phone, through KDE Connect (Linux): battery and signal on a key, Find My Phone, sending the
//! clipboard, a link or some text, pings, the phone's notifications (reply and dismiss), and alerts
//! for calls. (A low battery is System Alerts' job.)
//!
//! Phosphor talks to the KDE Connect daemon on the session bus; pairing and permissions stay in KDE
//! Connect. Phosphor never starts KDE Connect itself: if it isn't running, the keys say so.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::{watch, Notify, OnceCell};
use zbus::proxy::MethodFlags;
use zbus::{Connection, OwnedVariant, Proxy, Variant};

use phosphor_sdk::alerts::{self, Alert};
use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

const BUS: &str = "org.kde.kdeconnect";
const ROOT: &str = "/modules/kdeconnect";
const IFACE: &str = "org.kde.kdeconnect.device";

#[derive(Clone, Default, Debug)]
struct Notif {
    id: String,
    app: String,
    title: String,
    text: String,
    reply: bool,
    dismissable: bool,
}

#[derive(Clone, Default, Debug)]
struct Dev {
    id: String,
    name: String,
    reachable: bool,
    battery: Option<i64>,
    charging: bool,
    /// e.g. "LTE", "5G"; empty when the phone doesn't say
    net: String,
    /// 0–4, or -1 when unknown
    strength: i64,
    notifs: Vec<Notif>,
}

#[derive(Clone, Default)]
struct State {
    /// KDE Connect is running (on this session bus).
    running: bool,
    /// Looked at least once.
    read: bool,
    devices: Vec<Dev>,
    /// Device id → when Find My Phone was pressed.
    ringing: HashMap<String, Instant>,
}

struct Kdc {
    api: Arc<PluginApi>,
    conn: OnceCell<Connection>,
    st: Mutex<State>,
    changed: watch::Sender<u64>,
    /// Keys on screen that want fresh readings.
    users: AtomicUsize,
    /// Of those, ones showing notifications (only then are they read).
    notif_users: AtomicUsize,
    wake: Notify,
}

fn to_json(v: &Variant) -> Value {
    match v {
        Variant::U8(x) => json!(x),
        Variant::Bool(x) => json!(x),
        Variant::I16(x) => json!(x),
        Variant::U16(x) => json!(x),
        Variant::I32(x) => json!(x),
        Variant::U32(x) => json!(x),
        Variant::I64(x) => json!(x),
        Variant::U64(x) => json!(x),
        Variant::F64(x) => json!(x),
        Variant::Str(s) => json!(s.to_string()),
        Variant::ObjectPath(p) => json!(p.to_string()),
        Variant::Variant(b) => to_json(b),
        Variant::Array(a) => Value::Array(a.inner().iter().map(to_json).collect()),
        _ => Value::Null,
    }
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

/// Signal bars for 0–4.
fn bars(n: i64) -> &'static str {
    match n { 0 => "▁", 1 => "▂", 2 => "▂▄", 3 => "▂▄▆", 4.. => "▂▄▆█", _ => "" }
}

impl Kdc {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    async fn conn(&self) -> Result<&Connection> {
        self.conn.get_or_try_init(|| async { Connection::session().await.map_err(|e| anyhow!("No session bus: {e}")) }).await
    }

    async fn proxy(&self, path: &str, iface: &str) -> Result<Proxy<'static>> {
        let conn = self.conn().await?;
        Ok(zbus::proxy::Builder::new(conn)
            .destination(BUS)
            .path(path.to_string())
            .interface(iface.to_string())
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?)
    }

    /// A method call that never starts KDE Connect if it isn't running.
    async fn call<B, R>(&self, path: &str, iface: &str, method: &str, body: &B) -> Result<R>
    where B: serde::ser::Serialize + zbus::DynamicType, R: for<'d> zbus::wire::DynamicDeserialize<'d> {
        let p = self.proxy(path, iface).await?;
        p.call_with_flags(method, MethodFlags::NO_AUTO_START, body).await.map_err(|e| {
            if format!("{e}").contains("ServiceUnknown") || format!("{e}").contains("not provided by any") || format!("{e}").contains("was not provided") {
                anyhow!("KDE Connect isn't running")
            } else {
                anyhow!("KDE Connect: {e}")
            }
        })?.ok_or_else(|| anyhow!("KDE Connect didn't answer"))
    }

    /// All properties of one object, as JSON.
    async fn props(&self, path: &str, iface: &str) -> Result<Map<String, Value>> {
        let m: HashMap<String, OwnedVariant> = self.call(path, "org.freedesktop.DBus.Properties", "GetAll", &(iface,)).await?;
        Ok(m.iter().map(|(k, v)| (k.clone(), to_json(v))).collect())
    }

    /// Read every paired phone (and its notifications, when a key shows them).
    async fn refresh(&self) -> Result<()> {
        let ids: Vec<String> = match self.call(ROOT, "org.kde.kdeconnect.daemon", "devices", &(false, true)).await {
            Ok(ids) => ids,
            Err(e) => {
                let mut st = self.st.lock();
                st.running = false;
                st.read = true;
                st.devices.clear();
                drop(st);
                self.emit();
                return Err(e);
            }
        };
        let want_notifs = self.notif_users.load(Ordering::Relaxed) > 0;
        let mut devices = vec![];
        for id in ids {
            let path = format!("{ROOT}/devices/{id}");
            let Ok(p) = self.props(&path, IFACE).await else { continue };
            let mut d = Dev {
                id: id.clone(),
                name: p.get("name").and_then(Value::as_str).unwrap_or("Phone").to_string(),
                reachable: p.get("isReachable").and_then(Value::as_bool).unwrap_or(false),
                strength: -1,
                ..Default::default()
            };
            if d.reachable {
                if let Ok(b) = self.props(&format!("{path}/battery"), "org.kde.kdeconnect.device.battery").await
                    && b.get("hasBattery").and_then(Value::as_bool) != Some(false) {
                        d.battery = b.get("charge").and_then(Value::as_i64).filter(|c| (0..=100).contains(c));
                        d.charging = b.get("isCharging").and_then(Value::as_bool).unwrap_or(false);
                    }
                if let Ok(c) = self.props(&format!("{path}/connectivity_report"), "org.kde.kdeconnect.device.connectivity_report").await {
                    d.net = c.get("cellularNetworkType").and_then(Value::as_str).unwrap_or("").to_string();
                    d.strength = c.get("cellularNetworkStrength").and_then(Value::as_i64).unwrap_or(-1);
                    if d.net == "Unknown" { d.net.clear(); }
                }
                if want_notifs {
                    let list: Vec<String> = self.call(&format!("{path}/notifications"), "org.kde.kdeconnect.device.notifications", "activeNotifications", &()).await.unwrap_or_default();
                    for nid in list {
                        let Ok(n) = self.props(&format!("{path}/notifications/{nid}"), "org.kde.kdeconnect.device.notifications.notification").await else { continue };
                        let s = |k: &str| n.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
                        d.notifs.push(Notif { id: nid.clone(), app: s("appName"), title: s("title"), text: s("text"),
                                              reply: !s("replyId").is_empty(), dismissable: n.get("dismissable").and_then(Value::as_bool).unwrap_or(false) });
                    }
                    // newest first
                    d.notifs.sort_by_key(|n| std::cmp::Reverse(n.id.parse::<i64>().unwrap_or(0)));
                }
            }
            devices.push(d);
        }
        {
            let mut st = self.st.lock();
            st.running = true;
            st.read = true;
            st.devices = devices;
            st.ringing.retain(|_, t| t.elapsed() < Duration::from_secs(12));
        }
        self.battery_alerts();
        self.emit();
        Ok(())
    }

    /// "Fully charged" alerts, if wanted. (A low battery is System Alerts' job: it already watches
    /// KDE Connect phones.)
    fn battery_alerts(&self) {
        let s = self.api.settings();
        if s["full"].as_bool() != Some(true) {
            return;
        }
        let Some(style) = alerts::style(s["battery_style"].as_str().or(Some("card"))) else { return };
        let app = self.api.clone();
        for d in self.st.lock().devices.iter().filter(|d| d.reachable) {
            let Some(b) = d.battery else { continue };
            let id = format!("kdeconnect:full:{}", d.id);
            if d.charging && b >= 100 && !alerts::raised(&app, &id) {
                alerts::raise(&app, Alert { id: &id, title: &format!("{} is charged", d.name), detail: "you can unplug it", value: "100%", level: "done", style, ..Default::default() });
            } else if !d.charging && alerts::raised(&app, &id) {
                alerts::clear(&app, &id);
            }
        }
    }

    /// The phone a key means: by name or id, else the first one connected, else the first paired.
    fn pick(&self, want: &str) -> Option<Dev> {
        let st = self.st.lock();
        let w = want.trim();
        if !w.is_empty() {
            return st.devices.iter().find(|d| d.name.eq_ignore_ascii_case(w) || d.id == w).cloned();
        }
        st.devices.iter().find(|d| d.reachable).or(st.devices.first()).cloned()
    }

    /// A connected phone for a press, read fresh.
    async fn phone(&self, ctx: &Ctx) -> Result<Dev> {
        if !self.st.lock().read || self.users.load(Ordering::Relaxed) == 0 {
            self.refresh().await?;
        }
        let want = ctx.str("device");
        let d = self.pick(&want).ok_or_else(|| if want.trim().is_empty() { anyhow!("No phone is paired in KDE Connect") } else { anyhow!("No phone called {} in KDE Connect", want.trim()) })?;
        if !d.reachable {
            bail!("{} isn't connected right now", d.name);
        }
        Ok(d)
    }

    async fn device_call(&self, d: &Dev, plugin: &str, method: &str, body: &(impl serde::ser::Serialize + zbus::DynamicType)) -> Result<()> {
        let path = format!("{ROOT}/devices/{}/{}", d.id, plugin);
        let iface = format!("{IFACE}.{plugin}");
        self.call::<_, ()>(&path, &iface, method, body).await.map_err(|e| {
            if format!("{e}").contains("UnknownObject") || format!("{e}").contains("UnknownMethod") || format!("{e}").contains("No such object") {
                anyhow!("Turn on the \"{plugin}\" plugin for {} in KDE Connect's settings", d.name)
            } else { e }
        })
    }

    /// Keeps readings fresh while keys show them (every few seconds), and now and then for alerts.
    async fn run(self: Arc<Self>) {
        let mut last = Instant::now() - Duration::from_secs(3600);
        loop {
            let busy = self.users.load(Ordering::Relaxed) > 0;
            let s = self.api.settings();
            let alerts_on = s["full"].as_bool() == Some(true);
            let every = if busy { Duration::from_secs(5) } else if alerts_on { Duration::from_secs(60) } else { Duration::from_secs(3600 * 24) };
            if last.elapsed() >= every {
                let _ = self.refresh().await;
                last = Instant::now();
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = self.wake.notified() => { last = Instant::now() - Duration::from_secs(3600); tokio::time::sleep(Duration::from_millis(250)).await; }
            }
        }
    }

    /// Calls ringing, and anything else KDE Connect says (a new notification, battery news) means a
    /// fresh read.
    async fn listen(self: Arc<Self>) {
        loop {
            if let Err(e) = self.listen_once().await {
                tracing::debug!("kdeconnect listen: {e:#}");
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    }

    async fn listen_once(self: &Arc<Self>) -> Result<()> {
        let conn = self.conn().await?.clone();
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(BUS).build()?;
        let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, std::num::NonZeroUsize::new(64)).await?;
        while let Some(m) = stream.next().await {
            let Ok(m) = m else { continue };
            let h = m.header();
            let member = h.member().map(|x| x.to_string()).unwrap_or_default();
            let path = h.path().map(|p| p.to_string()).unwrap_or_default();
            if member == "callReceived" {
                let b = m.body();
                let (event, number, contact) = b.deserialize::<(String, String, String)>()
                    .or_else(|_| b.deserialize::<(String,)>().map(|(e,)| (e, String::new(), String::new())))
                    .unwrap_or_default();
                let dev_id = path.trim_start_matches(&format!("{ROOT}/devices/")).split('/').next().unwrap_or("").to_string();
                self.on_call(&dev_id, &event, &number, &contact);
            }
            if path.starts_with(ROOT) && !member.is_empty() && member != "callReceived" {
                self.wake.notify_one();
            }
        }
        Ok(())
    }

    fn on_call(&self, dev_id: &str, event: &str, number: &str, contact: &str) {
        let s = self.api.settings();
        let app = self.api.clone();
        let id = format!("kdeconnect:call:{dev_id}");
        let who = if !contact.trim().is_empty() { contact.trim().to_string() } else if !number.trim().is_empty() { number.trim().to_string() } else { String::new() };
        let phone = self.st.lock().devices.iter().find(|d| d.id == dev_id).map(|d| d.name.clone()).unwrap_or_else(|| "Your phone".into());
        match event {
            "ringing" => {
                let Some(style) = alerts::style(s["calls"].as_str().or(Some("card"))) else { return };
                let title = if who.is_empty() { format!("{phone} is ringing") } else { format!("{who} is calling") };
                let detail = if who.is_empty() { "incoming call".to_string() } else { format!("on {phone}") };
                alerts::raise(&app, Alert { id: &id, title: &title, detail: &detail, value: "CALL", level: "warn", style, ..Default::default() });
            }
            "missedCall" => {
                alerts::clear(&app, &id);
                let Some(style) = alerts::style(s["calls"].as_str().or(Some("card"))) else { return };
                if s["missed"].as_bool() == Some(false) { return; }
                let title = if who.is_empty() { "Missed call".to_string() } else { format!("Missed call from {who}") };
                alerts::raise(&app, Alert { id: &format!("{id}:missed"), title: &title, detail: &format!("on {phone}"), value: "", level: "done", style, ..Default::default() });
            }
            _ => alerts::clear(&app, &id), // answered or hung up
        }
    }

    /// While a key is on screen: fresh readings, repainted on every change.
    async fn watch(self: &Arc<Self>, ctx: &Ctx, notifs: bool, paint: impl Fn(&State, Option<&Dev>, &Ctx) -> Value) -> Result<()> {
        struct Using(Arc<Kdc>, bool);
        impl Drop for Using {
            fn drop(&mut self) {
                self.0.users.fetch_sub(1, Ordering::Relaxed);
                if self.1 { self.0.notif_users.fetch_sub(1, Ordering::Relaxed); }
            }
        }
        self.users.fetch_add(1, Ordering::Relaxed);
        if notifs { self.notif_users.fetch_add(1, Ordering::Relaxed); }
        let _using = Using(self.clone(), notifs);
        self.wake.notify_one();
        let mut rx = self.changed.subscribe();
        loop {
            let st = self.st.lock().clone();
            let want = ctx.str("device");
            let dev = self.pick(&want);
            let patch = if !st.read {
                json!({"sub": "…", "dim": true})
            } else if !st.running {
                json!({"view": null, "sub": "KDE CONNECT OFF", "dim": true, "active": null})
            } else if dev.is_none() {
                json!({"view": null, "sub": if want.trim().is_empty() { "NO PHONE PAIRED" } else { "PHONE NOT FOUND" }, "dim": true, "active": null})
            } else if !dev.as_ref().is_some_and(|d| d.reachable) {
                json!({"view": null, "sub": "NOT CONNECTED", "dim": true, "active": null})
            } else {
                let mut p = paint(&st, dev.as_ref(), ctx);
                if p.get("dim").is_none() { p["dim"] = Value::Null; }
                p
            };
            ctx.set(patch);
            if rx.changed().await.is_err() {
                return Ok(());
            }
        }
    }

    /// The chooser for one notification: reply, dismiss.
    fn notif_menu(&self, d: &Dev, n: &Notif) -> Value {
        let mut options = vec![];
        if n.reply {
            options.push(json!({"label": "Reply…", "value": format!("reply:{}:{}", d.id, n.id), "ask": format!("Reply to {}", if n.title.is_empty() { &n.app } else { &n.title }), "ok": "Send"}));
        }
        if n.dismissable {
            options.push(json!({"label": "Dismiss", "value": format!("dismiss:{}:{}", d.id, n.id)}));
        }
        options.push(json!({"label": "Back", "value": format!("list:{}:", d.id)}));
        let help = [n.title.as_str(), n.text.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(": ");
        json!({"t": "pick", "title": if n.app.is_empty() { "Notification".to_string() } else { n.app.clone() },
               "help": help,
               "options": options, "route": "/p/kdeconnect/notif"})
    }

    fn notif_list(&self, d: &Dev) -> Value {
        let options: Vec<Value> = d.notifs.iter().map(|n| json!({"label": if n.app.is_empty() { n.title.clone() } else { format!("{}: {}", n.app, n.title) },
            "note": n.text.chars().take(140).collect::<String>(), "value": format!("open:{}:{}", d.id, n.id)})).collect();
        json!({"t": "pick", "title": format!("{} notifications", d.name), "help": if options.is_empty() { "None right now." } else { "" },
               "options": options, "route": "/p/kdeconnect/notif"})
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let k = Arc::new(Kdc { api: api.clone(), conn: OnceCell::new(), st: Mutex::default(), changed: tx, users: AtomicUsize::new(0),
                           notif_users: AtomicUsize::new(0), wake: Notify::new() });
    api.task(k.clone().run());
    api.task(k.clone().listen());

    let k2 = k.clone();
    api.route("status", move |_q: HashMap<String, String>| {
        let k = k2.clone();
        async move {
            let r = k.refresh().await;
            let st = k.st.lock().clone();
            let (status, ok) = match r {
                Err(e) => (format!("{e}"), false),
                Ok(()) if st.devices.is_empty() => ("KDE Connect is running, but no phone is paired".to_string(), false),
                Ok(()) => (st.devices.iter().map(|d| format!("{}: {}", d.name, if !d.reachable { "not connected".to_string() }
                             else if let Some(b) = d.battery { format!("connected, {b}%{}", if d.charging { " (charging)" } else { "" }) } else { "connected".into() }))
                           .collect::<Vec<_>>().join(" · "), true),
            };
            reply(&json!({"status": status, "ok": ok}))
        }
    });

    // answers from the notification chooser: open:<dev>:<id>, reply:…, dismiss:…, list:<dev>:
    let k2 = k.clone();
    api.route("notif", move |q: HashMap<String, String>| {
        let k = k2.clone();
        async move {
            let value = q.get("value").cloned().unwrap_or_default();
            let mut it = value.splitn(3, ':');
            let (what, dev, nid) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
            k.notif_users.fetch_add(1, Ordering::Relaxed);
            let r = k.refresh().await;
            k.notif_users.fetch_sub(1, Ordering::Relaxed);
            if let Err(e) = r { return reply(&json!({"ok": false, "message": format!("{e}")})); }
            let Some(d) = k.st.lock().devices.iter().find(|d| d.id == dev).cloned() else {
                return reply(&json!({"ok": false, "message": "That phone isn't paired any more"}));
            };
            if what == "list" {
                return reply(&json!({"ok": true, "pick": k.notif_list(&d)}));
            }
            let Some(n) = d.notifs.iter().find(|n| n.id == nid).cloned() else {
                return reply(&json!({"ok": false, "message": "That notification is gone"}));
            };
            let path = format!("{ROOT}/devices/{}/notifications/{}", d.id, n.id);
            let iface = "org.kde.kdeconnect.device.notifications.notification";
            let done = match what {
                "open" => return reply(&json!({"ok": true, "pick": k.notif_menu(&d, &n)})),
                "reply" => {
                    let text = q.get("text").map(|t| t.trim().to_string()).unwrap_or_default();
                    if text.is_empty() { return reply(&json!({"ok": false, "message": "Nothing to send"})); }
                    k.call::<_, ()>(&path, iface, "sendReply", &(text,)).await.map(|_| "Reply sent")
                }
                "dismiss" => k.call::<_, ()>(&path, iface, "dismiss", &()).await.map(|_| "Dismissed"),
                _ => Err(anyhow!("Unknown choice")),
            };
            k.wake.notify_one();
            match done {
                Ok(m) => reply(&json!({"ok": true, "message": m})),
                Err(e) => reply(&json!({"ok": false, "message": format!("{e}")})),
            }
        }
    });

    let device = json!({"key": "device", "label": "Phone", "type": "text", "default": "", "placeholder": "The one connected", "suggest": true,
                        "help": "Its name in KDE Connect, if you have more than one."});
    let suggest = |k: &Arc<Kdc>| {
        let k = k.clone();
        move |f: String, _: Value| {
            let k = k.clone();
            async move {
                if f != "device" { return vec![]; }
                let _ = k.refresh().await;
                k.st.lock().devices.iter().map(|d| json!(d.name)).collect()
            }
        }
    };
    let c = |x: &Arc<Kdc>| x.clone();
    let (b1, b2, r1, r2, c1, c2, s1, s2, p1, p2, n1, n2) = (c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k), c(&k));
    vec![
        Action::new("phone", "Phone Status").icon("i:smartphone")
            .desc("Your phone's battery (filling the key) and mobile signal. Dim when it isn't connected.")
            .fields(json!([device.clone(),
                {"key": "on_press", "label": "Pressing it", "type": "select", "default": "none",
                 "options": [{"value": "none", "label": "Does nothing"}, {"value": "ring", "label": "Rings the phone"}, {"value": "ping", "label": "Pings the phone"}]}]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = b1.clone();
                async move {
                    match ctx.str("on_press").as_str() {
                        "ring" => { let d = k.phone(&ctx).await?; k.device_call(&d, "findmyphone", "ring", &()).await?; k.st.lock().ringing.insert(d.id, Instant::now()); k.emit(); }
                        "ping" => { let d = k.phone(&ctx).await?; k.device_call(&d, "ping", "sendPing", &()).await?; }
                        _ => {}
                    }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = b2.clone();
                async move {
                    k.watch(&ctx, false, |st, d, _| {
                        let d = d.unwrap();
                        let ringing = st.ringing.get(&d.id).is_some_and(|t| t.elapsed() < Duration::from_secs(10));
                        let net = if d.net.is_empty() { String::new() } else { format!("{} {}", d.net, bars(d.strength)) };
                        let sub = if ringing { "RINGING".to_string() } else if d.charging { if net.is_empty() { "CHARGING".into() } else { format!("CHARGING · {net}") } }
                                  else if !net.is_empty() { net } else { d.name.to_uppercase() };
                        match d.battery {
                            Some(b) => json!({"view": "meter", "big": format!("{b}%"), "value": b, "sub": sub, "active": if d.charging { json!(true) } else { Value::Null },
                                              "alert": if b <= 15 && !d.charging { json!(true) } else { Value::Null }}),
                            None => json!({"view": "text", "big": d.name.to_uppercase(), "sub": sub, "active": null, "alert": null}),
                        }
                    }).await
                }
            }),
        Action::new("ring", "Find My Phone").icon("i:bell-ring")
            .desc("Makes your phone ring loudly, even on silent, until you find it.")
            .fields(json!([device.clone()]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = r1.clone();
                async move {
                    let d = k.phone(&ctx).await?;
                    k.device_call(&d, "findmyphone", "ring", &()).await?;
                    k.st.lock().ringing.insert(d.id, Instant::now());
                    k.emit();
                    let k2 = k.clone();
                    tokio::spawn(async move { tokio::time::sleep(Duration::from_secs(10)).await; k2.emit(); });
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = r2.clone();
                async move {
                    k.watch(&ctx, false, |st, d, _| {
                        let ringing = st.ringing.get(&d.unwrap().id).is_some_and(|t| t.elapsed() < Duration::from_secs(10));
                        json!({"sub": if ringing { json!("RINGING") } else { Value::Null }, "active": if ringing { json!(true) } else { Value::Null }})
                    }).await
                }
            }),
        Action::new("clipboard", "Send Clipboard").icon("i:clipboard")
            .desc("Sends the host computer's clipboard to your phone's clipboard.")
            .fields(json!([device.clone()]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = c1.clone();
                async move {
                    let d = k.phone(&ctx).await?;
                    k.device_call(&d, "clipboard", "sendClipboard", &()).await?;
                    ctx.toast(&format!("Clipboard sent to {}", d.name), "success");
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = c2.clone();
                async move { k.watch(&ctx, false, |_, _, _| json!({"sub": null})).await }
            }),
        Action::new("share", "Send to Phone").icon("i:send")
            .desc("Sends a link (it opens on the phone) or some text (to its clipboard).")
            .fields(json!([
                {"key": "text", "label": "Link or text", "type": "textarea", "default": "", "placeholder": "https://… or any text"},
                device.clone()]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = s1.clone();
                async move {
                    let text = ctx.str("text").trim().to_string();
                    if text.is_empty() { bail!("Type a link or some text for this key"); }
                    let d = k.phone(&ctx).await?;
                    let is_link = !text.contains(char::is_whitespace) && (text.starts_with("https://") || text.starts_with("http://") || text.starts_with("tel:") || text.starts_with("geo:"));
                    if is_link {
                        k.device_call(&d, "share", "shareUrl", &(text,)).await?;
                    } else {
                        k.device_call(&d, "share", "shareText", &(text,)).await?;
                    }
                    ctx.toast(&format!("Sent to {}", d.name), "success");
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = s2.clone();
                async move { k.watch(&ctx, false, |_, _, _| json!({"sub": null})).await }
            }),
        Action::new("ping", "Ping Phone").icon("i:message")
            .desc("Shows a little notification on your phone, with your own words if you like.")
            .fields(json!([{"key": "message", "label": "Message", "type": "text", "default": "", "placeholder": "Ping!"}, device.clone()]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = p1.clone();
                async move {
                    let d = k.phone(&ctx).await?;
                    let m = ctx.str("message");
                    if m.trim().is_empty() { k.device_call(&d, "ping", "sendPing", &()).await?; } else { k.device_call(&d, "ping", "sendPing", &(m.trim().to_string(),)).await?; }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = p2.clone();
                async move { k.watch(&ctx, false, |_, _, _| json!({"sub": null})).await }
            }),
        Action::new("notifications", "Phone Notifications").icon("i:bell").size(2, 2)
            .desc("Your phone's notifications. Press to read them, reply (messaging apps) or dismiss them.")
            .fields(json!([
                {"key": "show", "label": "On the key", "type": "select", "default": "titles",
                 "options": [{"value": "titles", "label": "App and title"}, {"value": "apps", "label": "Just the apps"}, {"value": "count", "label": "Just how many"}],
                 "help": "Others can see the deck; this keeps what's on it vague. Pressing shows them in full."},
                device.clone()]))
            .on_suggest_async(suggest(&k))
            .on_press(move |ctx| {
                let k = n1.clone();
                async move {
                    k.notif_users.fetch_add(1, Ordering::Relaxed);
                    let d = k.phone(&ctx).await;
                    let d = match d { Ok(_) => { let r = k.refresh().await; r.and_then(|_| k.pick(&ctx.str("device")).ok_or_else(|| anyhow!("Phone not found"))) } Err(e) => Err(e) };
                    k.notif_users.fetch_sub(1, Ordering::Relaxed);
                    let d = d?;
                    if let Some(c) = &ctx.client { c.send(&k.notif_list(&d)); }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let k = n2.clone();
                async move {
                    k.watch(&ctx, true, |_, d, ctx| {
                        let d = d.unwrap();
                        let n = d.notifs.len();
                        let show = ctx.str("show");
                        let rows: Vec<Value> = if show == "count" { vec![] } else {
                            d.notifs.iter().map(|x| if show == "apps" { json!({"label": x.app}) } else { json!({"label": x.title, "note": x.app}) }).collect()
                        };
                        json!({"view": "list", "head": d.name.to_uppercase(), "title": if n == 0 { "ALL CLEAR".to_string() } else if n == 1 { "1 NOTIFICATION".into() } else { format!("{n} NOTIFICATIONS") },
                               "rows": rows, "state": if n > 0 { "active" } else { "idle" }, "sub": null})
                    }).await
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signal_bars() {
        assert_eq!(bars(4), "▂▄▆█");
        assert_eq!(bars(-1), "");
        assert_eq!(bars(9), "▂▄▆█");
    }
}
