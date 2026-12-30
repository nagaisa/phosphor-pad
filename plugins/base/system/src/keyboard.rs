//! Pressing keys on the host computer, and the modifier keys (Ctrl, Shift, Alt, Super) a deck can hold.
//!
//! A modifier is on while a finger holds its key, until it's tapped again ("lock"), or for the next Hotkey only.
//! The first two really are down on the computer, so they also work with its own keyboard and mouse; the last one
//! is only added to the next Hotkey, as Phosphor can't see other keyboards and it could stay down unnoticed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use parking_lot::Mutex;
use phosphor_sdk::{run_cmd, PluginApi};
use serde_json::{json, Value};

use crate::keys::{self as K, MODS};
#[cfg(target_os = "linux")]
use crate::uinput::Uinput;

/// Let go sooner than this and it was a tap.
const TAP: Duration = Duration::from_millis(250);
/// How long a key stays down in a press. Some games miss shorter ones.
const DOWN: Duration = Duration::from_millis(12);

#[derive(Debug)]
struct Finger {
    /// There long enough to be holding it
    held: bool,
    since: Instant,
}

/// One modifier.
#[derive(Default, Debug)]
struct Mod {
    /// Fingers on its keys
    fingers: HashMap<String, Finger>,
    /// A Hotkey was pressed since the finger landed, so letting go isn't a tap
    used: bool,
    next: bool,
    lock: bool,
}

impl Mod {
    fn on(&self) -> bool {
        self.next || self.lock || !self.fingers.is_empty()
    }
    /// It should really be down on the computer.
    fn real(&self) -> bool {
        self.lock || self.fingers.values().any(|f| f.held)
    }
    fn look(&self) -> Value {
        let sub = if self.lock { "LOCKED" } else if self.real() { "HELD" } else if self.next { "NEXT KEY" } else { "" };
        json!({"active": if self.on() { json!(true) } else { Value::Null }, "sub": if sub.is_empty() { Value::Null } else { json!(sub) }})
    }
}

#[derive(Default)]
struct Mods(HashMap<String, Mod>);

impl Mods {
    fn of(&mut self, m: &str) -> &mut Mod {
        self.0.entry(m.to_string()).or_default()
    }
    /// The modifiers that go with a Hotkey pressed now. The ones for the next key are used up.
    fn take(&mut self) -> Vec<String> {
        MODS.iter().filter(|m| {
            let Some(s) = self.0.get_mut(**m).filter(|s| s.on()) else { return false };
            s.used = true;
            s.next = false;
            true
        }).map(|m| m.to_string()).collect()
    }
    /// A finger lands on a key for `m`. True: it's down right away; otherwise it's a hold if it stays for a while.
    fn down(&mut self, m: &str, mode: &str, who: &str) -> bool {
        let s = self.of(m);
        match mode {
            "next" => s.next = !s.next,
            "lock" => s.lock = !s.lock,
            _ => {
                if s.fingers.is_empty() {
                    s.used = false;
                }
                s.fingers.insert(who.into(), Finger { held: mode == "hold", since: Instant::now() });
                return mode == "hold";
            }
        }
        true
    }
    fn up(&mut self, m: &str, mode: &str, who: &str) {
        let s = self.of(m);
        if let Some(f) = s.fingers.remove(who)
            && !f.held && !s.used && mode == "both" {
                s.next = !s.next;
            }
    }
}

/// What really is down on the computer.
#[derive(Default)]
struct Out {
    tool: String,
    #[cfg(target_os = "linux")]
    own: Option<Uinput>,
    /// key → how many things hold it
    down: BTreeMap<String, u32>,
    /// Modifiers held by modifier keys (they're in `down` too)
    mods: HashSet<String>,
}

impl Out {
    fn pick(&mut self, api: &PluginApi) {
        if self.down.is_empty() { // what's down has to be let go the way it was pressed
            self.tool = crate::key_tool(api);
        }
    }
    fn can_hold(&self) -> bool {
        matches!(self.tool.as_str(), "builtin" | "ydotool" | "xdotool")
    }

    #[cfg(target_os = "linux")]
    async fn own(&mut self) -> Result<&mut Uinput> {
        if self.own.is_none() {
            self.own = Some(Uinput::create().await?);
        }
        Ok(self.own.as_mut().unwrap())
    }
    #[cfg(target_os = "linux")]
    async fn own_send(&mut self, keys: &[String], down: bool) -> Result<()> {
        let codes = K::codes(keys)?;
        let r = self.own().await?.send(&codes, down);
        if r.is_err() {
            self.own = None; // a new one next time
        }
        r
    }
    #[cfg(not(target_os = "linux"))]
    async fn own_send(&mut self, _: &[String], _: bool) -> Result<()> {
        bail!("Phosphor's own keyboard is Linux-only");
    }

    async fn send(&mut self, keys: &[String], down: bool) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        match self.tool.as_str() {
            "builtin" => self.own_send(keys, down).await,
            "ydotool" => run(K::ydotool_hold(keys, down)?).await,
            _ => run(K::xdotool_hold(keys, down)).await,
        }
    }

    /// Push keys down until `release`.
    async fn hold(&mut self, keys: &[String]) -> Result<()> {
        let new: Vec<String> = keys.iter().filter(|k| !self.down.contains_key(*k)).cloned().collect();
        self.send(&new, true).await?;
        for k in keys {
            *self.down.entry(k.clone()).or_default() += 1;
        }
        Ok(())
    }
    async fn release(&mut self, keys: &[String]) -> Result<()> {
        let mut gone = vec![];
        for k in keys.iter().rev() {
            if let Some(n) = self.down.get_mut(k) {
                *n -= 1;
                if *n == 0 {
                    self.down.remove(k);
                    gone.push(k.clone());
                }
            }
        }
        self.send(&gone, false).await
    }

    /// Press and let go.
    async fn tap(&mut self, mods: &[String], keys: &[String]) -> Result<()> {
        let mods: Vec<String> = mods.iter().filter(|m| !self.down.contains_key(*m)).cloned().collect();
        let cmd = if cfg!(target_os = "macos") {
            K::mac(&mods, keys)?
        } else if cfg!(target_os = "windows") {
            K::windows(&mods, keys)?
        } else {
            match self.tool.as_str() {
                "builtin" => {
                    let mut all = [mods, keys.to_vec()].concat();
                    self.own_send(&all, true).await?;
                    tokio::time::sleep(DOWN).await;
                    all.reverse();
                    return self.own_send(&all, false).await;
                }
                "wtype" => K::wtype(&mods, keys)?,
                "ydotool" => K::ydotool(&mods, keys)?,
                _ => K::xdotool(&mods, keys, self.down.is_empty())?,
            }
        };
        run(cmd).await
    }
}

async fn run(args: Vec<String>) -> Result<()> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cmd(&refs).await.map(|_| ())
}

pub struct Keyboard {
    api: Arc<PluginApi>,
    mods: Mutex<Mods>,
    out: tokio::sync::Mutex<Out>,
    /// Modifier keys on the decks: key id → modifier
    pub shown: Mutex<HashMap<String, String>>,
    /// Hotkeys held down: who holds it → its keys
    holding: Mutex<HashMap<String, Vec<String>>>,
}

impl Keyboard {
    pub fn new(api: Arc<PluginApi>) -> Arc<Self> {
        Arc::new(Keyboard { api, mods: Mutex::default(), out: Default::default(), shown: Mutex::default(), holding: Mutex::default() })
    }

    /// Gets the virtual keyboard ready, and lets go of everything when Phosphor stops.
    pub async fn run(self: Arc<Self>) {
        struct LetGo(Arc<Keyboard>);
        impl Drop for LetGo {
            fn drop(&mut self) {
                // the virtual keyboard goes away by itself, and with it what it held
                let Ok(out) = self.0.out.try_lock() else { return };
                let down: Vec<String> = out.down.keys().cloned().collect();
                let cmd = match out.tool.as_str() {
                    "ydotool" => K::ydotool_hold(&down, false).unwrap_or_default(),
                    "xdotool" => K::xdotool_hold(&down, false),
                    _ => return,
                };
                if !down.is_empty() && !cmd.is_empty() {
                    let _ = std::process::Command::new(&cmd[0]).args(&cmd[1..]).status();
                }
            }
        }
        let me = LetGo(self);
        #[cfg(target_os = "linux")]
        if ["system.hotkey", "system.modifier", "system.type"].iter().any(|a| !me.0.api.keys_using(a).is_empty()) {
            let mut out = me.0.out.lock().await;
            out.pick(&me.0.api);
            if out.tool == "builtin" && let Err(e) = out.own().await {
                eprintln!("{e:#}");
            }
        }
        std::future::pending::<()>().await;
        drop(me);
    }

    fn paint(&self) {
        let shown = self.shown.lock().clone();
        for (id, m) in shown {
            self.api.set_key(&id, self.look(&m));
        }
    }
    pub fn look(&self, m: &str) -> Value {
        self.mods.lock().of(m).look()
    }

    /// The combination, with the modifiers that are on.
    fn with_mods(&self, combo: &str) -> Result<(Vec<String>, Vec<String>)> {
        let (mut mods, keys) = K::parse(combo)?;
        for m in self.mods.lock().take() {
            if !mods.contains(&m) && !keys.contains(&m) {
                mods.push(m);
            }
        }
        self.paint();
        Ok((mods, keys))
    }

    /// Press a combination and let go.
    pub async fn tap(&self, combo: &str) -> Result<()> {
        let mut out = self.out.lock().await;
        out.pick(&self.api);
        let (mods, keys) = self.with_mods(combo)?;
        out.tap(&mods, &keys).await
    }

    /// Press a combination and keep it down until `let_go`. Where that can't be done, it's only pressed.
    pub async fn hold(&self, combo: &str, who: &str) -> Result<()> {
        let mut out = self.out.lock().await;
        out.pick(&self.api);
        let (mods, keys) = self.with_mods(combo)?;
        if !out.can_hold() {
            return out.tap(&mods, &keys).await;
        }
        let all = [mods, keys].concat();
        out.hold(&all).await?;
        self.holding.lock().insert(who.into(), all);
        Ok(())
    }
    pub async fn let_go(&self, who: &str) -> Result<()> {
        let mut out = self.out.lock().await;
        let keys = self.holding.lock().remove(who);
        match keys { Some(k) => out.release(&k).await, None => Ok(()) }
    }

    /// Type a text. One character goes with the modifiers that are on, like a Hotkey.
    pub async fn text(&self, text: &str) -> Result<()> {
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && self.mods.lock().0.values().any(Mod::on)
            && let Some((key, shift)) = K::char_key(c) {
                return self.tap(&format!("{}{key}", if shift { "shift+" } else { "" })).await;
            }
        let mut out = self.out.lock().await;
        out.pick(&self.api);
        match out.tool.as_str() {
            "wtype" => run(vec!["wtype".into(), text.into()]).await,
            "ydotool" => run(vec!["ydotool".into(), "type".into(), text.into()]).await,
            "builtin" => {
                let keys = text.chars().filter(|c| *c != '\r').map(|c| K::char_key(c).ok_or(c)).collect::<Result<Vec<_>, char>>();
                let keys = match keys {
                    Ok(k) => k,
                    Err(c) => bail!("Phosphor's own keyboard can't type “{c}”, only what's on a US keyboard"),
                };
                for (key, shift) in keys {
                    let mut all = if shift && !out.down.contains_key("shift") { vec!["shift".to_string()] } else { vec![] };
                    all.push(key);
                    out.own_send(&all, true).await?;
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    all.reverse();
                    out.own_send(&all, false).await?;
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Ok(())
            }
            _ => {
                let mut a = vec!["xdotool".to_string(), "type".into()];
                if out.down.is_empty() {
                    a.push("--clearmodifiers".into());
                }
                a.extend(["--".into(), text.into()]);
                run(a).await
            }
        }
    }

    // ── modifier keys ──

    /// Makes the computer's modifier match its keys.
    async fn sync(&self, m: &str) -> Result<()> {
        let mut out = self.out.lock().await;
        out.pick(&self.api);
        let want = self.mods.lock().of(m).real() && out.can_hold();
        let key = [m.to_string()];
        let r = match (want, out.mods.contains(m)) {
            (true, false) => {
                let r = out.hold(&key).await;
                if r.is_ok() {
                    out.mods.insert(m.into());
                }
                r
            }
            (false, true) => {
                out.mods.remove(m);
                out.release(&key).await
            }
            _ => Ok(()),
        };
        if r.is_err() {
            *self.mods.lock().of(m) = Mod::default(); // don't show it as on when it isn't
        }
        self.paint();
        r
    }

    pub async fn mod_down(self: &Arc<Self>, m: &str, mode: &str, who: &str) -> Result<()> {
        let now = self.mods.lock().down(m, mode, who);
        self.paint();
        if now {
            return self.sync(m).await;
        }
        let (me, m, who) = (self.clone(), m.to_string(), who.to_string());
        self.api.task(async move {
            tokio::time::sleep(TAP).await;
            // still there, and not there again after a quick tap
            if let Some(f) = me.mods.lock().of(&m).fingers.get_mut(&who).filter(|f| f.since.elapsed() >= TAP) {
                f.held = true;
            }
            if let Err(e) = me.sync(&m).await {
                me.api.notify(&format!("{e:#}"), "error");
            }
        });
        Ok(())
    }

    pub async fn mod_up(&self, m: &str, mode: &str, who: &str) -> Result<()> {
        self.mods.lock().up(m, mode, who);
        self.sync(m).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapped_for_the_next_key() {
        let mut m = Mods::default();
        assert!(!m.down("ctrl", "both", "a"));
        m.up("ctrl", "both", "a");
        assert!(m.of("ctrl").next && !m.of("ctrl").real());
        assert_eq!(m.take(), ["ctrl"]);
        assert!(m.take().is_empty(), "only for one key");
        // tapped twice: off again
        for _ in 0..2 {
            m.down("ctrl", "both", "a");
            m.up("ctrl", "both", "a");
        }
        assert!(m.take().is_empty());
    }

    #[test]
    fn held() {
        let mut m = Mods::default();
        m.down("shift", "both", "a");
        m.down("ctrl", "hold", "b");
        assert_eq!(m.take(), ["ctrl", "shift"], "on from the first moment");
        assert_eq!(m.take(), ["ctrl", "shift"], "for as many keys as you like");
        m.up("shift", "both", "a");
        assert!(!m.of("shift").on(), "quick, but it was used: not a tap");
        // held long enough, without using it
        m.down("shift", "both", "a");
        m.of("shift").fingers.get_mut("a").unwrap().held = true;
        assert!(m.of("shift").real());
        m.up("shift", "both", "a");
        assert!(!m.of("shift").on());
        m.up("ctrl", "hold", "b");
        assert!(m.take().is_empty());
    }

    #[test]
    fn locked() {
        let mut m = Mods::default();
        m.down("alt", "lock", "a");
        m.up("alt", "lock", "a");
        assert_eq!(m.take(), ["alt"]);
        assert_eq!(m.take(), ["alt"]);
        assert!(m.of("alt").real());
        m.down("alt", "lock", "a");
        assert!(m.take().is_empty());
    }
}
