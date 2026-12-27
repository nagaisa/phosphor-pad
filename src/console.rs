//! Ctrl+R in the terminal Phosphor runs in: stop cleanly and start again, with the same options and, if it
//! was rebuilt, the new version. It's the same process throughout, so the terminal and systemd keep hold of it.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::Notify;

static AGAIN: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
static PAUSE: AtomicU64 = AtomicU64::new(20); // half seconds
static ASKED: Notify = Notify::const_new();
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// Remember where the program is: after a rebuild the system no longer says.
pub fn init() {
    if let Ok(p) = std::env::current_exe() {
        let _ = PROGRAM.set(p);
    }
}

/// Stop and start again: Ctrl+R, the Restart Phosphor key, or the button in Settings.
pub fn restart() -> anyhow::Result<()> {
    can_restart()?;
    if !AGAIN.swap(true, Ordering::SeqCst) {
        ASKED.notify_one();
    }
    Ok(())
}

pub fn can_restart() -> anyhow::Result<()> {
    if cfg!(not(unix)) {
        anyhow::bail!("Restarting from here doesn't work on this system");
    }
    if !PROGRAM.get().is_some_and(|p| p.is_file()) {
        anyhow::bail!("Can't restart: the program isn't there right now (still building?)");
    }
    Ok(())
}

/// How long to rest before starting again (Settings → Device), in seconds.
pub fn set_pause(seconds: f64) {
    PAUSE.store((seconds.clamp(0.0, 60.0) * 2.0).round() as u64, Ordering::SeqCst);
}

/// Resolves when Ctrl+R is pressed.
pub async fn restart_asked() {
    ASKED.notified().await;
}

/// Everything is tidied up: nothing left to hurry along.
pub fn stopped() -> bool {
    STOPPED.load(Ordering::SeqCst)
}

pub fn restarting() -> bool {
    AGAIN.load(Ordering::SeqCst)
}

/// Leaves the terminal as it was found, then ends the program, or starts it again if that was asked.
pub fn finish(code: i32) -> ! {
    restore();
    #[cfg(unix)]
    if restarting() && let Some(program) = PROGRAM.get() {
        use std::os::unix::process::CommandExt;
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let e = std::process::Command::new(program).args(args).exec(); // only returns if it failed
        eprintln!("  couldn't start again: {e}");
        std::process::exit(1);
    }
    std::process::exit(code)
}

#[cfg(not(unix))]
pub fn watch() -> bool { false }
#[cfg(not(unix))]
pub fn restore() {}

#[cfg(unix)]
pub use tty::{restore, watch};

#[cfg(unix)]
mod tty {
    use super::*;
    use parking_lot::Mutex;

    const CTRL_R: u8 = 0x12;
    static BEFORE: Mutex<Option<libc::termios>> = Mutex::new(None);

    /// In the background, touching the terminal would suspend the program.
    fn in_front() -> bool {
        unsafe { libc::tcgetpgrp(0) == libc::getpgrp() }
    }

    /// Keys arrive one by one and unechoed. Ctrl+C and Ctrl+Z keep working as signals.
    fn listen() {
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 { return; }
            BEFORE.lock().get_or_insert(t);
            t.c_lflag &= !(libc::ICANON | libc::ECHO | libc::IEXTEN);
            t.c_cc[libc::VMIN] = 1;
            t.c_cc[libc::VTIME] = 0;
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
    }

    pub fn restore() {
        if let Some(t) = BEFORE.lock().take() && in_front() {
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &t); }
        }
    }

    /// Starts listening for Ctrl+R. False without a terminal (started at login, for instance).
    pub fn watch() -> bool {
        if unsafe { libc::isatty(0) } != 1 { return false; }
        std::thread::spawn(|| {
            let mut front = false;
            while !restarting() {
                let was = std::mem::replace(&mut front, in_front());
                if !front { std::thread::sleep(std::time::Duration::from_secs(1)); continue; }
                if !was { listen(); }
                let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
                if unsafe { libc::poll(&mut p, 1, 1000) } <= 0 { continue; }
                if p.revents & libc::POLLIN == 0 { return; } // the terminal is gone
                if !in_front() { continue; }
                let mut buf = [0u8; 64];
                let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 { return; }
                if !buf[..n as usize].contains(&CTRL_R) { continue; }
                if let Err(e) = restart() { println!("  {e}"); }
            }
        });
        true
    }

    /// A short rest between stopping and starting, so decks get to show it. Ctrl+C now simply quits.
    pub fn nap() {
        restore();
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if s != libc::SIGHUP || !crate::farewell::hangup_ignored() { unsafe { libc::signal(s, libc::SIG_DFL); } }
        }
        let halves = PAUSE.load(Ordering::SeqCst);
        if halves == 0 { return; }
        use std::io::Write;
        let mut out = std::io::stdout();
        let _ = write!(out, "  sleeping ");
        for _ in 0..halves {
            let _ = write!(out, "▪").and_then(|_| out.flush());
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let _ = writeln!(out, " waking up");
    }

    /// Helpers that were just stopped are still this process's children after starting again: collect them.
    pub fn reap() {
        std::thread::sleep(std::time::Duration::from_millis(50));
        while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
    }
}

/// Called with everything stopped.
pub fn end() -> ! {
    STOPPED.store(true, Ordering::SeqCst);
    #[cfg(unix)]
    if restarting() { tty::reap(); tty::nap(); }
    finish(0)
}
