//! Switch the deck's layout to match the app in front (KDE Plasma).
//!
//! Wayland doesn't let programs see each other's windows, so a tiny KWin script tells Phosphor which
//! window is active. It's loaded only once there are rules (or the settings are opened), and removed
//! again when Phosphor stops. Window names stay on this computer and aren't saved.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

use phosphor_sdk::{Action, PluginApi, RouteResponse};

const SCRIPT: &str = r#"// Loaded by Phosphor: reports the active window so the deck can follow it.
var current = null;
function report() {
  try { if (current) callDBus("__NAME__", "/Window", "io.phosphor.Window", "Active", String(current.resourceClass || ""), String(current.caption || "")); } catch (e) {}
}
function follow(w) {
  try { if (current) current.captionChanged.disconnect(report); } catch (e) {}
  current = w || null;
  try { if (current) current.captionChanged.connect(report); } catch (e) {}
  report();
}
workspace.windowActivated.connect(follow);
follow(workspace.activeWindow);
"#;

struct Auto {
    api: Arc<PluginApi>,
    wanted: AtomicBool,
    wake: Notify,
    window: watch::Sender<(String, String)>,
    recent: Mutex<Vec<String>>,
    status: Mutex<Result<bool, String>>, // Ok(watching) or why not
    target: Mutex<Option<String>>,
}

struct Receiver(Arc<Auto>);

#[zbus::interface(name = "io.phosphor.Window")]
impl Receiver {
    async fn active(&self, class: String, caption: String) {
        self.0.window.send_replace((class, caption));
    }
}

/// The deck's own window, or the desktop and its panels: looking at those isn't switching apps.
fn ignored(class: &str, caption: &str) -> bool {
    let c = class.to_lowercase();
    let own = caption == "Phosphor" || ["Phosphor — ", "Phosphor - ", "Phosphor – "].iter().any(|p| caption.starts_with(p));
    own || c.is_empty() || ["plasmashell", "krunner", "kwin"].iter().any(|x| c.contains(x))
}

/// The page for a window: the first rule whose text is in the app's name or the window title.
fn pick(rules: &Value, class: &str, caption: &str) -> Option<String> {
    let (class, caption) = (class.to_lowercase(), caption.to_lowercase());
    rules.as_array()?.iter().find_map(|r| {
        let app = r["app"].as_str()?.trim().to_lowercase();
        let page = r["page"].as_str().filter(|p| !p.is_empty())?;
        (!app.is_empty() && (class.contains(&app) || caption.contains(&app))).then(|| page.to_string())
    })
}

impl Auto {
    fn has_rules(&self) -> bool {
        self.api.settings()["rules"].as_array().is_some_and(|r| !r.is_empty())
    }

    /// Load the KWin script and keep the connection that it reports to.
    async fn attach(self: &Arc<Self>) -> Result<(zbus::Connection, String)> {
        let conn = zbus::Connection::session().await?;
        conn.object_server().at("/Window", Receiver(self.clone())).await?;
        let me = conn.unique_name().ok_or_else(|| anyhow!("no bus name"))?.to_string();
        let name = format!("phosphor-{}", self.api.port);
        std::fs::create_dir_all(&self.api.data_dir)?;
        let file = std::fs::canonicalize(&self.api.data_dir)?.join("active-window.js");
        std::fs::write(&file, SCRIPT.replace("__NAME__", &me))?;
        let kwin = zbus::Proxy::new(&conn, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting").await
            .map_err(|_| anyhow!("This needs the KDE Plasma desktop"))?;
        let _ = kwin.call_method("unloadScript", &(name.as_str(),)).await; // left over from a crash
        let id: i32 = kwin.call("loadScript", &(file.to_string_lossy().as_ref(), name.as_str())).await
            .map_err(|e| anyhow!("This needs the KDE Plasma desktop ({e})"))?;
        let script = zbus::Proxy::new(&conn, "org.kde.KWin", format!("/Scripting/Script{id}"), "org.kde.kwin.Script").await?;
        script.call_method("run", &()).await?;
        Ok((conn, name))
    }

    async fn run(self: Arc<Self>) {
        let mut settings = self.api.watch_settings();
        while !self.has_rules() && !self.wanted.load(Ordering::Relaxed) {
            tokio::select! {
                _ = settings.changed() => {}
                _ = self.wake.notified() => {}
            }
        }
        let mut rx = self.window.subscribe();
        let _script = loop {
            match self.attach().await {
                Ok((conn, name)) => {
                    *self.status.lock() = Ok(true);
                    break Unload { conn, name };
                }
                Err(e) => *self.status.lock() = Err(format!("{e:#}")),
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        };
        loop {
            tokio::select! {
                r = rx.changed() => if r.is_err() { return },
                _ = settings.changed() => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await; // alt-tabbing past windows
            let (class, caption) = rx.borrow_and_update().clone();
            if ignored(&class, &caption) {
                continue;
            }
            {
                let mut recent = self.recent.lock();
                recent.retain(|c| *c != class);
                recent.insert(0, class.clone());
                recent.truncate(15);
            }
            let cfg = self.api.settings();
            let page = pick(&cfg["rules"], &class, &caption);
            if *self.target.lock() == page {
                continue;
            }
            *self.target.lock() = page.clone();
            if page.is_some() || cfg["back"] != json!(false) {
                self.api.broadcast(&json!({"t": "auto-page", "page": page}));
            }
        }
    }
}

/// Takes the script out of KWin again when Phosphor stops or the plugin is turned off.
struct Unload {
    conn: zbus::Connection,
    name: String,
}
impl Drop for Unload {
    fn drop(&mut self) {
        let (conn, name) = (self.conn.clone(), self.name.clone());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = conn.call_method(Some("org.kde.KWin"), "/Scripting", Some("org.kde.kwin.Scripting"), "unloadScript", &(name.as_str(),)).await;
            });
        }
    }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let auto = Arc::new(Auto {
        api: api.clone(), wanted: AtomicBool::new(false), wake: Notify::new(), window: watch::channel(Default::default()).0,
        recent: Mutex::default(), status: Mutex::new(Ok(false)), target: Mutex::default(),
    });
    if cfg!(target_os = "linux") {
        api.task(auto.clone().run());
    } else {
        *auto.status.lock() = Err("This needs the KDE Plasma desktop (Linux)".into());
    }
    api.route("status", move |_q: HashMap<String, String>| {
        let a = auto.clone();
        async move {
            if !a.wanted.swap(true, Ordering::Relaxed) {
                a.wake.notify_one();
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
            let (ok, error) = match &*a.status.lock() { Ok(on) => (*on, None), Err(e) => (false, Some(e.clone())) };
            let body = json!({"ok": ok, "error": error, "apps": *a.recent.lock()});
            Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&body)?, cache: None })
        }
    });
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_the_first_matching_rule() {
        let rules = json!([{"app": "YouTube Music", "page": "media"}, {"app": "firefox", "page": "web"}, {"app": "", "page": "x"}, {"app": "obs", "page": ""}]);
        assert_eq!(pick(&rules, "firefox", "Song | YouTube Music").as_deref(), Some("media"));
        assert_eq!(pick(&rules, "org.mozilla.Firefox", "News").as_deref(), Some("web"));
        assert_eq!(pick(&rules, "com.obsproject.Studio", "OBS"), None);
        assert!(ignored("firefox", "Phosphor — Mozilla Firefox") && ignored("plasmashell", "") && !ignored("code", "phosphor - Code"));
    }
}
