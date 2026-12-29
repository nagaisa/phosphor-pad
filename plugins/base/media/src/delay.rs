//! How long after the station you hear a radio stream, measured: the station's public stream is fetched for a moment
//! and its loudness, 50 times a second, is laid over that of what the player is playing. Where they match is the delay.
//!
//! Only the player's own sound is listened to (not calls, games or the microphone), only for some seconds after
//! tuning in, and nothing of it is kept or sent. Needs pactl, parec and ffmpeg.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::mpris::now;

const RATE: usize = 8000;
const FRAME: usize = RATE / 50;
const STEP: f64 = 1.0 / 50.0;
const LONG: f64 = 15.0; // seconds that are enough to be sure by themselves
/// The stream reaches us about this long after the station's own clock.
const ON_THE_WAY: f64 = 0.3;

/// Sound coming in: how loud each frame was, and when the first one was "now".
#[derive(Default)]
struct Track {
    loud: Vec<f32>,
    start: f64,
}

fn parent(pid: u32) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

/// Is `pid` this program, or something it started? (Browsers play sound from a helper.)
fn belongs(mut pid: u32, to: u32) -> bool {
    for _ in 0..6 {
        if pid == to {
            return true;
        }
        match parent(pid) {
            Some(p) if p > 1 => pid = p,
            _ => return false,
        }
    }
    false
}

/// The player's stream in the sound server: one that's playing, by name if it has several.
fn pick(list: &Value, title: &str, ours: impl Fn(u32) -> bool) -> Option<u64> {
    let mine: Vec<&Value> = list.as_array()?.iter().filter(|s| {
        s["corked"] != true && s["properties"]["application.process.id"].as_str().and_then(|p| p.parse().ok()).is_some_and(&ours)
    }).collect();
    let named = mine.iter().find(|s| !title.is_empty() && s["properties"]["media.name"].as_str().is_some_and(|n| n.contains(title)));
    named.or(mine.first())?["index"].as_u64()
}

async fn follow(mut cmd: Command, to: Arc<Mutex<Track>>) -> Result<()> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let (mut buf, mut rest, mut samples) = (vec![0u8; 32768], Vec::<u8>::new(), 0usize);
    let mut start = f64::MAX;
    loop {
        let n = out.read(&mut buf).await?;
        if n == 0 {
            bail!("the sound stopped");
        }
        rest.extend_from_slice(&buf[..n]);
        // it comes in bursts, never early: the soonest arrival is the true one
        start = start.min(now() - (samples + rest.len() / 2) as f64 / RATE as f64);
        let whole = rest.len() / (FRAME * 2) * (FRAME * 2);
        let loud: Vec<f32> = rest[..whole].chunks_exact(FRAME * 2).map(|f| {
            let e: f32 = f.chunks_exact(2).map(|b| (i16::from_le_bytes([b[0], b[1]]) as f32).powi(2)).sum();
            (e / FRAME as f32 + 30.0).log10()
        }).collect();
        samples += whole / 2;
        rest.drain(..whole);
        let mut t = to.lock();
        t.loud.extend(loud);
        t.start = start;
    }
}

/// Changes in loudness: each frame against the second around it.
fn shape(loud: &[f32]) -> Vec<f32> {
    let mut sum = vec![0f64; loud.len() + 1];
    for (i, l) in loud.iter().enumerate() {
        sum[i + 1] = sum[i] + *l as f64;
    }
    (0..loud.len()).map(|i| {
        let (a, b) = (i.saturating_sub(25), (i + 25).min(loud.len()));
        (loud[i] - ((sum[b] - sum[a]) / (b - a) as f64) as f32).clamp(-1.5, 1.5)
    }).collect()
}

/// How much later `heard` is than `station`, in seconds, if they're clearly the same sound for `secs` seconds.
fn compare(heard: &Track, station: &Track, secs: f64) -> Option<f64> {
    let (h, s) = (shape(&heard.loud), shape(&station.loud));
    let overlap = (secs / STEP) as i64;
    let base = ((heard.start - station.start) / STEP).round() as i64; // heard frame i is at the time of station frame i + base
    let mut all: Vec<(f32, i64)> = vec![];
    for lag in -(8 * 50)..=(60 * 50) {
        let d = base - lag;
        let (from, to) = ((-d).max(0), (h.len() as i64).min(s.len() as i64 - d));
        if to - from < overlap {
            continue;
        }
        let (a, b) = (&h[from as usize..to as usize], &s[(from + d) as usize..(to + d) as usize]);
        let (mut ab, mut aa, mut bb) = (0f32, 0f32, 0f32);
        for (x, y) in a.iter().zip(b) {
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        let quiet = 0.002 * a.len() as f32; // silence matches everything
        if aa > quiet && bb > quiet {
            all.push((ab / (aa * bb).sqrt(), lag));
        }
    }
    let best = all.iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    let next = all.iter().filter(|c| (c.1 - best.1).abs() > 15).map(|c| c.0).fold(0.0, f32::max); // the beat matches itself a little too
    // a few seconds can look like others by chance: be stricter
    let (enough, clear) = if secs < LONG { (0.85, 1.25) } else { (0.55, 1.4) };
    (best.0 > enough && best.0 > next * clear).then_some(best.1 as f64 * STEP)
}

/// Where the station can be heard: its plain stream, which arrives as it's made, and its HLS one, which has the last
/// 20 seconds or so ready to fetch.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Streams {
    pub plain: String,
    pub hls: Option<String>,
    /// Players get the HLS one unless they ask otherwise.
    pub hls_first: bool,
}

/// A guess from the HLS playlist, at once: it says how long its pieces are, and players start three pieces back.
pub async fn guess(http: &reqwest::Client, streams: &Streams) -> Option<f64> {
    let url = url::Url::parse(streams.hls.as_deref().filter(|_| streams.hls_first)?).ok()?;
    let get = async |u: url::Url| http.get(u).timeout(Duration::from_secs(5)).send().await.ok()?.error_for_status().ok()?.text().await.ok();
    let mut text = get(url.clone()).await?;
    if !text.contains("#EXT-X-TARGETDURATION:") {
        let first = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?; // a list of qualities
        text = get(url.join(first).ok()?).await?;
    }
    from_playlist(&text)
}
fn from_playlist(text: &str) -> Option<f64> {
    let piece: f64 = text.lines().find_map(|l| l.strip_prefix("#EXT-X-TARGETDURATION:"))?.trim().parse().ok()?;
    (piece > 0.0 && piece <= 15.0).then_some(piece * 3.0 + ON_THE_WAY)
}

/// Measures it, for the player with this process id. `found` gets a first answer after some 5 seconds and a finer one
/// after 20, and says whether to go on; so does `still`, asked all the time.
pub async fn measure(pid: u32, title: &str, streams: &Streams, still: impl Fn() -> bool, found: impl Fn(f64) -> bool) -> Result<()> {
    let out = Command::new("pactl").args(["-f", "json", "list", "sink-inputs"]).kill_on_drop(true).output().await?;
    let list: Value = serde_json::from_slice(&out.stdout)?;
    let index = pick(&list, title, |p| belongs(p, pid)).ok_or_else(|| anyhow!("its sound wasn't found"))?;
    let rate = RATE.to_string();
    let mut hear = Command::new("parec");
    hear.args([&format!("--monitor-stream={index}"), "--raw", "--format=s16le", &format!("--rate={rate}"), "--channels=1", "--latency-msec=40", "--client-name=Phosphor radio delay"]);
    let fetch = |before: &[&str], url: &str| {
        let mut c = Command::new("ffmpeg");
        c.args(["-nostdin", "-loglevel", "error"]).args(before).args(["-i", url, "-vn", "-ac", "1", "-ar", &rate, "-flush_packets", "1", "-f", "s16le", "-"]);
        c
    };
    let [heard, plain, hls]: [Arc<Mutex<Track>>; 3] = Default::default();
    let check = async {
        let began = std::time::Instant::now();
        let mut early = false;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !still() {
                bail!("it stopped or tuned in again");
            }
            let t = began.elapsed().as_secs_f64();
            if t > 80.0 {
                if early {
                    return Ok(());
                }
                bail!("no clear match");
            }
            let copy = |t: &Mutex<Track>| { let t = t.lock(); Track { loud: t.loud.clone(), start: t.start } };
            let (h, p, l) = (copy(&heard), copy(&plain), copy(&hls));
            let secs = h.loud.len() as f64 * STEP;
            if secs < 3.5 || (early && secs < 20.0) {
                continue;
            }
            let d = tokio::task::spawn_blocking(move || {
                // the HLS one says what is heard, wherever that is in the last seconds; the plain one says when that was made
                let by_hls = || Some(compare(&h, &l, (secs * 0.9).min(LONG))? + compare(&l, &p, 5.0)?);
                by_hls().or_else(|| compare(&h, &p, LONG))
            }).await?;
            if let Some(d) = d {
                if !found((d + ON_THE_WAY).max(0.0)) {
                    bail!("it stopped or tuned in again");
                }
                if secs >= 20.0 {
                    return Ok(());
                }
                early = true;
            }
        }
    };
    let history = async {
        if let Some(u) = &streams.hls {
            let _ = follow(fetch(&["-live_start_index", "0"], u), hls.clone()).await; // without it, it takes longer
        }
        std::future::pending::<()>().await
    };
    tokio::select! {
        r = check => r,
        r = follow(hear, heard.clone()) => Err(r.err().unwrap_or_else(|| anyhow!("nothing heard"))),
        r = follow(fetch(&[], &streams.plain), plain.clone()) => Err(r.err().unwrap_or_else(|| anyhow!("no stream"))),
        _ = history => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Loudness that wanders like music does, the same for the same moment.
    fn at(i: i64) -> f32 {
        let r = |n: i64| { let x = (n as u64).wrapping_mul(0x9E3779B97F4A7C15); ((x ^ (x >> 31)).wrapping_mul(0xBF58476D1CE4E5B9) >> 40) as f32 / 16_777_216.0 };
        5.0 + r(i / 7) + 0.6 * r(i / 31 + 9000) + if i.rem_euclid(25) < 4 { 0.8 } else { 0.0 }
    }
    fn track(start: f64, late: f64, secs: usize) -> Track {
        Track { start, loud: (0..secs * 50).map(|i| at(((start - late) * 50.0).round() as i64 + i as i64)).collect() }
    }

    #[test]
    fn finds_the_delay() {
        for late in [0.4, 7.0, 11.8] {
            let d = compare(&track(1000.0, late, 40), &track(999.0, 0.0, 41), LONG).unwrap();
            assert!((d - late).abs() < 0.05, "{d} for {late}");
        }
        assert!(compare(&track(1000.0, 0.0, 40), &track(5000.0, 4000.0 + 9e5, 41), LONG).is_none()); // something else playing
        let silent = Track { start: 1000.0, loud: vec![1.5; 2000] };
        assert!(compare(&silent, &track(1000.0, 0.0, 40), LONG).is_none());
        assert!(compare(&track(1000.0, 5.0, 10), &track(1000.0, 0.0, 10), LONG).is_none()); // too short to say
        // four seconds, against the last twenty
        let d = compare(&track(1000.0, 12.0, 4), &track(980.0, 1.0, 24), 3.5).unwrap();
        assert!((d - 11.0).abs() < 0.05, "{d}");
        assert!(compare(&track(1000.0, 12.0, 4), &track(9980.0, 1.0, 24), 3.5).is_none());
    }
    #[test]
    fn guesses_from_the_playlist() {
        assert_eq!(from_playlist("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\na.ts"), Some(12.0 + ON_THE_WAY));
        assert_eq!(from_playlist("<html>"), None);
    }
    #[test]
    fn picks_the_players_sound() {
        let s = |i: u64, pid: &str, name: &str, corked: bool| json!({"index": i, "corked": corked, "properties": {"application.process.id": pid, "media.name": name}});
        let l = json!([s(1, "10", "Call", false), s(2, "20", "Old tab", true), s(3, "20", "Notifications", false), s(4, "20", "Song", false)]);
        assert_eq!(pick(&l, "Song", |p| p == 20), Some(4));
        assert_eq!(pick(&l, "Else", |p| p == 20), Some(3));
        assert_eq!(pick(&l, "Song", |p| p == 30), None);
        assert!(belongs(std::process::id(), std::process::id()) && !belongs(1, std::process::id()));
    }
}
