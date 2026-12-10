//! ccline: fast, dependency-light Claude Code status line.
//! Reads the status JSON on stdin, prints one line. No subprocesses, no network.

use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use unicode_width::UnicodeWidthStr;

const SEP_C: (u8, u8, u8) = (0xD8, 0xDE, 0xE9);
const MODEL_C: (u8, u8, u8) = (0x88, 0xC0, 0xD0);
const CTX_C: (u8, u8, u8) = (0x5E, 0x81, 0xAC);
const GIT_C: (u8, u8, u8) = (0xB4, 0x8E, 0xAD);
const WF_C: (u8, u8, u8) = (0xEB, 0xCB, 0x8B);
const SESS_C: (u8, u8, u8) = (0xA3, 0xBE, 0x8C);

fn paint(c: (u8, u8, u8), s: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{}\x1b[0m", c.0, c.1, c.2, s)
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

// ---------- model / effort / context ----------

fn model(d: &Value) -> Option<String> {
    match d.get("model")? {
        Value::String(s) => Some(s.clone()),
        m => m
            .get("display_name")
            .or_else(|| m.get("id"))
            .and_then(|x| x.as_str())
            .map(String::from),
    }
}

fn effort(d: &Value, home: &Path) -> String {
    if let Some(e) = d.get("effort").and_then(|e| e.get("level")).and_then(|l| l.as_str()) {
        return e.to_string();
    }
    std::fs::read(home.join(".claude/settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|s| s.get("effortLevel").and_then(|l| l.as_str()).map(String::from))
        .unwrap_or_else(|| "default".into())
}

fn context_pct(d: &Value) -> Option<f64> {
    let cw = d.get("context_window")?;
    if let Some(p) = cw.get("used_percentage").and_then(num) {
        return Some(p);
    }
    let size = cw.get("context_window_size").and_then(num).filter(|s| *s > 0.0)?;
    let used = match cw.get("current_usage")? {
        u @ Value::Object(_) => ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
            .iter()
            .filter_map(|k| u.get(*k).and_then(num))
            .sum::<f64>(),
        other => num(other)?,
    };
    Some(used / size * 100.0)
}

fn pct(p: f64) -> String {
    format!("{:.1}%", p)
}

// ---------- git / workflow ----------

fn find_up(start: &Path, name: &str, stop: Option<&Path>) -> Option<PathBuf> {
    let mut dir = start;
    loop {
        if stop == Some(dir) {
            return None;
        }
        let p = dir.join(name);
        if p.exists() {
            return Some(p);
        }
        dir = dir.parent()?;
    }
}

fn parse_head(head: &str) -> Option<String> {
    let h = head.trim();
    if let Some(r) = h.strip_prefix("ref: ") {
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
    }
    if h.len() >= 7 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(h[..7].to_string());
    }
    None
}

fn git_branch(cwd: &Path) -> Option<String> {
    let dotgit = find_up(cwd, ".git", None)?;
    let gitdir = if dotgit.is_file() {
        let t = std::fs::read_to_string(&dotgit).ok()?;
        let p = PathBuf::from(t.trim().strip_prefix("gitdir:")?.trim());
        if p.is_absolute() { p } else { dotgit.parent()?.join(p) }
    } else {
        dotgit
    };
    parse_head(&std::fs::read_to_string(gitdir.join("HEAD")).ok()?)
}

fn in_workflow(cwd: &Path, home: &Path) -> bool {
    find_up(cwd, ".ai", Some(home)).map_or(false, |p| p.is_dir())
}

// ---------- usage windows ----------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// RFC3339 -> epoch seconds. Accepts fractional seconds and Z / +hh:mm offsets.
fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &s[19..];
    if rest.starts_with('.') {
        rest = rest[1..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let off = match rest.as_bytes().first() {
        None | Some(b'Z') | Some(b'z') => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let oh: i64 = rest.get(1..3)?.parse().ok()?;
            let om: i64 = rest.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0);
            let v = oh * 3600 + om * 60;
            if sign == b'+' { v } else { -v }
        }
        _ => return None,
    };
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + se - off)
}

fn epoch_of(v: &Value) -> Option<i64> {
    if let Some(f) = num(v) {
        // seconds, or milliseconds if absurdly large
        return Some(if f > 1e11 { (f / 1000.0) as i64 } else { f as i64 });
    }
    parse_rfc3339(v.as_str()?)
}

fn fmt_remaining(secs: i64) -> String {
    if secs <= 0 {
        return "0m".into();
    }
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{}d{}h{}m", d, h, m)
    } else if h > 0 {
        format!("{}h{}m", h, m)
    } else {
        format!("{}m", m.max(1))
    }
}

struct Window {
    pct: f64,
    reset: Option<i64>,
}

fn window(v: Option<&Value>, pct_keys: &[&str], reset_keys: &[&str]) -> Option<Window> {
    let v = v?;
    let pct = pct_keys.iter().find_map(|k| v.get(*k).and_then(num))?;
    let reset = reset_keys.iter().find_map(|k| v.get(*k).and_then(epoch_of));
    Some(Window { pct, reset })
}

fn usage(d: &Value, home: &Path) -> (Option<Window>, Option<Window>) {
    let rl = d.get("rate_limits").filter(|v| v.is_object());
    let keys = (&["used_percentage", "utilization"][..], &["resets_at"][..]);
    let s = window(rl.and_then(|r| r.get("five_hour")), keys.0, keys.1);
    let w = window(rl.and_then(|r| r.get("seven_day")), keys.0, keys.1);
    if s.is_some() || w.is_some() {
        return (s, w);
    }
    // Fallback: read-only peek at ccstatusline's cache (no network, ever).
    let c = std::fs::read(home.join(".cache/ccstatusline/usage.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    match c {
        Some(c) => (
            window(Some(&c), &["sessionUsage"], &["sessionResetAt"]),
            window(Some(&c), &["weeklyUsage"], &["weeklyResetAt"]),
        ),
        None => (None, None),
    }
}

fn usage_seg(icon: &str, w: &Window, now: i64, c: (u8, u8, u8)) -> String {
    let mut s = format!("{} {}", icon, pct(w.pct));
    if let Some(r) = w.reset {
        s.push(' ');
        s.push_str(&fmt_remaining(r - now));
    }
    paint(c, &s)
}

// ---------- terminal width ----------

#[repr(C)]
struct Winsize {
    row: u16,
    col: u16,
    x: u16,
    y: u16,
}
extern "C" {
    fn ioctl(fd: i32, req: u64, ...) -> i32;
}

fn term_width() -> Option<usize> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "macos")]
    const TIOCGWINSZ: u64 = 0x4008_7468;
    #[cfg(not(target_os = "macos"))]
    const TIOCGWINSZ: u64 = 0x5413;
    if let Some(c) = std::env::var("COLUMNS").ok().and_then(|c| c.parse::<usize>().ok()).filter(|c| *c > 0) {
        return Some(c);
    }
    let tty = std::fs::File::open("/dev/tty").ok()?;
    let mut ws = Winsize { row: 0, col: 0, x: 0, y: 0 };
    let r = unsafe { ioctl(tty.as_raw_fd(), TIOCGWINSZ, &mut ws as *mut Winsize) };
    (r == 0 && ws.col > 0).then_some(ws.col as usize)
}

// ---------- render ----------

fn strip_ansi_width(s: &str) -> usize {
    let mut out = String::with_capacity(s.len());
    let mut in_esc = false;
    for ch in s.chars() {
        match (in_esc, ch) {
            (false, '\x1b') => in_esc = true,
            (true, 'm') => in_esc = false,
            (false, _) => out.push(ch),
            _ => {}
        }
    }
    out.width()
}

fn render(d: &Value, home: &Path, now: i64, width: Option<usize>) -> String {
    let sep = paint(SEP_C, " | ");
    let cwd: PathBuf = d
        .get("workspace")
        .and_then(|w| w.get("current_dir"))
        .or_else(|| d.get("cwd"))
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"));

    let mut left: Vec<String> = Vec::new();
    if let Some(m) = model(d) {
        left.push(paint(MODEL_C, &m));
    }
    left.push(paint(SEP_C, &effort(d, home)));
    if let Some(p) = context_pct(d) {
        left.push(paint(CTX_C, &format!("󰍛 {}", pct(p))));
    }
    left.push(paint(GIT_C, &format!(" {}", git_branch(&cwd).as_deref().unwrap_or("no git"))));
    left.push(if in_workflow(&cwd, home) {
        paint(WF_C, "󰄬 workflow")
    } else {
        paint(WF_C, "proto")
    });

    let (s, w) = usage(d, home);
    let mut right: Vec<String> = Vec::new();
    if let Some(s) = s {
        right.push(usage_seg("󰔟", &s, now, SESS_C));
    }
    if let Some(w) = w {
        right.push(usage_seg("󰃭", &w, now, MODEL_C));
    }

    let l = left.join(&sep);
    let r = right.join(&sep);
    if r.is_empty() {
        return l;
    }
    let gap = match width {
        Some(w) => {
            let budget = w.saturating_sub(40);
            budget.saturating_sub(strip_ansi_width(&l) + strip_ansi_width(&r)).max(2)
        }
        None => 2,
    };
    format!("{}{}{}", l, " ".repeat(gap), r)
}

fn main() {
    let mut buf = Vec::new();
    let _ = std::io::stdin().take(1 << 20).read_to_end(&mut buf);
    let out = match serde_json::from_slice::<Value>(&buf) {
        Ok(d) if d.is_object() => {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            render(&d, &home, now, term_width())
        }
        _ => "\x1b[2mccline: no data\x1b[0m".to_string(),
    };
    let _ = writeln!(std::io::stdout(), "{}", out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn head_parsing() {
        assert_eq!(parse_head("ref: refs/heads/feat/x\n").as_deref(), Some("feat/x"));
        assert_eq!(parse_head("0123456789abcdef0123\n").as_deref(), Some("0123456"));
        assert_eq!(parse_head("garbage"), None);
    }

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-10T16:09:59.550449+00:00"), Some(1_796_918_999));
        assert_eq!(parse_rfc3339("2026-12-10T18:09:59+02:00"), Some(1_796_918_999));
    }

    #[test]
    fn remaining() {
        assert_eq!(fmt_remaining(2 * 3600 + 13 * 60 + 5), "2h13m");
        assert_eq!(fmt_remaining(4 * 86400 + 6 * 3600 + 120), "4d6h2m");
        assert_eq!(fmt_remaining(30), "1m");
        assert_eq!(fmt_remaining(-5), "0m");
    }

    #[test]
    fn rate_limit_variants() {
        let a = json!({"used_percentage": 34, "resets_at": 1000});
        let b = json!({"utilization": "34.4", "resets_at": "1970-01-01T00:16:40Z"});
        let keys = (&["used_percentage", "utilization"][..], &["resets_at"][..]);
        let (wa, wb) = (window(Some(&a), keys.0, keys.1).unwrap(), window(Some(&b), keys.0, keys.1).unwrap());
        assert_eq!((wa.pct, wa.reset), (34.0, Some(1000)));
        assert_eq!((wb.pct, wb.reset), (34.4, Some(1000)));
    }

    #[test]
    fn context_fallback() {
        let d = json!({"context_window": {"context_window_size": 200000,
            "current_usage": {"input_tokens": 1000, "cache_read_input_tokens": 49000, "output_tokens": 9}}});
        assert_eq!(context_pct(&d), Some(25.0));
        assert_eq!(context_pct(&json!({"context_window": {"used_percentage": 12}})), Some(12.0));
        assert_eq!(context_pct(&json!({})), None);
    }
}
