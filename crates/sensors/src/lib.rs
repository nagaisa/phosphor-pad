//! Readings of this computer (Linux): processor, memory, temperature, graphics card, network and storage.
//! Shared by the Widgets and System Alerts plugins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::run_cmd;

// ───────────── graphics card ─────────────

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Gpu {
    pub busy: Option<f64>,
    pub temp: Option<f64>,
    pub used: Option<f64>, // bytes
    pub total: Option<f64>,
    pub watts: Option<f64>,
}

fn read_num(p: &Path) -> Option<f64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// The graphics card with the most memory, which is the real one when the processor has graphics too.
pub fn amd_card(root: &str) -> Option<PathBuf> {
    std::fs::read_dir(root).ok()?.flatten().filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with("card") && !n.contains('-') })
        .map(|e| e.path().join("device")).filter(|d| d.join("gpu_busy_percent").is_file())
        .max_by_key(|d| read_num(&d.join("mem_info_vram_total")).unwrap_or(0.0) as u64)
}

pub fn read_amd(dev: &Path) -> Gpu {
    let hw = std::fs::read_dir(dev.join("hwmon")).ok().and_then(|mut d| d.next()?.ok()).map(|e| e.path());
    let sensor = |names: &[&str]| names.iter().find_map(|n| read_num(&hw.as_ref()?.join(n)));
    Gpu {
        busy: read_num(&dev.join("gpu_busy_percent")),
        temp: sensor(&["temp1_input"]).map(|t| t / 1000.0),
        used: read_num(&dev.join("mem_info_vram_used")),
        total: read_num(&dev.join("mem_info_vram_total")),
        watts: sensor(&["power1_average", "power1_input"]).map(|w| w / 1e6),
    }
}

fn parse_nvidia(text: &str) -> Option<Gpu> {
    let v: Vec<Option<f64>> = text.lines().next()?.split(',').map(|x| x.trim().parse().ok()).collect();
    let at = |i: usize| v.get(i).copied().flatten();
    Some(Gpu { busy: at(0), temp: at(1), used: at(2).map(|m| m * 1048576.0), total: at(3).map(|m| m * 1048576.0), watts: at(4) })
}

/// AMD cards report through the kernel; NVIDIA's driver comes with a tool for it. The load jumps about, so an
/// AMD card is asked a few times over a second and a half.
pub async fn gpu(smooth: bool) -> Option<Gpu> {
    if let Some(dev) = amd_card(&drm()) {
        let mut g = read_amd(&dev);
        if smooth {
            let (mut sum, mut n) = (g.busy.unwrap_or(0.0), 1.0);
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if let Some(b) = read_num(&dev.join("gpu_busy_percent")) {
                    sum += b;
                    n += 1.0;
                }
            }
            g.busy = g.busy.map(|_| sum / n);
        }
        return Some(g);
    }
    let text = run_cmd(&["nvidia-smi", "--query-gpu=utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw", "--format=csv,noheader,nounits"]).await.ok()?;
    if smooth {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    parse_nvidia(&text)
}

fn drm() -> String {
    std::env::var("PHOSPHOR_DRM").unwrap_or("/sys/class/drm".into())
}

/// An NVIDIA card that has gone to sleep, as in a laptop. Asking it anything would wake it.
fn nvidia_asleep(root: &str) -> bool {
    let cards: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path().join("device"))
        .filter(|d| std::fs::read_to_string(d.join("vendor")).is_ok_and(|v| v.trim() == "0x10de")).collect();
    !cards.is_empty() && cards.iter().all(|d| std::fs::read_to_string(d.join("power/runtime_status")).is_ok_and(|s| s.trim() == "suspended"))
}

/// The graphics card's temperature, for watching it all the time: NVIDIA's tool is asked only every half
/// minute, and never while the card sleeps.
pub async fn gpu_temperature() -> Option<f64> {
    static NVIDIA: Mutex<Option<(Instant, Option<f64>)>> = Mutex::new(None);
    if let Some(dev) = amd_card(&drm()) {
        return read_amd(&dev).temp;
    }
    if let Some((at, t)) = *NVIDIA.lock()
        && at.elapsed() < Duration::from_secs(30) {
            return t;
        }
    let t = if nvidia_asleep(&drm()) { None } else { gpu(false).await.and_then(|g| g.temp) };
    *NVIDIA.lock() = Some((Instant::now(), t));
    t
}

// ───────────── network ─────────────

/// The network card the internet goes through.
fn main_interface(route: &str) -> Option<String> {
    route.lines().skip(1).filter_map(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        (*c.get(1)? == "00000000" && *c.get(7)? == "00000000").then(|| Some((c.get(6)?.parse::<u32>().ok()?, c[0].to_string())))?
    }).min().map(|x| x.1)
}

/// (received, sent) bytes since the computer started.
fn traffic(dev: &str, name: &str) -> Option<(f64, f64)> {
    let c: Vec<f64> = dev.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':'))?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    Some((*c.first()?, *c.get(8)?))
}

/// Measures the network speed between one call and the next.
#[derive(Default)]
pub struct NetMeter(Option<(String, Instant, (f64, f64))>);

impl NetMeter {
    /// Bytes a second, (down, up). None while offline, and the first time.
    pub fn read(&mut self) -> Option<(f64, f64)> {
        let name = main_interface(&std::fs::read_to_string("/proc/net/route").ok()?);
        let Some(name) = name else { self.0 = None; return None };
        let now = traffic(&std::fs::read_to_string("/proc/net/dev").ok()?, &name)?;
        let before = self.0.replace((name.clone(), Instant::now(), now));
        let (n, at, was) = before?;
        let s = at.elapsed().as_secs_f64();
        (n == name && s > 0.0 && now.0 >= was.0 && now.1 >= was.1).then(|| ((now.0 - was.0) / s, (now.1 - was.1) / s))
    }
    pub fn online(&self) -> bool {
        self.0.is_some()
    }
}

/// "12.3 MB", "640 KB"
pub fn speed(bytes: f64) -> String {
    match bytes {
        b if b >= 999_500_000.0 => format!("{:.1} GB", b / 1e9),
        b if b >= 99_950_000.0 => format!("{:.0} MB", b / 1e6),
        b if b >= 999_500.0 => format!("{:.1} MB", b / 1e6),
        b => format!("{:.0} KB", b / 1e3),
    }
}

// ───────────── storage ─────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub percent: f64,
    pub free: f64, // bytes
}

#[derive(Debug, Clone, PartialEq)]
pub enum Storage {
    Ok(Space),
    Missing,
    NoAnswer,
}

/// Places where drives come and go. The folder can be there without the drive, and would then show the system disk.
fn removable(p: &str) -> bool {
    ["/mnt/", "/media/", "/run/media/", "/net/"].iter().any(|r| format!("{p}/").starts_with(r) && p.len() + 1 > r.len())
}

fn parse_df(text: &str, path: &str) -> Option<Storage> {
    let line = text.lines().nth(1)?;
    let mut c = line.split_whitespace();
    let (used, free): (f64, f64) = (c.next()?.parse().ok()?, c.next()?.parse().ok()?);
    let mount = line.trim_start().split_once(char::is_whitespace)?.1.trim_start().split_once(char::is_whitespace)?.1.trim();
    if removable(path) && !removable(mount) {
        return Some(Storage::Missing);
    }
    Some(Storage::Ok(Space { percent: 100.0 * used / (used + free).max(1.0), free }))
}

/// Drives that didn't answer, and when. Asking one again leaves another stuck process behind, so that waits.
static STUCK: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

pub async fn storage(path: &str) -> Storage {
    if STUCK.lock().get_or_insert_default().get(path).is_some_and(|t| t.elapsed() < Duration::from_secs(120)) {
        return Storage::NoAnswer;
    }
    match tokio::time::timeout(Duration::from_secs(5), run_cmd(&["df", "-B1", "--output=used,avail,target", "--", path])).await {
        Err(_) => {
            STUCK.lock().get_or_insert_default().insert(path.into(), Instant::now());
            Storage::NoAnswer
        }
        Ok(r) => {
            STUCK.lock().get_or_insert_default().remove(path);
            r.ok().and_then(|t| parse_df(&t, path)).unwrap_or(Storage::Missing)
        }
    }
}

/// "62.4 GB", "1.8 TB" (counted the way file managers do, in 1024s)
pub fn size(bytes: f64) -> String {
    let g = bytes / 1073741824.0;
    match g {
        g if g >= 1000.0 => format!("{:.1} TB", g / 1024.0),
        g if g >= 99.95 => format!("{g:.0} GB"),
        g => format!("{g:.1} GB"),
    }
}

/// Drives and network folders that are connected now, for the settings.
fn parse_mounts(text: &str) -> Vec<Value> {
    const NET: [&str; 8] = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "fuse.rclone", "davfs", "fuse.davfs2"];
    const DISK: [&str; 13] = ["ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "zfs", "ntfs", "ntfs3", "fuseblk", "exfat", "vfat", "bcachefs"];
    let mut out = vec![];
    for l in text.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        let (Some(at), Some(kind)) = (c.get(1), c.get(2)) else { continue };
        let net = NET.contains(kind);
        if !(net || DISK.contains(kind)) || at.starts_with("/boot") || at.starts_with("/var/lib/") {
            continue;
        }
        let at = at.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
        let v = json!({"value": at, "label": format!("{at} ({})", if net { "network" } else { "drive" })});
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

pub fn mounts() -> Vec<Value> {
    parse_mounts(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

// ───────────── processor, memory, home disk, temperature ─────────────

pub fn cpu_times() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let parts: Vec<u64> = text.lines().next()?.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    let idle = parts.get(3)? + parts.get(4).unwrap_or(&0);
    Some((idle, parts.iter().sum()))
}

pub fn memory() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let get = |k: &str| text.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok());
    Some(100.0 * (1.0 - get("MemAvailable:")? / get("MemTotal:")?))
}

pub fn disk() -> Option<f64> {
    let home = std::env::var("HOME").unwrap_or("/".into());
    let out = std::process::Command::new("df").args(["-P", &home]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let used: f64 = cols.get(2)?.parse().ok()?;
    let avail: f64 = cols.get(3)?.parse().ok()?;
    Some(100.0 * used / (used + avail))
}

pub fn temperature() -> Option<f64> {
    let mut best: Option<f64> = None;
    for e in std::fs::read_dir(std::env::var("PHOSPHOR_THERMAL").unwrap_or("/sys/class/thermal".into())).ok()?.flatten() {
        let p = e.path();
        if !p.file_name()?.to_string_lossy().starts_with("thermal_zone") {
            continue;
        }
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default().trim().to_lowercase();
        let Some(t) = std::fs::read_to_string(p.join("temp")).ok().and_then(|t| t.trim().parse::<f64>().ok()).map(|t| t / 1000.0) else { continue };
        if ["x86_pkg", "cpu", "k10temp", "tctl", "soc"].iter().any(|k| kind.contains(k)) {
            return Some(t);
        }
        best = Some(best.map_or(t, |b: f64| b.max(t)));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_main_interface() {
        let r = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\nwlan0\t00000000\t01\t3\t0\t0\t600\t00000000\t0\t0\t0\nenp5s0\t00000000\t01\t3\t0\t0\t100\t00000000\t0\t0\t0\nenp5s0\t0001A8C0\t0\t1\t0\t0\t50\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(main_interface(r).as_deref(), Some("enp5s0"));
        assert_eq!(main_interface("Iface\n"), None);
        assert_eq!(traffic("Inter-|\n face |\n  lo: 1 2 3 4 5 6 7 8 9 10\nenp5s0:700 2 0 0 0 0 0 0 900 10\n", "enp5s0"), Some((700.0, 900.0)));
    }

    #[test]
    fn knows_a_missing_drive() {
        let t = "Used Avail Mounted on\n 900 100 /run/media/someone/My NAS\n";
        assert_eq!(parse_df(t, "/run/media/someone/My NAS/old"), Some(Storage::Ok(Space { percent: 90.0, free: 100.0 })));
        assert_eq!(parse_df("U A M\n900 100 /\n", "/mnt/nas"), Some(Storage::Missing));
        assert_eq!(parse_df("U A M\n900 100 /run\n", "/run/media/someone"), Some(Storage::Missing));
        assert!(matches!(parse_df("U A M\n900 100 /\n", "/home/someone"), Some(Storage::Ok(_))));
        let m = parse_mounts("proc /proc proc rw 0 0\n/dev/a / btrfs rw 0 0\n/dev/b /boot ext4 rw 0 0\nnas:/x /mnt/My\\040NAS nfs4 rw 0 0\n");
        assert_eq!(m, vec![json!({"value": "/", "label": "/ (drive)"}), json!({"value": "/mnt/My NAS", "label": "/mnt/My NAS (network)"})]);
    }

    #[test]
    fn writes_numbers_short() {
        assert_eq!((speed(0.0), speed(640_400.0), speed(999_600.0), speed(112_000_000.0)), ("0 KB".into(), "640 KB".into(), "1.0 MB".into(), "112 MB".into()));
        assert_eq!((size(66_000_000_000.0), size(2e12)), ("61.5 GB".into(), "1.8 TB".into()));
        assert_eq!(parse_nvidia("35, 61, 2048, 8192, [N/A]\n").unwrap(), Gpu { busy: Some(35.0), temp: Some(61.0), used: Some(2147483648.0), total: Some(8589934592.0), watts: None });
    }
}
