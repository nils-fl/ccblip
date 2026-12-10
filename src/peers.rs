//! Links to other Claude Code sessions: who this session has sent messages to
//! or received messages from recently, and whether those sessions are running.
//!
//! Sources (all local files, no subprocesses):
//! - this session's transcript: outgoing `SendMessage` tool calls and incoming
//!   `origin.kind == "peer"` messages from another session's socket,
//! - `~/.claude/sessions/<pid>.json`: the registry of running sessions.
//!
//! The transcript is scanned incrementally; a small per-session cache file
//! remembers how far we got, so a render normally only reads the cache.

use crate::{paint, parse_rfc3339, CRIT_C, SEP_C, SESS_C, WARN_C};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A link counts as current for this long after its last message.
pub const WINDOW_SECS: i64 = 30 * 60;
const MAX_SHOWN: usize = 3;
const LINK_C: (u8, u8, u8) = (0x81, 0xA1, 0xC1);

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Last message times (epoch seconds, 0 = never) per peer name.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Seen {
    pub inn: i64,
    pub out: i64,
}

/// `"analytics [ee1c02]"` -> `"analytics"`.
pub fn peer_name(raw: &str) -> &str {
    raw.split(" [").next().unwrap_or(raw).trim()
}

/// Extract `(peer name, is_incoming, timestamp)` hits from one transcript line.
pub fn classify(line: &str) -> Vec<(String, bool, i64)> {
    let incoming = line.contains("\"kind\":\"peer\",\"from\":\"uds:");
    let outgoing = line.contains("\"name\":\"SendMessage\"");
    if !incoming && !outgoing {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let Some(ts) = v.get("timestamp").and_then(|t| t.as_str()).and_then(parse_rfc3339) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    match v.get("type").and_then(|t| t.as_str()) {
        Some("user") if incoming => {
            if let Some(o) = v.get("origin") {
                let from_socket = o.get("kind") == Some(&json!("peer"))
                    && o.get("from").and_then(|f| f.as_str()).map_or(false, |f| f.starts_with("uds:"));
                if let (true, Some(n)) = (from_socket, o.get("name").and_then(|n| n.as_str())) {
                    hits.push((peer_name(n).to_string(), true, ts));
                }
            }
        }
        Some("assistant") if outgoing => {
            for it in v.pointer("/message/content").and_then(|c| c.as_array()).into_iter().flatten() {
                let is_send = it.get("type").and_then(|t| t.as_str()) == Some("tool_use")
                    && it.get("name").and_then(|t| t.as_str()) == Some("SendMessage");
                if let (true, Some(to)) = (is_send, it.pointer("/input/to").and_then(|t| t.as_str())) {
                    hits.push((peer_name(to).to_string(), false, ts));
                }
            }
        }
        _ => {}
    }
    hits
}

fn load_cache(cache_file: &Path) -> (u64, BTreeMap<String, Seen>) {
    let mut peers = BTreeMap::new();
    let Some(c) = std::fs::read(cache_file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return (0, peers);
    };
    for (k, v) in c.get("peers").and_then(|p| p.as_object()).into_iter().flatten() {
        let t = |key: &str| v.get(key).and_then(|x| x.as_i64()).unwrap_or(0);
        peers.insert(k.clone(), Seen { inn: t("in"), out: t("out") });
    }
    (c.get("offset").and_then(|o| o.as_u64()).unwrap_or(0), peers)
}

fn save_cache(cache_file: &Path, offset: u64, peers: &BTreeMap<String, Seen>) {
    let map: serde_json::Map<String, Value> = peers
        .iter()
        .map(|(k, s)| (k.clone(), json!({"in": s.inn, "out": s.out})))
        .collect();
    let body = json!({"offset": offset, "peers": map}).to_string();
    if let Some(dir) = cache_file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = cache_file.with_extension("tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, cache_file);
    }
}

/// A first scan (no cache) only looks at this much of the transcript's tail:
/// links expire after 30 minutes, so older history can't matter.
const COLD_SCAN_CAP: u64 = 32 << 20;

/// Read only the transcript bytes added since the last scan. Never fails:
/// on any I/O problem it returns what it already knows.
pub fn scan(transcript: &Path, cache_file: &Path, now: i64) -> BTreeMap<String, Seen> {
    scan_with_cap(transcript, cache_file, now, COLD_SCAN_CAP)
}

fn scan_with_cap(transcript: &Path, cache_file: &Path, now: i64, cold_cap: u64) -> BTreeMap<String, Seen> {
    let (mut offset, mut peers) = load_cache(cache_file);
    let Ok(mut f) = File::open(transcript) else { return peers };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len < offset {
        // Transcript was replaced or truncated: start over.
        offset = 0;
        peers.clear();
    }
    if len == offset {
        return peers;
    }
    let skipping = offset == 0 && len > cold_cap;
    let start = if skipping { len - cold_cap } else { offset };
    let mut buf = Vec::with_capacity((len - start) as usize);
    if f.seek(SeekFrom::Start(start)).is_err() || f.take(len - start).read_to_end(&mut buf).is_err() {
        return peers;
    }
    let mut base = start;
    if skipping {
        // We landed mid-line: drop the partial first line.
        let Some(i) = buf.iter().position(|b| *b == b'\n') else { return peers };
        buf.drain(..=i);
        base += i as u64 + 1;
    }
    // Only consume complete lines; a half-written last line is read next time.
    let Some(end) = buf.iter().rposition(|b| *b == b'\n') else { return peers };
    for line in buf[..end].split(|b| *b == b'\n') {
        for (name, incoming, ts) in classify(&String::from_utf8_lossy(line)) {
            let e = peers.entry(name).or_default();
            if incoming {
                e.inn = e.inn.max(ts);
            } else {
                e.out = e.out.max(ts);
            }
        }
    }
    peers.retain(|_, s| now - s.inn.max(s.out) <= WINDOW_SECS);
    save_cache(cache_file, base + end as u64 + 1, &peers);
    peers
}

/// A running Claude Code session from the registry.
#[derive(Clone, Debug)]
pub struct Live {
    pub name: String,
    pub status: String,
    pub session_id: String,
}

/// Registry entries whose process is still alive (`kill(pid, 0)`, no subprocess).
pub fn live_sessions(dir: &Path) -> Vec<Live> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            let v: Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
            let pid = v.get("pid")?.as_i64().filter(|p| *p > 0 && *p <= i32::MAX as i64)?;
            if unsafe { kill(pid as i32, 0) } != 0 {
                return None;
            }
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            Some(Live { name: v.get("name")?.as_str()?.to_string(), status: s("status"), session_id: s("sessionId") })
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct Link {
    pub name: String,
    pub arrow: &'static str,
    /// `None` when the peer is not running.
    pub status: Option<String>,
    pub last: i64,
}

fn recent(t: i64, now: i64) -> bool {
    t > 0 && now - t <= WINDOW_SECS
}

/// Current links, most recent first.
pub fn links(seen: &BTreeMap<String, Seen>, live: &[Live], own_session: &str, now: i64) -> Vec<Link> {
    let own_name = live.iter().find(|l| !own_session.is_empty() && l.session_id == own_session).map(|l| &l.name);
    let mut out: Vec<Link> = seen
        .iter()
        .filter_map(|(name, s)| {
            let (inn, outt) = (recent(s.inn, now), recent(s.out, now));
            if !inn && !outt || own_name == Some(name) {
                return None;
            }
            let peer = live.iter().find(|l| &l.name == name);
            // Outgoing-only targets like "main" or subagents are not sessions.
            if !inn && peer.is_none() && s.inn == 0 {
                return None;
            }
            let arrow = match (inn, outt) {
                (true, true) => "⇄",
                (true, false) => "←",
                _ => "→",
            };
            Some(Link {
                name: name.clone(),
                arrow,
                status: peer.map(|p| p.status.clone()),
                last: s.inn.max(s.out),
            })
        })
        .collect();
    out.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.name.cmp(&b.name)));
    out
}

fn dot(status: &str) -> String {
    match status {
        "busy" => paint(SESS_C, "●"),
        "waiting" => paint(WARN_C, "◐"),
        _ => paint(SEP_C, "○"),
    }
}

pub fn format_links(links: &[Link]) -> Option<String> {
    if links.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = links
        .iter()
        .take(MAX_SHOWN)
        .map(|l| format!("{}{}", paint(LINK_C, &format!("{}{}", l.arrow, l.name)), l.status.as_deref().map(dot).unwrap_or_default()))
        .collect();
    if links.len() > MAX_SHOWN {
        parts.push(paint(CRIT_C, &format!("+{}", links.len() - MAX_SHOWN)));
    }
    Some(parts.join(" "))
}

fn safe_id(s: &str) -> Option<&str> {
    (!s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(s)
}

/// The finished segment text, or `None` when there is nothing to show.
pub fn peers_seg(d: &Value, home: &Path, now: i64) -> Option<String> {
    let sid = safe_id(d.get("session_id")?.as_str()?)?;
    let transcript = PathBuf::from(d.get("transcript_path")?.as_str()?);
    let seen = scan(&transcript, &home.join(format!(".cache/ccblip/peers-{sid}.json")), now);
    // Only touch the registry when something is actually current.
    if !seen.values().any(|s| recent(s.inn, now) || recent(s.out, now)) {
        return None;
    }
    let live = live_sessions(&home.join(".claude/sessions"));
    format_links(&links(&seen, &live, sid, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> i64 {
        parse_rfc3339(s).unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ccblip-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn plain(s: &str) -> String {
        let (mut o, mut esc) = (String::new(), false);
        for c in s.chars() {
            match (esc, c) {
                (false, '\x1b') => esc = true,
                (true, 'm') => esc = false,
                (false, _) => o.push(c),
                _ => {}
            }
        }
        o
    }

    const OUT: &str = r#"{"type":"assistant","timestamp":"2026-12-10T15:00:00.000Z","message":{"content":[{"type":"text","text":"x"},{"type":"tool_use","name":"SendMessage","input":{"to":"analytics [ee1c02]","message":"hi"}}]}}"#;
    const IN: &str = r#"{"type":"user","timestamp":"2026-12-10T15:01:00.000Z","origin":{"kind":"peer","from":"uds:/tmp/cc-socks/1.sock","name":"rr-ui","body":"x"}}"#;
    const HANDBACK: &str = r#"{"type":"user","timestamp":"2026-12-10T15:01:00.000Z","origin":{"kind":"peer","from":"a108f4fa","name":"general-purpose","handback":true}}"#;
    const TOOLS: &str = r#"{"type":"attachment","timestamp":"2026-12-10T15:01:00.000Z","attachment":{"name":"SendMessage"}}"#;

    #[test]
    fn classifies_lines() {
        assert_eq!(classify(OUT), vec![("analytics".to_string(), false, ts("2026-12-10T15:00:00Z"))]);
        assert_eq!(classify(IN), vec![("rr-ui".to_string(), true, ts("2026-12-10T15:01:00Z"))]);
        assert!(classify(HANDBACK).is_empty(), "subagent hand-backs are not sessions");
        assert!(classify(TOOLS).is_empty(), "tool listings are not messages");
        assert!(classify(r#"{"type":"user","message":"hello"}"#).is_empty());
        assert!(classify("not json SendMessage").is_empty());
    }

    #[test]
    fn incremental_scan() {
        let d = tmp("scan");
        let (tr, cache) = (d.join("t.jsonl"), d.join("c.json"));
        let now = ts("2026-12-10T15:05:00Z");
        std::fs::write(&tr, format!("{OUT}\n")).unwrap();
        let a = scan(&tr, &cache, now);
        assert_eq!(a["analytics"], Seen { inn: 0, out: ts("2026-12-10T15:00:00Z") });

        // A half-written last line is not consumed...
        let mut f = std::fs::OpenOptions::new().append(true).open(&tr).unwrap();
        std::io::Write::write_all(&mut f, IN.as_bytes()).unwrap();
        assert!(!scan(&tr, &cache, now).contains_key("rr-ui"));
        // ...until its newline arrives.
        std::io::Write::write_all(&mut f, b"\n").unwrap();
        let b = scan(&tr, &cache, now);
        assert_eq!(b["rr-ui"].inn, ts("2026-12-10T15:01:00Z"));
        assert_eq!(b["analytics"].out, ts("2026-12-10T15:00:00Z"), "earlier hits survive via the cache");

        // A replaced, shorter transcript triggers a full rescan.
        std::fs::write(&tr, "{}\n").unwrap();
        assert!(scan(&tr, &cache, now).is_empty());
    }

    #[test]
    fn cold_scan_only_reads_the_tail() {
        let d = tmp("cold");
        let (tr, cache) = (d.join("t.jsonl"), d.join("c.json"));
        let now = ts("2026-12-10T15:05:00Z");
        // OUT is far from the end, IN is within the last `cap` bytes.
        std::fs::write(&tr, format!("{OUT}\n{}\n{IN}\n", "{}\n".repeat(50))).unwrap();
        let cap = (IN.len() + 20) as u64;
        let seen = scan_with_cap(&tr, &cache, now, cap);
        assert!(!seen.contains_key("analytics"), "older than the cap, skipped");
        assert_eq!(seen["rr-ui"].inn, ts("2026-12-10T15:01:00Z"));
        // The cache resumes at EOF: nothing is read twice.
        assert_eq!(load_cache(&cache).0, std::fs::metadata(&tr).unwrap().len());
    }

    #[test]
    fn registry_skips_dead_and_non_json() {
        let d = tmp("reg");
        let me = std::process::id();
        std::fs::write(d.join("a.json"), format!(r#"{{"pid":{me},"sessionId":"s1","name":"alive","status":"busy"}}"#)).unwrap();
        std::fs::write(d.join("b.json"), r#"{"pid":2000000000,"sessionId":"s2","name":"dead","status":"idle"}"#).unwrap();
        std::fs::write(d.join("c.key"), "secret").unwrap();
        let live = live_sessions(&d);
        assert_eq!(live.len(), 1);
        assert_eq!((live[0].name.as_str(), live[0].status.as_str()), ("alive", "busy"));
    }

    #[test]
    fn link_rules() {
        let now = 100_000;
        let mut seen = BTreeMap::new();
        seen.insert("both".to_string(), Seen { inn: now - 60, out: now - 30 });
        seen.insert("sent".to_string(), Seen { inn: 0, out: now - 120 });
        seen.insert("got".to_string(), Seen { inn: now - 300, out: 0 });
        seen.insert("main".to_string(), Seen { inn: 0, out: now - 10 }); // not a session
        seen.insert("stale".to_string(), Seen { inn: now - WINDOW_SECS - 1, out: 0 });
        seen.insert("me".to_string(), Seen { inn: now - 5, out: 0 });
        let live = |name: &str, status: &str, sid: &str| Live { name: name.into(), status: status.into(), session_id: sid.into() };
        let reg = vec![live("both", "busy", "a"), live("sent", "idle", "b"), live("me", "busy", "mine")];
        let l = links(&seen, &reg, "mine", now);
        let got: Vec<_> = l.iter().map(|l| (l.name.as_str(), l.arrow, l.status.as_deref())).collect();
        assert_eq!(got, vec![("both", "⇄", Some("busy")), ("sent", "→", Some("idle")), ("got", "←", None)]);
    }

    #[test]
    fn formatting_and_overflow() {
        let mk = |n: &str, status: Option<&str>| Link { name: n.into(), arrow: "⇄", status: status.map(String::from), last: 0 };
        assert!(format_links(&[]).is_none());
        let s = format_links(&[mk("a", Some("busy")), mk("b", Some("waiting")), mk("c", Some("idle")), mk("d", None), mk("e", None)]).unwrap();
        assert_eq!(plain(&s), "⇄a● ⇄b◐ ⇄c○ +2");
    }

    #[test]
    fn end_to_end() {
        let home = tmp("home");
        let sessions = home.join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let me = std::process::id();
        std::fs::write(sessions.join("1.json"), format!(r#"{{"pid":{me},"sessionId":"other","name":"rr-ui","status":"busy"}}"#)).unwrap();
        let tr = home.join("t.jsonl");
        std::fs::write(&tr, format!("{IN}\n")).unwrap();
        let d = json!({"session_id": "s-1", "transcript_path": tr});
        let now = ts("2026-12-10T15:05:00Z");
        assert_eq!(plain(&peers_seg(&d, &home, now).unwrap()), "←rr-ui●");
        assert!(home.join(".cache/ccblip/peers-s-1.json").exists());
        // 31 minutes later the link has faded out.
        assert!(peers_seg(&d, &home, now + 31 * 60).is_none());
        // Missing fields or odd ids never fail.
        assert!(peers_seg(&json!({}), &home, now).is_none());
        assert!(peers_seg(&json!({"session_id": "../x", "transcript_path": tr}), &home, now).is_none());
    }
}
