//! Tells every deck why Phosphor is about to go away: a reboot, shutdown, sleep, logout, or someone
//! closing it. A crash or a lost network can't say goodbye; the deck works those out for itself.
//!
//! logind announces shutdown and sleep, and waits a moment for programs holding a "delay" lock.
//! Plasma ends the session before logind hears of it, so its logout request is watched as well.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use parking_lot::Mutex;
use serde_json::json;

use crate::App;

/// What we were last told is about to happen. It may be cancelled, so it's only believed for a while.
static PENDING: Mutex<Option<(&'static str, Instant)>> = Mutex::new(None);
const BELIEVE: Duration = Duration::from_secs(180);

fn announce(app: &App, reason: Option<&'static str>) {
    tracing::info!("going away: {reason:?}");
    *PENDING.lock() = reason.map(|r| (r, Instant::now()));
    app.engine.broadcast(&json!({"t": "bye", "reason": reason, "ttl": BELIEVE.as_millis() as u64}));
}

/// Phosphor is stopping now. `signal` is what it looks like from here; an announced reboot explains it better.
pub async fn goodbye(app: &App, signal: &'static str) {
    let known = PENDING.lock().filter(|(_, at)| at.elapsed() < BELIEVE).map(|(r, _)| r);
    announce(app, Some(known.unwrap_or(signal)));
    tokio::time::sleep(Duration::from_millis(120)).await; // let it reach the decks
}

/// Closing the terminal sends a hangup. Started with nohup it's ignored, and must stay that way.
pub fn hangup_ignored() -> bool {
    std::fs::read_to_string("/proc/self/status").ok()
        .and_then(|s| u64::from_str_radix(s.lines().find_map(|l| l.strip_prefix("SigIgn:"))?.trim(), 16).ok())
        .is_some_and(|mask| mask & 1 != 0)
}

pub fn watch(app: &Arc<App>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let a = app.clone();
    tokio::spawn(async move {
        if let Err(e) = system(a).await {
            tracing::info!("can't watch for shutdown: {e}");
        }
    });
    let a = app.clone();
    tokio::spawn(async move {
        if let Err(e) = session(a).await {
            tracing::info!("can't watch for logout: {e}");
        }
    });
}

async fn system(app: Arc<App>) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let login = zbus::Proxy::new(&conn, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await?;
    let hold = || async { login.call::<_, _, zbus::OwnedFd>("Inhibit", &("shutdown:sleep", "Phosphor", "Telling the decks", "delay")).await.ok() };
    let mut typed = login.receive_signal("PrepareForShutdownWithMetadata").await?; // systemd 255 and later
    let mut down = login.receive_signal("PrepareForShutdown").await?;
    let mut sleep = login.receive_signal("PrepareForSleep").await?;
    let mut lock = hold().await;
    let mut has_kind = false;
    loop {
        let reason = tokio::select! {
            biased; // the first one says which kind: look there before the plain one
            Some(m) = typed.next() => {
                let Ok((start, meta)) = m.body().deserialize::<(bool, HashMap<String, zbus::OwnedVariant>)>() else { continue };
                has_kind = true;
                let kind = meta.get("type").map(|v| format!("{v:?}").to_lowercase()).unwrap_or_default();
                start.then_some(if kind.contains("reboot") || kind.contains("kexec") { "reboot" } else { "shutdown" })
            }
            Some(m) = down.next() => {
                let Ok(start) = m.body().deserialize::<bool>() else { continue };
                tokio::time::sleep(Duration::from_millis(60)).await; // the two come together, in either order
                if has_kind || login.get_property::<HashMap<String, zbus::OwnedVariant>>("PreparingForShutdownWithMetadata").await.is_ok() {
                    continue;
                }
                start.then_some("shutdown")
            }
            Some(m) = sleep.next() => {
                let Ok(start) = m.body().deserialize::<bool>() else { continue };
                start.then_some("sleep")
            }
            else => return Ok(()),
        };
        announce(&app, reason);
        if reason.is_some() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            lock = None; // go ahead
        } else if lock.is_none() {
            lock = hold().await; // awake again, or cancelled: ready for the next one
        }
    }
}

async fn session(app: Arc<App>) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::MethodCall).interface("org.kde.Shutdown").build()?;
    zbus::fdo::MonitoringProxy::new(&conn).await?.become_monitor(&[rule], 0).await?;
    let mut stream = zbus::MessageStream::from(conn);
    while let Some(msg) = stream.next().await {
        let Ok(msg) = msg else { continue };
        match msg.header().member().map(|m| m.as_str()) {
            Some("logoutAndReboot") => announce(&app, Some("reboot")),
            Some("logoutAndShutdown") => announce(&app, Some("shutdown")),
            Some("logout") => announce(&app, Some("logout")),
            _ => {}
        }
    }
    Ok(())
}
