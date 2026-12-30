//! Turn "ctrl+shift+m" into a command for the current platform's key tool.

use anyhow::{anyhow, bail, Result};

pub const MODS: [&str; 4] = ["ctrl", "shift", "alt", "super"];

fn alias(k: &str) -> &str {
    match k {
        "control" => "ctrl", "cmd" | "command" | "win" | "meta" => "super", "option" => "alt",
        "return" => "enter", "escape" => "esc", "del" => "delete", "pgup" => "pageup", "pgdn" => "pagedown",
        "minus" => "-", "equal" | "equals" => "=", "comma" => ",", "period" | "dot" => ".", "slash" => "/", "backslash" => "\\",
        "semicolon" => ";", "quote" | "apostrophe" => "'", "backquote" | "grave" => "`",
        other => other,
    }
}

/// The key a character is on, on a US keyboard, and whether it needs Shift.
pub fn char_key(c: char) -> Option<(String, bool)> {
    const SHIFTED: &str = "!1@2#3$4%5^6&7*8(9)0_-+={[}]:;\"'~`|\\<,>.?/";
    if c.is_ascii_uppercase() {
        return Some((c.to_ascii_lowercase().to_string(), true));
    }
    match c {
        ' ' => return Some(("space".into(), false)),
        '\n' => return Some(("enter".into(), false)),
        '\t' => return Some(("tab".into(), false)),
        _ => {}
    }
    let pairs: Vec<char> = SHIFTED.chars().collect();
    if let Some(p) = pairs.chunks(2).find(|p| p[0] == c) {
        return Some((p[1].to_string(), true));
    }
    ev(&c.to_string()).map(|_| (c.to_string(), false))
}

pub fn parse(combo: &str) -> Result<(Vec<String>, Vec<String>)> {
    // "ctrl++": the last + is the key itself
    let combo = combo.trim();
    let combo = match combo.strip_suffix('+') {
        Some(rest) if rest.is_empty() || rest.trim_end().ends_with('+') => format!("{rest}plus"),
        _ => combo.to_string(),
    };
    let parts: Vec<String> = combo.split('+').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| alias(&s).to_string()).collect();
    if parts.is_empty() {
        bail!("No keys set");
    }
    let mut mods: Vec<String> = parts.iter().filter(|p| MODS.contains(&p.as_str())).cloned().collect();
    let mut keys: Vec<String> = parts.iter().filter(|p| !MODS.contains(&p.as_str())).cloned().collect();
    if keys.is_empty() {
        keys.push(mods.pop().unwrap());
    }
    // "?" is Shift and /
    for k in &mut keys {
        let c = if k == "plus" { Some('+') } else { Some(k.as_str()).filter(|k| k.chars().count() == 1).and_then(|k| k.chars().next()) };
        if let Some((key, true)) = c.and_then(char_key) {
            *k = key;
            if !mods.iter().any(|m| m == "shift") {
                mods.push("shift".into());
            }
        }
    }
    Ok((mods, keys))
}

fn xsym(k: &str) -> String {
    let s = match k {
        "enter" => "Return", "esc" => "Escape", "space" => "space", "tab" => "Tab", "backspace" => "BackSpace", "delete" => "Delete",
        "insert" => "Insert", "home" => "Home", "end" => "End", "pageup" => "Prior", "pagedown" => "Next", "up" => "Up", "down" => "Down",
        "left" => "Left", "right" => "Right", "print" | "printscreen" => "Print", "capslock" => "Caps_Lock", "menu" => "Menu",
        "ctrl" => "Control_L", "shift" => "Shift_L", "alt" => "Alt_L", "super" => "Super_L",
        "volumeup" => "XF86AudioRaiseVolume", "volumedown" => "XF86AudioLowerVolume", "mute" => "XF86AudioMute",
        "playpause" => "XF86AudioPlay", "next" => "XF86AudioNext", "previous" => "XF86AudioPrev",
        "-" => "minus", "=" => "equal", "[" => "bracketleft", "]" => "bracketright", ";" => "semicolon", "'" => "apostrophe", "`" => "grave",
        "\\" => "backslash", "," => "comma", "." => "period", "/" => "slash", "numlock" => "Num_Lock", "scrolllock" => "Scroll_Lock", "pause" => "Pause",
        "kpplus" => "KP_Add", "kpminus" => "KP_Subtract", "kpmultiply" => "KP_Multiply", "kpdivide" => "KP_Divide", "kpdot" => "KP_Decimal", "kpenter" => "KP_Enter",
        _ if k.len() == 3 && k.starts_with("kp") => return format!("KP_{}", &k[2..]),
        _ if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => return k.to_uppercase(),
        _ => k,
    };
    s.to_string()
}

/// clear: let go of the modifiers held on the real keyboard first. Not while Phosphor holds one itself.
pub fn xdotool(mods: &[String], keys: &[String], clear: bool) -> Result<Vec<String>> {
    let combo: Vec<String> = mods.iter().cloned().chain(keys.iter().map(|k| xsym(k))).collect();
    let mut a = vec!["xdotool".to_string(), "key".into()];
    if clear {
        a.push("--clearmodifiers".into());
    }
    a.push(combo.join("+"));
    Ok(a)
}

/// Only push keys down, or only let them go.
pub fn xdotool_hold(keys: &[String], down: bool) -> Vec<String> {
    let mut a = vec!["xdotool".to_string()];
    for k in keys {
        a.extend([if down { "keydown" } else { "keyup" }.into(), xsym(k)]);
    }
    a
}

pub fn wtype(mods: &[String], keys: &[String]) -> Result<Vec<String>> {
    let wm = |m: &str| if m == "super" { "logo".to_string() } else { m.to_string() };
    let mut a = vec!["wtype".to_string()];
    for m in mods {
        a.extend(["-M".into(), wm(m)]);
    }
    for k in keys {
        a.extend(["-k".into(), xsym(k)]);
    }
    for m in mods.iter().rev() {
        a.extend(["-m".into(), wm(m)]);
    }
    Ok(a)
}

/// linux/input-event-codes.h
pub fn ev(k: &str) -> Option<u32> {
    let rows = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
    let starts = [16, 30, 44];
    for (row, start) in rows.iter().zip(starts) {
        if k.len() == 1
            && let Some(i) = row.find(k) {
                return Some(start + i as u32);
            }
    }
    if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) {
        let d: u32 = k.parse().ok()?;
        return Some(if d == 0 { 11 } else { 1 + d });
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return match n {
            1..=10 => Some(58 + n),
            11 => Some(87),
            12 => Some(88),
            13..=24 => Some(170 + n),
            _ => None,
        };
    }
    Some(match k {
        "esc" => 1, "-" => 12, "=" => 13, "backspace" => 14, "tab" => 15, "[" => 26, "]" => 27, "enter" => 28, "ctrl" => 29,
        ";" => 39, "'" => 40, "`" => 41, "shift" => 42, "\\" => 43, "," => 51, "." => 52, "/" => 53, "alt" => 56, "space" => 57,
        "capslock" => 58, "print" | "printscreen" => 99, "home" => 102, "up" => 103, "pageup" => 104, "left" => 105, "right" => 106,
        "end" => 107, "down" => 108, "pagedown" => 109, "insert" => 110, "delete" => 111, "mute" => 113, "volumedown" => 114,
        "volumeup" => 115, "numlock" => 69, "scrolllock" => 70, "pause" => 119,
        "kp7" => 71, "kp8" => 72, "kp9" => 73, "kpminus" => 74, "kp4" => 75, "kp5" => 76, "kp6" => 77, "kpplus" => 78, "kp1" => 79, "kp2" => 80,
        "kp3" => 81, "kp0" => 82, "kpdot" => 83, "kpenter" => 96, "kpdivide" => 98, "kpmultiply" => 55, "super" => 125, "menu" => 139, "next" => 163, "playpause" => 164, "previous" => 165,
        _ => return None,
    })
}

pub fn codes<'a>(keys: impl IntoIterator<Item = &'a String>) -> Result<Vec<u32>> {
    keys.into_iter().map(|k| ev(k).ok_or_else(|| anyhow!("Phosphor doesn't know the key \"{k}\""))).collect()
}

pub fn ydotool_hold(keys: &[String], down: bool) -> Result<Vec<String>> {
    let mut a = vec!["ydotool".to_string(), "key".into()];
    a.extend(codes(keys)?.iter().map(|c| format!("{c}:{}", u8::from(down))));
    Ok(a)
}

pub fn ydotool(mods: &[String], keys: &[String]) -> Result<Vec<String>> {
    let codes = codes(mods.iter().chain(keys))?;
    let mut a = vec!["ydotool".to_string(), "key".into()];
    a.extend(codes.iter().map(|c| format!("{c}:1")));
    a.extend(codes.iter().rev().map(|c| format!("{c}:0")));
    Ok(a)
}

pub fn mac(mods: &[String], keys: &[String]) -> Result<Vec<String>> {
    let code = |k: &str| -> Option<u32> {
        Some(match k {
            "enter" => 36, "esc" => 53, "tab" => 48, "space" => 49, "backspace" => 51, "delete" => 117, "up" => 126, "down" => 125,
            "left" => 123, "right" => 124, "home" => 115, "end" => 119, "pageup" => 116, "pagedown" => 121,
            "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97, "f7" => 98, "f8" => 100, "f9" => 101,
            "f10" => 109, "f11" => 103, "f12" => 111,
            "kp0" => 82, "kp1" => 83, "kp2" => 84, "kp3" => 85, "kp4" => 86, "kp5" => 87, "kp6" => 88, "kp7" => 89, "kp8" => 91, "kp9" => 92,
            "kpdot" => 65, "kpmultiply" => 67, "kpplus" => 69, "kpdivide" => 75, "kpenter" => 76, "kpminus" => 78, _ => return None,
        })
    };
    let using: Vec<&str> = mods.iter().map(|m| match m.as_str() { "ctrl" => "control down", "shift" => "shift down", "alt" => "option down", _ => "command down" }).collect();
    let u = if using.is_empty() { String::new() } else { format!(" using {{{}}}", using.join(", ")) };
    let stmts: Vec<String> = keys.iter().map(|k| match code(k) { Some(c) => format!("key code {c}{u}"), None => format!("keystroke \"{k}\"{u}") }).collect();
    Ok(vec!["osascript".into(), "-e".into(), format!("tell application \"System Events\" to {}", stmts.join(" & "))])
}

pub fn win_escape(text: &str) -> String {
    text.chars().map(|c| if "+^%~(){}[]".contains(c) { format!("{{{c}}}") } else { c.to_string() }).collect()
}

pub fn sendkeys(seq: &str) -> Vec<String> {
    vec!["powershell".into(), "-NoProfile".into(), "-Command".into(),
         format!("(New-Object -ComObject WScript.Shell).SendKeys('{}')", seq.replace('\'', "''"))]
}

pub fn windows(mods: &[String], keys: &[String]) -> Result<Vec<String>> {
    if mods.iter().any(|m| m == "super") {
        bail!("The Windows key can't be sent this way");
    }
    let prefix: String = mods.iter().map(|m| match m.as_str() { "ctrl" => "^", "shift" => "+", _ => "%" }).collect();
    let body: String = keys.iter().map(|k| match k.as_str() {
        "enter" => "{ENTER}".into(), "esc" => "{ESC}".into(), "tab" => "{TAB}".into(), "space" => " ".into(), "backspace" => "{BACKSPACE}".into(),
        "delete" => "{DELETE}".into(), "up" => "{UP}".into(), "down" => "{DOWN}".into(), "left" => "{LEFT}".into(), "right" => "{RIGHT}".into(),
        "home" => "{HOME}".into(), "end" => "{END}".into(), "pageup" => "{PGUP}".into(), "pagedown" => "{PGDN}".into(), "print" => "{PRTSC}".into(),
        // no numpad of its own here: the same characters
        "kpenter" => "{ENTER}".into(), "kpplus" => "{+}".into(), "kpminus" => "-".into(), "kpmultiply" => "*".into(), "kpdivide" => "/".into(), "kpdot" => ".".into(),
        _ if k.len() == 3 && k.starts_with("kp") => k[2..].to_string(),
        _ if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => format!("{{{}}}", k.to_uppercase()),
        _ => win_escape(k),
    }).collect();
    Ok(sendkeys(&if prefix.is_empty() { body } else { format!("{prefix}({body})") }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combos() {
        let (m, k) = parse("Ctrl+Shift+M").unwrap();
        assert_eq!(xdotool(&m, &k, true).unwrap().last().unwrap(), "ctrl+shift+m");
        assert_eq!(ydotool(&m, &k).unwrap()[2..], ["29:1", "42:1", "50:1", "50:0", "42:0", "29:0"]);
        let (m, k) = parse("super").unwrap();
        assert!(m.is_empty() && k == ["super"]);
        assert_eq!(xdotool(&[], &["f5".into()], true).unwrap()[3], "F5");
        assert_eq!(xdotool(&[], &["kp7".into()], false).unwrap(), ["xdotool", "key", "KP_7"]);
        assert_eq!(xdotool(&[], &["-".into()], false).unwrap()[2], "minus");
    }

    #[test]
    fn symbols() {
        let p = |s: &str| { let (m, k) = parse(s).unwrap(); format!("{}|{}", m.join("+"), k.join("+")) };
        assert_eq!(p("ctrl++"), "ctrl+shift|=");
        assert_eq!(p("+"), "shift|=");
        assert_eq!(p("ctrl+minus"), "ctrl|-");
        assert_eq!(p("?"), "shift|/");
        assert_eq!(p("Ctrl+kpplus"), "ctrl|kpplus");
        assert_eq!(p("ctrl+"), "|ctrl");
        // everything on a US keyboard can be typed
        for c in ' '..='~' {
            let (k, _) = char_key(c).unwrap_or_else(|| panic!("{c}"));
            assert!(ev(&k).is_some(), "{c} is on {k}");
        }
        assert_eq!(char_key('A'), Some(("a".into(), true)));
        assert_eq!(char_key('"'), Some(("'".into(), true)));
        assert_eq!(char_key('é'), None);
        for k in ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "plus", "minus", "multiply", "divide", "dot", "enter"] {
            assert!(ev(&format!("kp{k}")).is_some());
        }
    }
}
