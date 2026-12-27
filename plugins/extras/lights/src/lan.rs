//! Govee's LAN protocol: finding lights, their status, and commands, over UDP on the home network.
//!
//! A scan goes to a multicast group on port 4001; lights answer it, and status requests, on port 4002;
//! commands go to each light on port 4003. Streaming mode ("razer", as DreamView sync uses) colours the
//! light's segments one frame at a time. (For tests, PHOSPHOR_GOVEE_PORTS="scan,listen,device" and
//! PHOSPHOR_GOVEE_SCAN=address point all of this somewhere else.)

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::net::UdpSocket;
use tokio::sync::watch;

use phosphor_sdk::PluginApi;

pub type Rgb = [u8; 3];

const SCAN_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

/// (scan, listen, device) ports.
pub fn ports() -> (u16, u16, u16) {
    let p: Vec<u16> = std::env::var("PHOSPHOR_GOVEE_PORTS").unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if p.len() == 3 { (p[0], p[1], p[2]) } else { (4001, 4002, 4003) }
}

fn scan_host() -> IpAddr {
    std::env::var("PHOSPHOR_GOVEE_SCAN").ok().and_then(|s| s.parse().ok()).unwrap_or(IpAddr::V4(SCAN_GROUP))
}

/// What a light says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Status {
    pub on: bool,
    /// 1..100
    pub brightness: u8,
    pub rgb: Rgb,
    /// Set when it shows white at a colour temperature (then rgb is black)
    pub kelvin: u32,
}

impl Status {
    pub fn parse(d: &Value) -> Option<Status> {
        let byte = |v: &Value| v.as_u64().unwrap_or(0).min(255) as u8;
        let c = &d["color"];
        Some(Status {
            on: d["onOff"].as_u64()? == 1,
            brightness: d["brightness"].as_u64().unwrap_or(0).min(100) as u8,
            rgb: [byte(&c["r"]), byte(&c["g"]), byte(&c["b"])],
            kelvin: d["colorTemInKelvin"].as_u64().unwrap_or(0) as u32,
        })
    }

    pub fn white(&self) -> bool {
        self.kelvin > 0 && self.rgb == [0, 0, 0]
    }
}

#[derive(Debug, Clone)]
pub struct Light {
    pub ip: IpAddr,
    pub sku: String,
    pub status: Option<Status>,
    /// When it last said anything
    pub heard: Option<Instant>,
}

/// The data of a colour command: a colour, or white at a temperature (Kelvin).
pub fn colour_data(rgb: Option<Rgb>, kelvin: u32) -> Value {
    let c = rgb.unwrap_or([0, 0, 0]);
    json!({"color": {"r": c[0], "g": c[1], "b": c[2]}, "colorTemInKelvin": if rgb.is_some() { 0 } else { kelvin.clamp(2000, 9000) }})
}

fn checksum(p: &[u8]) -> u8 {
    p.iter().fold(0, |a, b| a ^ b)
}

/// Streaming mode on or off.
pub fn stream_switch(on: bool) -> Vec<u8> {
    let mut p = vec![0xBB, 0x00, 0x01, 0xB1, on as u8];
    p.push(checksum(&p));
    p
}

/// A colour for each segment, bottom first (at most 255).
pub fn stream_frame(colours: &[Rgb], blend: bool) -> Vec<u8> {
    let c = &colours[..colours.len().min(255)];
    let len = 2 + 3 * c.len();
    let mut p = vec![0xBB, (len >> 8) as u8, (len & 0xFF) as u8, 0xB0, blend as u8, c.len() as u8];
    for x in c {
        p.extend_from_slice(x);
    }
    p.push(checksum(&p));
    p
}

pub fn pt(bytes: &[u8]) -> Value {
    json!({"pt": base64::engine::general_purpose::STANDARD.encode(bytes)})
}

/// A command in words, for the debug log.
pub fn describe(cmd: &str, data: &Value) -> String {
    match cmd {
        "colorwc" => match data["colorTemInKelvin"].as_u64().unwrap_or(0) {
            0 => format!("rgb {} {} {}", data["color"]["r"], data["color"]["g"], data["color"]["b"]),
            k => format!("white {k}K"),
        },
        "turn" => if data["value"] == 1 { "on".into() } else { "off".into() },
        "brightness" => format!("{}%", data["value"]),
        "razer" => {
            let b = data["pt"].as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()).unwrap_or_default();
            match b.get(3) {
                Some(0xB1) => format!("streaming {}", if b.get(4) == Some(&1) { "on" } else { "off" }),
                Some(0xB0) => format!("{} segments, first rgb {:?}", b.get(5).copied().unwrap_or(0), b.get(6..9).unwrap_or(&[])),
                _ => "?".into(),
            }
        }
        _ => String::new(),
    }
}

/// The lights on the network, and the socket to talk to them.
pub struct Lan {
    api: Arc<PluginApi>,
    /// Held by the task receiving on it, so it closes (letting go of the port) when the plugin stops
    sock: tokio::sync::Mutex<Option<Weak<UdpSocket>>>,
    /// Has the port lights answer on (if something else had it, replies are lost: it keeps trying)
    pub listening: AtomicBool,
    generation: AtomicU64,
    /// Gone once the plugin's tasks stop: no new socket after that
    alive: Mutex<Weak<()>>,
    pub lights: Mutex<Vec<Light>>,
    pub searched: Mutex<Option<Instant>>,
    /// Streaming to the lights now (they're not asked for status meanwhile)
    pub streaming: AtomicBool,
    /// The last commands: (ms since 1970, address, command, in words)
    pub log: Mutex<VecDeque<(i64, String, String, String)>>,
    pub errors: AtomicU64,
    pub last_error: Mutex<Option<String>>,
    pub changed: watch::Sender<u64>,
}

impl Lan {
    pub fn new(api: Arc<PluginApi>, alive: &Arc<()>) -> Lan {
        Lan {
            api, sock: Default::default(), listening: AtomicBool::new(false), generation: AtomicU64::new(0),
            alive: Mutex::new(Arc::downgrade(alive)), lights: Mutex::new(vec![]), searched: Mutex::new(None),
            streaming: AtomicBool::new(false), log: Mutex::new(VecDeque::new()), errors: AtomicU64::new(0),
            last_error: Mutex::new(None), changed: watch::channel(0).0,
        }
    }

    pub fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Addresses typed in settings; empty means every light found.
    pub fn listed(&self) -> Vec<IpAddr> {
        self.api.setting_str("lights").split([',', ' ', ';']).filter_map(|s| s.trim().parse().ok()).collect()
    }

    pub fn targets(&self) -> Vec<IpAddr> {
        let listed = self.listed();
        if !listed.is_empty() {
            return listed;
        }
        self.lights.lock().iter().map(|l| l.ip).collect()
    }

    pub fn light(&self, ip: IpAddr) -> Option<Light> {
        self.lights.lock().iter().find(|l| l.ip == ip).cloned()
    }

    /// The first light, which keys show (None: none found).
    pub fn first(&self) -> Option<(IpAddr, Option<Status>)> {
        let ip = *self.targets().first()?;
        Some((ip, self.light(ip).and_then(|l| l.status)))
    }

    /// Why keys can't show the light, if they can't.
    pub fn missing(&self) -> Option<&'static str> {
        match self.first() {
            None if self.searched.lock().is_some_and(|t| t.elapsed() < Duration::from_secs(3)) => Some("SEARCHING"),
            None => Some("NOT FOUND"),
            Some((_, None)) => Some("NO REPLY"),
            _ => None,
        }
    }

    async fn sock(self: &Arc<Self>) -> Result<Arc<UdpSocket>> {
        if self.alive.lock().upgrade().is_none() {
            bail!("The Govee Lights plugin is off");
        }
        let mut slot = self.sock.lock().await;
        if let Some(s) = slot.as_ref().and_then(Weak::upgrade) {
            return Ok(s);
        }
        let sock = match UdpSocket::bind(("0.0.0.0", ports().1)).await {
            Ok(s) => {
                self.listening.store(true, Ordering::SeqCst);
                s
            }
            Err(e) => {
                tracing::warn!("lights: can't listen on UDP {} ({e}) for now; trying again every few seconds", ports().1);
                self.listening.store(false, Ordering::SeqCst);
                UdpSocket::bind(("0.0.0.0", 0)).await?
            }
        };
        Ok(self.adopt(&mut slot, sock))
    }

    fn adopt(self: &Arc<Self>, slot: &mut Option<Weak<UdpSocket>>, sock: UdpSocket) -> Arc<UdpSocket> {
        let _ = sock.set_multicast_ttl_v4(2);
        let sock = Arc::new(sock);
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (me, rx) = (self.clone(), sock.clone());
        self.api.task(async move { me.receive(rx, generation).await });
        *slot = Some(Arc::downgrade(&sock));
        sock
    }

    /// Without the port lights answer on, tries for it again.
    async fn listen_again(self: &Arc<Self>) {
        if self.listening.load(Ordering::SeqCst) {
            return;
        }
        let mut slot = self.sock.lock().await;
        if slot.as_ref().and_then(Weak::upgrade).is_none() {
            drop(slot);
            let _ = self.sock().await;
            return;
        }
        if let Ok(sock) = UdpSocket::bind(("0.0.0.0", ports().1)).await {
            tracing::info!("lights: listening on UDP {} now", ports().1);
            self.listening.store(true, Ordering::SeqCst);
            self.adopt(&mut slot, sock);
            drop(slot);
            self.scan().await;
            self.ask().await;
        }
    }

    async fn receive(self: Arc<Self>, sock: Arc<UdpSocket>, generation: u64) {
        let mut buf = vec![0u8; 4096];
        loop {
            if self.generation.load(Ordering::SeqCst) != generation {
                return; // a newer socket took over
            }
            let Ok(got) = tokio::time::timeout(Duration::from_secs(2), sock.recv_from(&mut buf)).await else { continue };
            let Ok((n, from)) = got else {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            };
            let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
            let d = &v["msg"]["data"];
            let (ip, sku, status) = match v["msg"]["cmd"].as_str() {
                Some("scan") => (d["ip"].as_str().and_then(|s| s.parse().ok()).unwrap_or(from.ip()), d["sku"].as_str().map(String::from), None),
                Some("devStatus") => match Status::parse(d) {
                    Some(st) => (from.ip(), None, Some(st)),
                    None => continue,
                },
                _ => continue,
            };
            {
                let mut l = self.lights.lock();
                let i = match l.iter().position(|x| x.ip == ip) {
                    Some(i) => i,
                    None => {
                        l.push(Light { ip, sku: String::new(), status: None, heard: None });
                        l.len() - 1
                    }
                };
                let x = &mut l[i];
                x.heard = Some(Instant::now());
                if let Some(s) = sku {
                    x.sku = s;
                }
                if status.is_some() {
                    x.status = status;
                }
            }
            if status.is_none() {
                // just found: how is it?
                let _ = self.send(ip, "devStatus", json!({})).await;
            }
            self.bump();
        }
    }

    pub async fn send(self: &Arc<Self>, ip: IpAddr, cmd: &str, data: Value) -> Result<()> {
        let sock = self.sock().await?;
        let msg = json!({"msg": {"cmd": cmd, "data": &data}}).to_string();
        let r = sock.send_to(msg.as_bytes(), SocketAddr::new(ip, ports().2)).await;
        {
            let mut log = self.log.lock();
            log.push_back((chrono::Utc::now().timestamp_millis(), ip.to_string(), cmd.to_string(), describe(cmd, &data)));
            while log.len() > 60 {
                log.pop_front();
            }
        }
        if let Err(e) = &r {
            self.errors.fetch_add(1, Ordering::Relaxed);
            *self.last_error.lock() = Some(e.to_string());
        }
        r?;
        Ok(())
    }

    /// Sends to every light (looking for them first if none are known). Fails only if none got it.
    pub async fn send_all(self: &Arc<Self>, cmd: &str, data: Value) -> Result<Vec<IpAddr>> {
        let mut targets = self.targets();
        if targets.is_empty() {
            self.scan().await;
            tokio::time::sleep(Duration::from_millis(900)).await;
            targets = self.targets();
            if targets.is_empty() {
                bail!("No Govee light found. Turn on LAN Control for it in the Govee Home app");
            }
        }
        let mut sent = vec![];
        let mut failed = None;
        for ip in targets {
            match self.send(ip, cmd, data.clone()).await {
                Ok(()) => sent.push(ip),
                Err(e) => failed = Some(e),
            }
        }
        match (sent.is_empty(), failed) {
            (true, Some(e)) => Err(e),
            _ => Ok(sent),
        }
    }

    /// Changes what we think the lights show, until they next say.
    pub fn assume(&self, sent: &[IpAddr], f: impl Fn(&mut Status)) {
        for l in self.lights.lock().iter_mut().filter(|l| sent.contains(&l.ip)) {
            if let Some(s) = l.status.as_mut() {
                f(s);
            }
        }
        self.bump();
    }

    pub async fn scan(self: &Arc<Self>) {
        let Ok(sock) = self.sock().await else { return };
        *self.searched.lock() = Some(Instant::now());
        let msg = json!({"msg": {"cmd": "scan", "data": {"account_topic": "reserve"}}}).to_string();
        let _ = sock.send_to(msg.as_bytes(), SocketAddr::new(scan_host(), ports().0)).await;
        self.bump();
    }

    pub async fn ask(self: &Arc<Self>) {
        for ip in self.targets() {
            let _ = self.send(ip, "devStatus", json!({})).await;
        }
    }

    /// Streaming mode on or off on every light.
    pub async fn stream(self: &Arc<Self>, on: bool) {
        self.streaming.store(on, Ordering::SeqCst);
        for ip in self.targets() {
            let _ = self.send(ip, "razer", pt(&stream_switch(on))).await;
        }
    }

    /// One frame of segment colours (bottom first) to every light.
    pub async fn frame(self: &Arc<Self>, mut colours: Vec<Rgb>) {
        let s = self.api.settings();
        if s["flip"] == true {
            colours.reverse();
        }
        let data = pt(&stream_frame(&colours, s["blend"] == true));
        for ip in self.targets() {
            let _ = self.send(ip, "razer", data.clone()).await;
        }
    }

    /// Keeps the light list up to date for as long as the plugin runs: the port, looking for lights
    /// (often while one is missing or quiet, now and then otherwise), their status while a key shows it,
    /// and dropping lights that are gone.
    pub async fn keep_up(self: Arc<Self>, watched: watch::Receiver<usize>) {
        let _ = self.sock().await; // take the port lights answer on straight away
        let mut asking_since: Option<Instant> = None;
        loop {
            self.listen_again().await;
            let streaming = self.streaming.load(Ordering::SeqCst);
            let shown = *watched.borrow() > 0;
            if !shown && !streaming {
                asking_since = None;
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            let quiet = !streaming && self.targets().iter().any(|ip| {
                self.light(*ip).is_none_or(|l| l.heard.is_none_or(|t| t.elapsed() > Duration::from_secs(20)))
            });
            let every = if self.targets().is_empty() || quiet { Duration::from_secs(10) } else { Duration::from_secs(60) };
            if self.searched.lock().is_none_or(|t| t.elapsed() > every) {
                self.scan().await;
            }
            if streaming {
                asking_since = None;
            } else {
                let since = *asking_since.get_or_insert_with(Instant::now);
                self.ask().await;
                // found on the network but silent for two minutes of asking: gone (found again if it comes back)
                if self.listed().is_empty() && since.elapsed() > Duration::from_secs(120) {
                    let mut l = self.lights.lock();
                    let n = l.len();
                    l.retain(|x| x.heard.is_some_and(|t| t.elapsed() < Duration::from_secs(120)));
                    if l.len() != n {
                        drop(l);
                        self.bump();
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
    }
}
