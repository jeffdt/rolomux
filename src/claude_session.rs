//! Reader for the per-session files Claude Code writes to `~/.claude/sessions`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Live status Claude Code records for a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Idle,
    Busy,
    Shell,
    Waiting,
}

/// One parsed session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeSession {
    pub pid: u32,
    pub pane_id: String,
    pub status: SessionStatus,
    /// Seconds since the epoch when the status last changed (0 if unknown).
    pub since: i64,
    /// User-chosen session name, empty when Claude derived it.
    pub title: String,
    /// Start time in milliseconds; only meaningful for ordering.
    pub started_at: i64,
    /// Background job the conversation was parked into; the file freezes once set.
    pub parked_job: Option<String>,
    /// Set when `status` and `since` came from the parked job: what it needs from the user, if anything.
    pub job_note: Option<String>,
}

/// Parses one session file; `None` when it cannot be attached to a tmux pane.
pub fn parse_session(json: &str) -> Option<ClaudeSession> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v.get("kind").is_some_and(|k| k.as_str() != Some("interactive")) {
        return None;
    }
    let pid = u32::try_from(v.get("pid")?.as_u64()?).ok()?;
    let pane_id = v.get("tmux")?.as_str()?.rsplit('.').next()?;
    if !pane_id.starts_with('%') {
        return None;
    }
    let status = match v.get("status")?.as_str()? {
        "idle" => SessionStatus::Idle,
        "busy" => SessionStatus::Busy,
        "shell" => SessionStatus::Shell,
        "waiting" => SessionStatus::Waiting,
        _ => return None,
    };
    let millis = |key: &str| v.get(key).and_then(|x| x.as_i64()).unwrap_or(0);
    let user_named = v.get("nameSource").and_then(|x| x.as_str()) == Some("user");
    let title = if user_named {
        v.get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };
    Some(ClaudeSession {
        pid,
        pane_id: pane_id.to_string(),
        status,
        since: millis("statusUpdatedAt") / 1000,
        title,
        started_at: millis("startedAt"),
        parked_job: v
            .get("parkedJobId")
            .and_then(|x| x.as_str())
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(str::to_string),
        job_note: None,
    })
}

/// Parses a background job's `state.json` into the status to show and what it
/// needs from the user; `None` for a state we don't know.
pub fn parse_job_state(json: &str) -> Option<(SessionStatus, String)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let in_flight = |key: &str| v.pointer(&format!("/inFlight/{key}")).and_then(|x| x.as_u64()).unwrap_or(0);
    let state = v.get("state")?.as_str()?;
    // A blocked job has ended its turn with a question in prose, like any other Done pane.
    let status = match state {
        "working" => SessionStatus::Busy,
        "done" if in_flight("tasks") + in_flight("queued") > 0 => SessionStatus::Shell,
        "done" | "blocked" | "failed" => SessionStatus::Idle,
        _ => return None,
    };
    let note = if state == "blocked" {
        v.get("needs")
            .or_else(|| v.pointer("/needsAsk/text"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };
    Some((status, note))
}

/// Replaces a parked session's frozen status with its job's live state. The
/// timeline gains a line per transition, so its mtime is when the state last changed.
fn apply_job(session: &mut ClaudeSession, job_dir: &Path) {
    let Some((status, note)) = std::fs::read_to_string(job_dir.join("state.json"))
        .ok()
        .and_then(|text| parse_job_state(&text))
    else {
        return;
    };
    session.status = status;
    session.job_note = Some(note);
    if let Some(secs) = std::fs::metadata(job_dir.join("timeline.jsonl"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        session.since = secs.as_secs() as i64;
    }
}

fn dir_from(config_dir: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match config_dir.filter(|d| !d.is_empty()) {
        Some(dir) => Some(Path::new(dir).join("sessions")),
        None => home
            .filter(|h| !h.is_empty())
            .map(|h| Path::new(h).join(".claude").join("sessions")),
    }
}

/// Directory holding Claude Code's session files, honoring `CLAUDE_CONFIG_DIR`.
pub fn sessions_dir() -> Option<PathBuf> {
    dir_from(
        std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

/// Reads every live session file in `dir`, grouped by pane id. Keeps all
/// claimants of a pane id; the caller picks among them.
pub fn read_sessions(
    dir: &Path,
    is_alive: impl Fn(u32) -> bool,
) -> HashMap<String, Vec<ClaudeSession>> {
    let mut out: HashMap<String, Vec<ClaudeSession>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if !stem.parse().is_ok_and(&is_alive) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if let Some(mut session) = parse_session(&text) {
            if let (Some(id), Some(config)) = (session.parked_job.clone(), dir.parent()) {
                apply_job(&mut session, &config.join("jobs").join(id));
            }
            out.entry(session.pane_id.clone())
                .or_default()
                .push(session);
        }
    }
    out
}

/// Whether a process with this pid exists.
pub fn pid_alive(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|p| p > 0 && unsafe { libc::kill(p, 0) == 0 })
}

/// Parent pid of `pid`, or `None` when it cannot be determined.
#[cfg(target_os = "macos")]
pub fn parent_pid(pid: u32) -> Option<u32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let got = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    (got == size).then_some(info.pbi_ppid)
}

/// Parent pid of `pid`, or `None` when it cannot be determined.
#[cfg(target_os = "linux")]
pub fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = &stat[stat.rfind(')')? + 1..];
    after_comm.split_whitespace().nth(1)?.parse().ok()
}

/// Parent pid of `pid`, or `None` when it cannot be determined.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn parent_pid(_pid: u32) -> Option<u32> {
    None
}

/// True when `pid` is `ancestor` or descends from it within 16 parent hops.
pub fn descends_from(pid: u32, ancestor: u32, parent_of: impl Fn(u32) -> Option<u32>) -> bool {
    let mut current = pid;
    for _ in 0..=16 {
        if current == ancestor {
            return true;
        }
        if current <= 1 {
            return false;
        }
        match parent_of(current) {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: &str, extra: &str) -> String {
        format!(
            r#"{{"pid":42,"tmux":"old-name:@1.%5","status":"{status}","statusUpdatedAt":1795439700313,"startedAt":1795439700127{extra}}}"#
        )
    }

    #[test]
    fn each_status_parses() {
        for (s, want) in [
            ("idle", SessionStatus::Idle),
            ("busy", SessionStatus::Busy),
            ("shell", SessionStatus::Shell),
            ("waiting", SessionStatus::Waiting),
        ] {
            assert_eq!(parse_session(&file(s, "")).unwrap().status, want);
        }
    }

    #[test]
    fn converts_milliseconds_and_extracts_pane_id() {
        let s = parse_session(&file("idle", "")).unwrap();
        assert_eq!(s.since, 1795439700);
        assert_eq!(s.started_at, 1795439700127);
        assert_eq!(s.pane_id, "%5");
        assert_eq!(s.pid, 42);
    }

    #[test]
    fn missing_status_updated_at_is_zero() {
        let s = parse_session(r#"{"pid":1,"tmux":"a:@1.%2","status":"idle"}"#).unwrap();
        assert_eq!(s.since, 0);
    }

    #[test]
    fn title_only_for_user_named_sessions() {
        let auto = parse_session(&file("idle", r#","name":"x","nameSource":"derived""#)).unwrap();
        assert_eq!(auto.title, "");
        let user = parse_session(&file("idle", r#","name":"mine","nameSource":"user""#)).unwrap();
        assert_eq!(user.title, "mine");
    }

    #[test]
    fn unattachable_files_are_none() {
        assert!(parse_session(r#"{"pid":1,"status":"idle"}"#).is_none());
        assert!(parse_session(r#"{"pid":1,"tmux":"","status":"idle"}"#).is_none());
        assert!(parse_session(r#"{"pid":1,"tmux":"a:@1.5","status":"idle"}"#).is_none());
        assert!(parse_session(&file("sleeping", "")).is_none());
        assert!(parse_session(r#"{"tmux":"a:@1.%2","status":"idle"}"#).is_none());
        assert!(parse_session("not json").is_none());
    }

    #[test]
    fn read_sessions_filters_files_and_dead_pids() {
        let dir = std::env::temp_dir().join(format!("rolomux-cs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = |name: &str, pid: u32, pane: &str| {
            let body = format!(r#"{{"pid":{pid},"tmux":"s:@1.{pane}","status":"idle"}}"#);
            std::fs::write(dir.join(name), body).unwrap();
        };
        w("10.json", 10, "%1");
        w("11.json", 11, "%1");
        w("12.json", 12, "%2");
        w("13.json", 13, "%3");
        w("10.abc.key", 10, "%4");
        w("junk.json", 14, "%5");
        std::fs::write(dir.join("15.json"), "garbage").unwrap();
        let map = read_sessions(&dir, |pid| pid != 12);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(map["%1"].len(), 2);
        assert!(!map.contains_key("%2"));
        assert_eq!(map["%3"].len(), 1);
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn parse_session_rejects_non_interactive_kinds() {
        let j = |kind: &str| format!(r#"{{"pid":1,"tmux":"s:@1.%1","status":"idle"{kind}}}"#);
        assert!(parse_session(&j("")).is_some());
        assert!(parse_session(&j(r#","kind":"interactive""#)).is_some());
        assert!(parse_session(&j(r#","kind":"daemon""#)).is_none());
    }

    #[test]
    fn each_job_state_parses() {
        let job = |state: &str, extra: &str| parse_job_state(&format!(r#"{{"state":"{state}","inFlight":{{"tasks":0,"queued":0}}{extra}}}"#));
        assert_eq!(job("working", ""), Some((SessionStatus::Busy, String::new())));
        assert_eq!(job("done", ""), Some((SessionStatus::Idle, String::new())));
        assert_eq!(job("failed", ""), Some((SessionStatus::Idle, String::new())));
        assert_eq!(job("blocked", r#","needs":"Yes to post""#), Some((SessionStatus::Idle, "Yes to post".into())));
        assert_eq!(job("blocked", r#","needsAsk":{"text":"ask"}"#), Some((SessionStatus::Idle, "ask".into())));
        assert_eq!(job("blocked", ""), Some((SessionStatus::Idle, String::new())));
        assert_eq!(job("sleeping", ""), None);
        assert_eq!(parse_job_state("not json"), None);
        let running = r#"{"state":"done","inFlight":{"tasks":0,"queued":2}}"#;
        assert_eq!(parse_job_state(running), Some((SessionStatus::Shell, String::new())));
    }

    #[test]
    fn parked_job_id_is_read_and_must_be_a_plain_id() {
        assert_eq!(parse_session(&file("busy", r#","parkedJobId":"8903e934""#)).unwrap().parked_job.as_deref(), Some("8903e934"));
        assert_eq!(parse_session(&file("busy", r#","parkedJobId":"../x""#)).unwrap().parked_job, None);
        assert_eq!(parse_session(&file("busy", "")).unwrap().parked_job, None);
    }

    #[test]
    fn read_sessions_resolves_parked_sessions_from_their_job() {
        let config = std::env::temp_dir().join(format!("rolomux-jobs-{}", std::process::id()));
        let sessions = config.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(config.join("jobs/j1")).unwrap();
        let parked = |pid: u32, pane: &str, job: &str| {
            let body = format!(r#"{{"pid":{pid},"tmux":"s:@1.{pane}","status":"busy","statusUpdatedAt":1000,"parkedJobId":"{job}"}}"#);
            std::fs::write(sessions.join(format!("{pid}.json")), body).unwrap();
        };
        parked(1, "%1", "j1");
        parked(2, "%2", "missing");
        std::fs::write(config.join("jobs/j1/state.json"), r#"{"state":"blocked","needs":"OK?"}"#).unwrap();
        std::fs::write(config.join("jobs/j1/timeline.jsonl"), "{}\n").unwrap();
        let map = read_sessions(&sessions, |_| true);
        std::fs::remove_dir_all(&config).unwrap();
        let job = &map["%1"][0];
        assert_eq!((job.status, job.job_note.as_deref()), (SessionStatus::Idle, Some("OK?")));
        assert!(job.since > 1);
        let frozen = &map["%2"][0];
        assert_eq!((frozen.status, frozen.job_note.as_deref(), frozen.since), (SessionStatus::Busy, None, 1));
    }

    #[test]
    fn read_sessions_missing_dir_is_empty() {
        assert!(read_sessions(Path::new("/nonexistent/rolomux"), |_| true).is_empty());
    }

    #[test]
    fn descends_from_walks_parents() {
        let parents: HashMap<u32, u32> = [(30, 20), (20, 10), (10, 1)].into();
        let p = |pid| parents.get(&pid).copied();
        assert!(descends_from(10, 10, p));
        assert!(descends_from(30, 10, p));
        assert!(!descends_from(30, 99, p));
        assert!(!descends_from(99, 10, p));
    }

    #[test]
    fn descends_from_caps_cycles() {
        assert!(!descends_from(5, 99, |pid| Some(if pid == 5 {
            6
        } else {
            5
        })));
    }

    #[test]
    fn dir_from_cases() {
        let sessions = |p: &str| Some(PathBuf::from(p));
        assert_eq!(dir_from(Some("/c"), Some("/h")), sessions("/c/sessions"));
        assert_eq!(
            dir_from(Some(""), Some("/h")),
            sessions("/h/.claude/sessions")
        );
        assert_eq!(dir_from(None, Some("/h")), sessions("/h/.claude/sessions"));
        assert_eq!(dir_from(None, None), None);
    }

    #[test]
    fn own_process_helpers() {
        let me = std::process::id();
        assert!(pid_alive(me));
        assert!(!pid_alive(0));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(parent_pid(me).is_some());
    }
}
