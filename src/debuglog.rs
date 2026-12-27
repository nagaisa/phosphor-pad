//! Logging: everything goes to the terminal as usual, and the last lines are also kept in memory so
//! Settings → Device → Server log can show them on any device. Verbose logging can be switched on
//! and off while Phosphor runs.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{reload, EnvFilter, Registry};

const KEEP: usize = 400;
const NORMAL: &str = "info,zbus=warn";
const VERBOSE: &str = "debug,hyper=info,hyper_util=info,zbus=info,reqwest=info,tungstenite=info,tokio_tungstenite=info";

struct Ring {
    lines: Mutex<VecDeque<(u64, String)>>,
    next: AtomicU64,
}

static RING: OnceLock<Ring> = OnceLock::new();
static FILTER: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();
static VERBOSE_ON: AtomicBool = AtomicBool::new(false);

fn ring() -> &'static Ring {
    RING.get_or_init(|| Ring { lines: Mutex::new(VecDeque::new()), next: AtomicU64::new(1) })
}

/// Set up logging. `RUST_LOG` still wins if it is set.
pub fn init(verbose: bool) {
    VERBOSE_ON.store(verbose, Ordering::Relaxed);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(if verbose { VERBOSE } else { NORMAL }));
    let (filter, handle) = reload::Layer::new(filter);
    let _ = FILTER.set(handle);
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false).compact().with_writer(Tee))
        .init();
}

pub fn verbose() -> bool {
    VERBOSE_ON.load(Ordering::Relaxed)
}

pub fn set_verbose(on: bool) {
    if let Some(h) = FILTER.get() {
        let _ = h.modify(|f| *f = EnvFilter::new(if on { VERBOSE } else { NORMAL }));
        VERBOSE_ON.store(on, Ordering::Relaxed);
        tracing::info!("verbose logging {}", if on { "on" } else { "off" });
    }
}

/// Lines after sequence number `after` (0 = everything kept), oldest first.
pub fn since(after: u64) -> Vec<(u64, String)> {
    ring().lines.lock().iter().filter(|(n, _)| *n > after).cloned().collect()
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            for c in it.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Writes each log event to stderr and into the ring.
#[derive(Clone, Copy)]
struct Tee;

struct TeeWriter(Vec<u8>);

impl<'a> MakeWriter<'a> for Tee {
    type Writer = TeeWriter;
    fn make_writer(&'a self) -> TeeWriter {
        TeeWriter(Vec::with_capacity(160))
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for TeeWriter {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let _ = std::io::stderr().write_all(&self.0);
        let text = strip_ansi(&String::from_utf8_lossy(&self.0));
        let r = ring();
        let mut lines = r.lines.lock();
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            lines.push_back((r.next.fetch_add(1, Ordering::Relaxed), l.to_string()));
        }
        while lines.len() > KEEP {
            lines.pop_front();
        }
    }
}
