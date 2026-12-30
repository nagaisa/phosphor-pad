//! Desktop notifications (Linux): the last notification, for the status line and a key.
//!
//! Phosphor doesn't replace your notification daemon. It quietly listens on the session bus for
//! org.freedesktop.Notifications.Notify calls, the same way `dbus-monitor` does. Listening only
//! starts once something asks for notifications (the status line or a key), and nothing is saved.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures_util::StreamExt;
use parking_lot::Mutex;
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::{Action, Follow, PluginApi, RouteResponse};

#[derive(Clone)]
struct Notif {
    app: String,
    summary: String,
    body: String,
    at: i64,
}

struct Watcher {
    api: Arc<PluginApi>,
    /// What Do Not Disturb (System Alerts) hides: {desktop, discord}
    dnd: Follow,
    started: AtomicBool,
    last: Mutex<Option<Notif>>,
    unread: Mutex<u32>,
    error: Mutex<Option<String>>,
    changed: watch::Sender<u64>,
}

/// Notification bodies may carry a little HTML (<b>, <a href>, &amp;): keep just the text.
fn plain(s: &str) -> String {
    let t = Regex::new(r"<[^>]*>").unwrap().replace_all(s, "");
    let t = t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&");
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

impl Watcher {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    fn ignored(&self, app: &str) -> bool {
        let list = self.api.setting_str("ignore").to_lowercase();
        let app = app.to_lowercase();
        list.split([',', '\n']).map(str::trim).any(|x| !x.is_empty() && app.contains(x))
    }

    /// Do Not Disturb is hiding this app's notifications.
    fn hushed(&self, app: &str) -> bool {
        let (dnd, app) = (self.dnd.get(), app.to_lowercase());
        dnd["desktop"] == true || (dnd["discord"] == true && ["discord", "vesktop", "vencord"].iter().any(|d| app.contains(d)))
    }

    /// Start listening (once).
    fn ensure(self: &Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        self.api.task(async move {
            if let Err(e) = me.clone().listen().await {
                tracing::info!("notifications: {e:#}");
                *me.error.lock() = Some(format!("Can't read notifications: {e}"));
                me.emit();
            }
            me.started.store(false, Ordering::SeqCst); // a later request tries again
        });
    }

    async fn listen(self: Arc<Self>) -> anyhow::Result<()> {
        if !cfg!(target_os = "linux") {
            anyhow::bail!("only on Linux");
        }
        let conn = zbus::Connection::session().await?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::MethodCall)
            .interface("org.freedesktop.Notifications")
            .member("Notify")
            .build()?;
        zbus::fdo::MonitoringProxy::new(&conn).await?.become_monitor(&[rule], 0).await?;
        *self.error.lock() = None;
        let mut stream = zbus::MessageStream::from(conn);
        while let Some(msg) = stream.next().await {
            let Ok(msg) = msg else { continue };
            let h = msg.header();
            if h.member().map(|m| m.as_str()) != Some("Notify") {
                continue;
            }
            type Args = (String, u32, String, String, String, Vec<String>, HashMap<String, zbus::OwnedVariant>, i32);
            let Ok((app, _id, _icon, summary, body, ..)) = msg.body().deserialize::<Args>() else { continue };
            if self.ignored(&app) || self.hushed(&app) || (summary.trim().is_empty() && body.trim().is_empty()) {
                continue;
            }
            *self.last.lock() = Some(Notif { app: plain(&app), summary: plain(&summary), body: plain(&body), at: chrono::Utc::now().timestamp_millis() });
            *self.unread.lock() += 1;
            self.emit();
        }
        anyhow::bail!("the session bus closed")
    }

    /// How long a notification stays up (Clear after), or None to keep it until the next one.
    fn timeout_ms(&self) -> Option<i64> {
        let v = self.api.settings()["timeout"].clone();
        let secs = phosphor_sdk::num(&v).unwrap_or(60.0);
        (secs > 0.0).then_some((secs * 1000.0) as i64)
    }

    /// Milliseconds until the current notification clears (None: nothing showing, or it never clears).
    fn clears_in(&self) -> Option<i64> {
        let at = self.last.lock().as_ref()?.at;
        Some(at + self.timeout_ms()? - chrono::Utc::now().timestamp_millis())
    }

    /// The notification to show, if it hasn't timed out. Timing out also clears the new-count.
    fn current(&self) -> Option<Notif> {
        if self.clears_in().is_some_and(|ms| ms <= 0) || self.last.lock().as_ref().is_some_and(|n| self.hushed(&n.app)) {
            *self.last.lock() = None;
            *self.unread.lock() = 0;
        }
        self.last.lock().clone()
    }

    fn json(&self) -> Value {
        let show_body = self.api.settings()["show_body"].as_bool().unwrap_or(false);
        let last = self.current();
        json!({
            "last": last.map(|n| json!({"app": n.app, "summary": n.summary, "body": if show_body { n.body } else { String::new() }, "at": n.at})),
            "unread": *self.unread.lock(),
            "error": *self.error.lock(),
            "timeout": self.timeout_ms(),
        })
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let w = Arc::new(Watcher { api: api.clone(), dnd: api.follow("alerts/dnd"), started: AtomicBool::new(false), last: Mutex::default(), unread: Mutex::new(0), error: Mutex::default(), changed: tx });

    // polled by the status line
    let w1 = w.clone();
    api.route("last", move |_q: HashMap<String, String>| {
        let w = w1.clone();
        async move {
            w.ensure();
            Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&w.json())?, cache: None })
        }
    });

    let (w2, w3) = (w.clone(), w.clone());
    vec![Action::new("last", "Last Notification").icon("i:bell")
        .desc("Shows the newest desktop notification, with a count of new ones. Press to mark them read.")
        .on_mount(move |ctx| {
            let w = w2.clone();
            async move {
                w.ensure();
                let mut rx = w.changed.subscribe();
                let mut settings = w.api.watch_settings();
                let mut quiet = w.dnd.watch(); // Do Not Disturb turned on
                loop {
                    let v = w.json();
                    let unread = v["unread"].as_u64().unwrap_or(0);
                    let (title, sub) = match &v["last"] {
                        Value::Object(n) => {
                            let s = n["summary"].as_str().unwrap_or("");
                            let b = n["body"].as_str().unwrap_or("");
                            (if b.is_empty() { s.to_string() } else { format!("{s}: {b}") }, n["app"].as_str().unwrap_or("").to_string())
                        }
                        _ => (v["error"].as_str().unwrap_or("No new notifications").to_string(), String::new()),
                    };
                    ctx.set(json!({"title": title, "sub": sub, "badge": if unread > 0 { json!(unread) } else { json!("") }}));
                    // wait for a new one, a settings change, or the shown one timing out
                    let clear = w.clears_in().map(|ms| std::time::Duration::from_millis(ms.max(0) as u64 + 50));
                    tokio::select! {
                        r = rx.changed() => if r.is_err() { return Ok(()) },
                        _ = settings.changed() => {}
                        _ = quiet.changed() => {}
                        _ = async { match clear { Some(d) => tokio::time::sleep(d).await, None => std::future::pending().await } } => {}
                    }
                }
            }
        })
        .on_press(move |_ctx| {
            let w = w3.clone();
            async move {
                *w.unread.lock() = 0;
                w.emit();
                Ok(())
            }
        })]
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_text() {
        assert_eq!(super::plain("<b>Sam</b> said &quot;hi&quot; &amp;\n  bye"), "Sam said \"hi\" & bye");
    }
}
