//! Fans at full speed for a while, from a long press on a temperature key (Linux).
//!
//! The graphics card's fan goes through LACT, a program that may change it (AMD and NVIDIA). The processor's and
//! case fans go through the "fan boost" of Dell and Alienware computers, a file that needs a udev rule before
//! anyone but root may write it (docs/SETUP.md).
//!
//! What the fans were set to is written down before anything changes, and put back when the time is up, when it's
//! turned off, when the plugin stops, or, if it was killed, the next time it starts.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::{now_secs, Storage};

const FULL: u8 = 255;
const RETRY: f64 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Which {
    Cpu,
    Gpu,
}

impl Which {
    /// Which fans a System Monitor key showing this is about.
    pub fn of(stat: &str) -> Option<Self> {
        match stat {
            "temp" => Some(Which::Cpu),
            "gpu_temp" => Some(Which::Gpu),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self { Which::Cpu => "CPU", Which::Gpu => "Graphics card" }
    }
    /// Where the settings from before are kept while the fans run at full speed.
    fn kept(self) -> &'static str {
        match self { Which::Cpu => "fans:cpu", Which::Gpu => "fans:gpu" }
    }
}

/// The controls themselves. Everything here waits for the hardware, so call it off the async threads.
pub struct Controls {
    hwmon: PathBuf,
    lact: PathBuf,
}

impl Controls {
    /// The real ones; tests put stand-ins in their place.
    pub fn from_env() -> Self {
        let at = |k: &str, default: &str| std::env::var_os(k).map_or_else(|| default.into(), PathBuf::from);
        Controls { hwmon: at("PHOSPHOR_HWMON", "/sys/class/hwmon"), lact: at("PHOSPHOR_LACT", "/run/lactd.sock") }
    }

    /// What it's set to now, to put back later.
    fn read(&self, w: Which) -> Result<Value> {
        match w {
            Which::Cpu => {
                let mut old = serde_json::Map::new();
                for f in self.boosts()? {
                    let v: u8 = std::fs::read_to_string(&f)?.trim().parse()?;
                    old.insert(f.file_name().unwrap_or_default().to_string_lossy().into(), json!(v));
                }
                Ok(Value::Object(old))
            }
            Which::Gpu => {
                let id = self.card()?;
                let c = self.ask("get_gpu_config", json!({"id": id}))?;
                Ok(json!({"id": id, "enabled": c["fan_control_enabled"] == true, "settings": c["fan_control_settings"]}))
            }
        }
    }

    fn full(&self, w: Which, old: &Value) -> Result<()> {
        match w {
            Which::Cpu => self.boosts()?.iter().try_for_each(|f| write_boost(f, FULL)),
            Which::Gpu => {
                let mut fan = if old["settings"].is_object() { old["settings"].clone() } else { json!({}) };
                fan["mode"] = json!("static");
                fan["static_speed"] = json!(1.0);
                self.set_card(old["id"].as_str().unwrap_or(""), true, fan)
            }
        }
    }

    fn put_back(&self, w: Which, old: &Value) -> Result<()> {
        match w {
            Which::Cpu => {
                let dir = self.boost_dir()?;
                for (name, v) in old.as_object().into_iter().flatten() {
                    write_boost(&dir.join(name), v.as_u64().unwrap_or(0).min(255) as u8)?;
                }
                Ok(())
            }
            Which::Gpu => {
                let id = old["id"].as_str().unwrap_or("");
                let now = self.ask("get_gpu_config", json!({"id": id}))?;
                let fan = &now["fan_control_settings"];
                if now["fan_control_enabled"] != true || fan["mode"] != "static" || fan["static_speed"].as_f64() != Some(1.0) {
                    return Ok(()); // changed in LACT meanwhile: that's what they want now
                }
                self.set_card(id, old["enabled"] == true, old["settings"].clone())
            }
        }
    }

    /// (slowest fan's speed, its maximum), going by how close to the maximum they are.
    fn speed(&self, w: Which) -> Option<(f64, f64)> {
        match w {
            Which::Cpu => self.boosts().ok()?.iter().filter_map(|f| {
                let at = |what: &str| -> Option<f64> { std::fs::read_to_string(f.to_str()?.replace("_boost", what)).ok()?.trim().parse().ok() };
                Some((at("_input")?, at("_max").filter(|m| *m > 0.0)?))
            }).min_by(|a, b| (a.0 / a.1).total_cmp(&(b.0 / b.1))),
            Which::Gpu => {
                let s = self.ask("device_stats", json!({"id": self.card().ok()?})).ok()?;
                Some((s["fan"]["speed_current"].as_f64()?, s["fan"]["speed_max"].as_f64().filter(|m| *m > 0.0)?))
            }
        }
    }

    // ── Dell and Alienware ──

    fn boost_dir(&self) -> Result<PathBuf> {
        std::fs::read_dir(&self.hwmon).into_iter().flatten().flatten().map(|e| e.path())
            .find(|d| std::fs::read_to_string(d.join("name")).is_ok_and(|n| n.trim() == "alienware_wmi") && d.join("fan1_boost").exists())
            .ok_or_else(|| anyhow!("No fan control found for this computer's CPU fans (only Dell and Alienware ones with fan boost work)"))
    }
    fn boosts(&self) -> Result<Vec<PathBuf>> {
        let dir = self.boost_dir()?;
        Ok((1..=6).map(|n| dir.join(format!("fan{n}_boost"))).filter(|f| f.exists()).collect())
    }

    // ── LACT ──

    fn ask(&self, command: &str, args: Value) -> Result<Value> {
        let s = UnixStream::connect(&self.lact).map_err(|e| match e.kind() {
            ErrorKind::PermissionDenied => anyhow!("LACT doesn't let your user change the graphics card: see Fans in docs/SETUP.md"),
            _ => anyhow!("LACT isn't running: it's what changes the graphics card's fan (see Fans in docs/SETUP.md)"),
        })?;
        s.set_read_timeout(Some(Duration::from_secs(2)))?;
        s.set_write_timeout(Some(Duration::from_secs(2)))?;
        (&s).write_all(format!("{}\n", json!({"command": command, "args": args})).as_bytes())?;
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).context("LACT didn't answer")?;
        let mut r: Value = serde_json::from_str(&line).context("LACT didn't answer")?;
        if r["status"] != "ok" {
            let why = r["data"].as_str().map_or_else(|| r["data"].to_string(), String::from);
            bail!("LACT: {why}");
        }
        Ok(r["data"].take())
    }

    /// The card the temperature on the key is from, or else the first real one.
    fn card(&self) -> Result<String> {
        let list = self.ask("list_devices", Value::Null)?;
        let list: Vec<&Value> = list.as_array().into_iter().flatten().collect();
        let slot = phosphor_sensors::amd_card("/sys/class/drm").and_then(|d| Some(d.canonicalize().ok()?.file_name()?.to_string_lossy().to_string()));
        list.iter().find(|d| slot.as_ref().is_some_and(|s| d["id"].as_str().is_some_and(|id| id.ends_with(s.as_str()))))
            .or_else(|| list.iter().find(|d| d["device_type"] == "Dedicated")).or_else(|| list.first())
            .and_then(|d| d["id"].as_str()).map(String::from).ok_or_else(|| anyhow!("LACT found no graphics card"))
    }

    /// Changes only the fan; the rest of the card's settings stay as they are.
    fn set_card(&self, id: &str, enabled: bool, fan: Value) -> Result<()> {
        let mut c = self.ask("get_gpu_config", json!({"id": id}))?;
        if !c.is_object() {
            c = json!({});
        }
        c["fan_control_enabled"] = json!(enabled);
        c["fan_control_settings"] = fan;
        self.ask("set_gpu_config", json!({"id": id, "config": c}))?;
        // without this LACT undoes it after a few seconds
        self.ask("confirm_pending_config", json!({"command": "confirm"}))?;
        Ok(())
    }
}

fn write_boost(f: &std::path::Path, v: u8) -> Result<()> {
    // not std::fs::write, which would make a file that isn't there
    std::fs::OpenOptions::new().write(true).truncate(true).open(f).and_then(|mut f| f.write_all(v.to_string().as_bytes())).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => anyhow!("Phosphor isn't allowed to change the CPU fans yet: see Fans in docs/SETUP.md"),
        _ => anyhow!("Couldn't change the CPU fans: {e}"),
    })
}

/// Which fans run at full speed now, and until when (None: until turned off).
pub struct Fans {
    controls: Controls,
    storage: Storage,
    on: Mutex<HashMap<Which, Option<f64>>>,
    /// One change at a time
    busy: Mutex<()>,
    changed: watch::Sender<()>,
}

impl Fans {
    pub fn new(controls: Controls, storage: Storage) -> Arc<Self> {
        // Left at full speed by a plugin that was killed: the time is up.
        let left = [Which::Cpu, Which::Gpu].into_iter().filter(|w| !storage.get(w.kept()).is_null()).map(|w| (w, Some(0.0))).collect();
        Arc::new(Fans { controls, storage, on: Mutex::new(left), busy: Mutex::default(), changed: watch::channel(()).0 })
    }

    /// Some while they run at full speed: the seconds left, if there's a time.
    pub fn left(&self, w: Which) -> Option<Option<f64>> {
        self.on.lock().get(&w).map(|until| until.map(|u| (u - now_secs()).max(0.0)))
    }
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Full speed, or back if they already are. True: they run at full speed now.
    pub fn toggle(&self, w: Which, seconds: Option<f64>) -> Result<bool> {
        let _one = self.busy.lock();
        if self.on.lock().contains_key(&w) {
            self.back(w)?;
            return Ok(false);
        }
        let old = self.controls.read(w)?;
        self.storage.set(w.kept(), old.clone()); // on disk before anything changes
        if let Err(e) = self.controls.full(w, &old) {
            // it may have got halfway
            if self.controls.put_back(w, &old).is_ok() || self.controls.read(w).is_ok_and(|now| now == old) {
                self.forget(w);
            } else {
                self.on.lock().insert(w, Some(now_secs() + RETRY));
                self.changed.send_replace(());
            }
            return Err(e);
        }
        self.on.lock().insert(w, seconds.map(|s| now_secs() + s));
        self.changed.send_replace(());
        Ok(true)
    }

    fn back(&self, w: Which) -> Result<()> {
        self.controls.put_back(w, &self.storage.get(w.kept()))?;
        self.forget(w);
        Ok(())
    }

    fn forget(&self, w: Which) {
        self.on.lock().remove(&w);
        self.storage.set(w.kept(), Value::Null);
        self.changed.send_replace(());
    }

    /// Puts back the ones whose time is up. If that doesn't work, tries again in a while.
    fn tick(&self) {
        let _one = self.busy.lock();
        let up: Vec<Which> = self.on.lock().iter().filter(|(_, u)| u.is_some_and(|u| u <= now_secs())).map(|(w, _)| *w).collect();
        for w in up {
            if let Err(e) = self.back(w) {
                eprintln!("couldn't put the {} fans back, trying again: {e:#}", w.name());
                self.on.lock().insert(w, Some(now_secs() + RETRY));
            }
        }
    }

    /// Runs as long as the plugin does; stopping it puts everything back.
    pub async fn run(self: Arc<Self>) {
        struct PutBack(Arc<Fans>);
        impl Drop for PutBack {
            fn drop(&mut self) {
                let on: Vec<Which> = self.0.on.lock().keys().copied().collect();
                for w in on {
                    if let Err(e) = self.0.back(w) {
                        eprintln!("couldn't put the {} fans back, will do when Phosphor starts again: {e:#}", w.name());
                    }
                }
            }
        }
        let me = PutBack(self);
        let mut rx = me.0.watch();
        loop {
            let next = me.0.on.lock().values().flatten().copied().reduce(f64::min);
            tokio::select! {
                _ = rx.changed() => {}
                _ = tokio::time::sleep(Duration::from_secs_f64(next.map_or(3600.0, |n| (n - now_secs()).clamp(0.0, 30.0)) /* looks again in between: the computer may have slept */)) => {
                    let f = me.0.clone();
                    let _ = tokio::task::spawn_blocking(move || f.tick()).await;
                }
            }
        }
    }

    /// A while after they were told to: a message if they didn't get near their maximum.
    pub fn too_slow(&self, w: Which) -> Option<String> {
        let (rpm, max) = self.left(w).and_then(|_| self.controls.speed(w))?;
        (rpm < max * 0.8).then(|| format!("{} fans were told to go to full speed, but reached only {rpm:.0} of {max:.0} rpm. If you've replaced them, that may be all they can do", w.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phosphor-fans-{name}-{}", std::process::id()));
        std::fs::create_dir_all(d.join("hwmon/hwmon4")).unwrap();
        for (f, v) in [("name", "alienware_wmi\n"), ("fan1_boost", "0\n"), ("fan2_boost", "40\n"), ("fan1_input", "2000\n"), ("fan1_max", "3200\n"), ("fan2_input", "3900\n"), ("fan2_max", "4000\n")] {
            std::fs::write(d.join("hwmon/hwmon4").join(f), v).unwrap();
        }
        d
    }
    fn fans(d: &std::path::Path) -> Arc<Fans> {
        Fans::new(Controls { hwmon: d.join("hwmon"), lact: d.join("lact.sock") }, Storage::open(d.join("fans.json")))
    }
    fn boost(d: &std::path::Path, n: u8) -> String {
        std::fs::read_to_string(d.join(format!("hwmon/hwmon4/fan{n}_boost"))).unwrap().trim().to_string()
    }

    /// A stand-in LACT that keeps one card's settings and drops ones that aren't confirmed.
    fn lact(d: &std::path::Path, config: Value) -> Arc<Mutex<Value>> {
        let kept = Arc::new(Mutex::new(config));
        let (k, l) = (kept.clone(), UnixListener::bind(d.join("lact.sock")).unwrap());
        std::thread::spawn(move || {
            let mut pending = Value::Null;
            for s in l.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let m: Value = serde_json::from_str(&line).unwrap();
                let data = match m["command"].as_str().unwrap() {
                    "list_devices" => json!([{"id": "igpu", "device_type": "Integrated"}, {"id": "card", "device_type": "Dedicated"}]),
                    "get_gpu_config" => k.lock().clone(),
                    "set_gpu_config" => { pending = m["args"]["config"].clone(); json!(5) }
                    "confirm_pending_config" => { *k.lock() = pending.take(); Value::Null }
                    _ => Value::Null,
                };
                let _ = (&s).write_all(format!("{}\n", json!({"status": "ok", "data": data})).as_bytes());
            }
        });
        kept
    }

    #[test]
    fn cpu_fans_go_up_and_back() {
        let d = folder("cpu");
        let f = fans(&d);
        assert!(f.toggle(Which::Cpu, None).unwrap());
        assert!(boost(&d, 1) == "255" && boost(&d, 2) == "255");
        assert_eq!(f.left(Which::Cpu), Some(None));
        assert!(f.too_slow(Which::Cpu).unwrap().contains("2000 of 3200"));
        assert!(!f.toggle(Which::Cpu, None).unwrap());
        assert!(boost(&d, 1) == "0" && boost(&d, 2) == "40");
        assert_eq!(f.left(Which::Cpu), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn time_up_and_killed() {
        let d = folder("time");
        let f = fans(&d);
        f.toggle(Which::Cpu, Some(60.0)).unwrap();
        f.tick();
        assert!(f.left(Which::Cpu).unwrap().unwrap() > 50.0);
        f.on.lock().insert(Which::Cpu, Some(now_secs() - 1.0));
        f.tick();
        assert!(boost(&d, 2) == "40" && f.left(Which::Cpu).is_none());
        // killed at full speed: the next one puts it back at once
        f.toggle(Which::Cpu, None).unwrap();
        drop(f);
        let f = fans(&d);
        assert_eq!(f.left(Which::Cpu), Some(Some(0.0)));
        f.tick();
        assert!(boost(&d, 2) == "40" && f.left(Which::Cpu).is_none());
        assert!(fans(&d).left(Which::Cpu).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_card_keeps_its_other_settings() {
        let d = folder("gpu");
        let curve = json!({"mode": "curve", "curve": {"40": 0.3, "80": 1.0}});
        let kept = lact(&d, json!({"fan_control_enabled": true, "fan_control_settings": curve, "power_cap": 300.0}));
        let f = fans(&d);
        assert!(f.toggle(Which::Gpu, None).unwrap());
        let c = kept.lock().clone();
        assert!(c["fan_control_settings"]["mode"] == "static" && c["fan_control_settings"]["static_speed"] == 1.0 && c["power_cap"] == 300.0);
        kept.lock()["power_cap"] = json!(280.0); // changed meanwhile: stays
        assert!(!f.toggle(Which::Gpu, None).unwrap());
        assert_eq!(*kept.lock(), json!({"fan_control_enabled": true, "fan_control_settings": curve, "power_cap": 280.0}));
        // the fan itself changed in LACT meanwhile: that stays too
        f.toggle(Which::Gpu, None).unwrap();
        let theirs = json!({"fan_control_enabled": true, "fan_control_settings": {"mode": "static", "static_speed": 0.5}});
        *kept.lock() = theirs.clone();
        f.toggle(Which::Gpu, None).unwrap();
        assert_eq!(*kept.lock(), theirs);
        // a card LACT has no settings for goes back to automatic
        *kept.lock() = Value::Null;
        f.toggle(Which::Gpu, None).unwrap();
        f.toggle(Which::Gpu, None).unwrap();
        assert!(kept.lock()["fan_control_enabled"] == false && kept.lock()["fan_control_settings"].is_null());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn says_whats_missing() {
        let d = folder("none");
        std::fs::write(d.join("hwmon/hwmon4/name"), "other\n").unwrap();
        let f = fans(&d);
        assert!(f.toggle(Which::Cpu, None).unwrap_err().to_string().contains("No fan control"));
        assert!(f.toggle(Which::Gpu, None).unwrap_err().to_string().contains("LACT isn't running"));
        assert!(f.left(Which::Cpu).is_none() && f.left(Which::Gpu).is_none() && fans(&d).left(Which::Gpu).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
