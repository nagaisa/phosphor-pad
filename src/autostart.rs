//! Start Phosphor at login with a systemd user service (Linux), restarted if it crashes.

use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use phosphor_sdk::run_cmd;

use crate::App;

const TARGET: &str = "graphical-session.target"; // after the desktop is up, so apps and media keys work

fn dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))).ok_or_else(|| anyhow!("no home folder"))?;
    Ok(base.join("systemd/user"))
}

fn supported() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/run/systemd/system").is_dir()
}

/// Quote one word for a unit file: % and $ are special there.
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$"))
}

fn unit(exe: &str, cwd: &str, args: &[String]) -> String {
    let cmd: Vec<String> = std::iter::once(exe.to_string()).chain(args.iter().cloned()).map(|a| quote(&a)).collect();
    format!("[Unit]\nDescription=Phosphor macro deck\nAfter={TARGET}\nPartOf={TARGET}\n\n\
             [Service]\nWorkingDirectory={}\nExecStart={}\nRestart=on-failure\nRestartSec=2\nTimeoutStopSec=8\nKillMode=process\n\n\
             [Install]\nWantedBy={TARGET}\n", cwd.replace('%', "%%"), cmd.join(" "))
}

/// The words of a unit file's ExecStart, as `unit` wrote them.
fn words(unit: &str) -> Vec<String> {
    let line = unit.lines().find_map(|l| l.strip_prefix("ExecStart=")).unwrap_or("");
    let (mut out, mut word, mut quoted) = (vec![], None::<String>, false);
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => { quoted = !quoted; word.get_or_insert_default(); }
            ' ' if !quoted => out.extend(word.take()),
            '\\' => word.get_or_insert_default().extend(it.next()),
            '%' | '$' => { it.next_if_eq(&c); word.get_or_insert_default().push(c); }
            _ => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// The data folder and port of the copy that starts at login, if there is one.
pub fn service_options() -> Option<(PathBuf, Option<u16>)> {
    let words = words(&std::fs::read_to_string(dir().ok()?.join("phosphor.service")).ok()?);
    let after = |name: &str| words.iter().position(|w| w == name).and_then(|i| words.get(i + 1));
    Some((after("--data")?.into(), after("--port").and_then(|p| p.parse().ok())))
}

pub fn status() -> Value {
    let on = dir().is_ok_and(|d| d.join(format!("{TARGET}.wants/phosphor.service")).symlink_metadata().is_ok());
    json!({"supported": supported(), "enabled": on, "service": std::env::var_os("INVOCATION_ID").is_some() && std::env::var_os("PHOSPHOR_TERMINAL").is_none() && std::os::unix::process::parent_id() == systemd_pid().unwrap_or(1)})
}

/// The user's systemd, which is the parent of every user service.
fn systemd_pid() -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{}/comm", std::os::unix::process::parent_id())).ok()?;
    (text.trim() == "systemd").then(std::os::unix::process::parent_id)
}

pub async fn set(app: &App, on: bool) -> Result<()> {
    if !supported() {
        bail!("Starting with the computer needs Linux with systemd");
    }
    let d = dir()?;
    let file = d.join("phosphor.service");
    let wants = d.join(format!("{TARGET}.wants"));
    let link = wants.join("phosphor.service");
    if on {
        let exe = std::env::current_exe()?;
        let exe = exe.to_str().ok_or_else(|| anyhow!("odd program path"))?.trim_end_matches(" (deleted)").to_string(); // rebuilt while running
        let data = std::fs::canonicalize(&app.data_dir)?;
        let web = std::fs::canonicalize(&app.web_dir)?;
        let text = |p: &PathBuf| p.to_str().map(String::from).ok_or_else(|| anyhow!("odd folder name"));
        let args = ["--port".into(), app.port.to_string(), "--host".into(), app.host.clone(), "--data".into(), text(&data)?, "--web".into(), text(&web)?];
        std::fs::create_dir_all(&wants)?;
        std::fs::write(&file, unit(&exe, &text(&std::env::current_dir()?)?, &args))?;
        if link.symlink_metadata().is_err() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&file, &link)?;
        }
    } else {
        for f in [&link, &file] {
            if f.symlink_metadata().is_ok() {
                std::fs::remove_file(f)?;
            }
        }
    }
    let _ = run_cmd(&["systemctl", "--user", "daemon-reload"]).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn unit_quotes_odd_paths() {
        let u = super::unit("/home/a b/100%/phosphor", "/home/a b", &["--data".into(), "/x/$y".into()]);
        assert!(u.contains("ExecStart=\"/home/a b/100%%/phosphor\" \"--data\" \"/x/$$y\"\n"), "{u}");
    }
    #[test]
    fn words_undo_the_quoting() {
        let args = ["--data".to_string(), r#"/x/$y "z" \\ 5%"#.into(), "--port".into(), "7431".into()];
        let w = super::words(&super::unit("/a b/phosphor", "/", &args));
        assert_eq!(w[0], "/a b/phosphor");
        assert_eq!(w[1..], args);
    }
}
