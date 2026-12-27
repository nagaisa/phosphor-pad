//! Small things most plugins need.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::Value;

/// A number from a setting, which may arrive as a number, text or a toggle.
pub fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64 as f64),
        _ => None,
    }
}

/// Seconds since 1970.
pub fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A random id with a prefix.
pub fn uid(prefix: &str) -> String {
    format!("{prefix}{:010x}", rand::random::<u64>() & 0xff_ffff_ffff)
}

/// A helper program the plugin runs and stops itself. It gets its own process group, so Ctrl+C in
/// Phosphor's terminal doesn't make it quit before the plugin has tidied up.
pub fn helper(prog: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(prog);
    #[cfg(unix)]
    c.process_group(0);
    c.kill_on_drop(true);
    c
}

/// Run a program and return its output. Fails if it exits with an error or takes over 30 s.
pub async fn run_cmd(args: &[&str]) -> Result<String> {
    let (prog, rest) = args.split_first().ok_or_else(|| anyhow!("no command"))?;
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(prog).args(rest).stdin(std::process::Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| anyhow!("{prog} took too long"))?
    .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow!("{prog} is not installed") } else { anyhow!("{prog}: {e}") })?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let detail = err.trim().lines().last().unwrap_or("").to_string();
        bail!("{prog} failed{}", if detail.is_empty() { String::new() } else { format!(": {detail}") });
    }
    Ok(text)
}

/// Open a file, folder or link with its default app, detached from Phosphor.
pub fn open_on_computer(target: &str) -> Result<()> {
    let (prog, args): (&str, Vec<&str>) = if cfg!(target_os = "windows") {
        ("cmd", vec!["/c", "start", "", target])
    } else if cfg!(target_os = "macos") {
        ("open", vec![target])
    } else {
        ("xdg-open", vec![target])
    };
    spawn_detached(prog, &args)
}

/// Start a program that keeps running if Phosphor stops.
pub fn spawn_detached(prog: &str, args: &[&str]) -> Result<()> {
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| anyhow!("{prog}: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait(); // reap it
    });
    Ok(())
}
