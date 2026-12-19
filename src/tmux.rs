use crate::claude_session::{ClaudeSession, SessionStatus};
use crate::model::{Action, AgentPane, AgentState, Session, Window};
use std::collections::HashMap;
use std::io;
use std::process::Command;

pub const FMT: &str = "#{session_name}\x1f#{session_activity}\x1f#{session_created}\x1f#{session_attached}\x1f#{window_index}\x1f#{window_name}\x1f#{window_active}\x1f#{session_id}\x1f#{window_id}\x1f#{pane_id}\x1f#{@rolomux_agent_state}\x1f#{pane_current_path}\x1f#{@rolomux_agent_bg}\x1f#{@rolomux_agent_since}\x1f#{@rolomux_agent_title}\x1f#{pane_index}\x1f#{start_time}\x1f#{pane_pid}\x1f#{@rolomux_agent_cron}\x1f#{@rolomux_agent_note}";
/// Fields per `FMT` line; the free-text note is last so it can absorb stray separators.
const FIELDS: usize = 20;

/// Result of a single gather: the sessions plus the name of the session the
/// popup was launched from (when it can be resolved from `$TMUX`).
#[derive(Debug, Clone, Default)]
pub struct Gathered {
    pub sessions: Vec<Session>,
    pub current: Option<String>,
    /// Agent panes that reported a state, keyed by tmux `#{window_id}`.
    pub agents: HashMap<String, Vec<AgentPane>>,
    /// `(session_name, window_index, pane_index, #{pane_id})` for every live pane.
    pub panes: Vec<(String, u32, u32, String)>,
    /// tmux server start time (`#{start_time}`); 0 when unknown.
    pub server_start: i64,
}

impl Gathered {
    /// `(session_name, tmux #{session_id})` for every live session, e.g.
    /// `("work", "$3")`. Feeds `Config::reconcile`, which uses the id to
    /// recover group, dormant, and expanded state across a plain tmux
    /// rename (issue #38): it's stable across a rename within a running
    /// tmux server even though the name isn't.
    pub fn session_ids(&self) -> Vec<(String, String)> {
        self.sessions.iter().map(|s| (s.name.clone(), s.id.clone())).collect()
    }

    /// `(session_name, window_index, tmux #{window_id})` for every live
    /// window, e.g. `("work", 2, "@12")`. Feeds `Config::reconcile`'s
    /// per-window dormant recovery, the same idea as `session_ids` one
    /// altitude down.
    pub fn window_ids(&self) -> Vec<(String, u32, String)> {
        self.sessions
            .iter()
            .flat_map(|s| s.windows.iter().map(move |w| (s.name.clone(), w.index, w.id.clone())))
            .collect()
    }

    /// `(session_name, window_index, pane_index, #{pane_id})` for every live
    /// pane, e.g. `("work", 2, 1, "%7")`.
    pub fn pane_ids(&self) -> Vec<(String, u32, u32, String)> {
        self.panes.clone()
    }
}

pub trait Tmux {
    fn gather(&self) -> Gathered;
    fn switch_session(&self, name: &str) -> io::Result<()>;
    fn select_window(&self, name: &str, index: u32) -> io::Result<()>;
    fn select_pane(&self, pane_id: &str) -> io::Result<()>;
    fn rename_session(&self, old: &str, new: &str) -> io::Result<()>;
    fn rename_window(&self, session: &str, index: u32, new: &str) -> io::Result<()>;
    fn swap_window(&self, session: &str, a: u32, b: u32) -> io::Result<()>;
    fn move_window(&self, src_session: &str, src_index: u32, dst_session: &str, dst_anchor_index: u32, before: bool) -> io::Result<()>;
    fn new_placeholder_window(&self, session: &str) -> io::Result<()>;
    /// Creates a detached session; `window` names its first window when provided.
    /// Returns Err on non-zero tmux exit.
    fn new_session(&self, name: &str, window: Option<&str>) -> io::Result<()>;
    /// Create a window in `session` right after window `below`, made the
    /// session's current window so switching to the session lands on it.
    fn new_window(&self, session: &str, below: u32, name: Option<&str>) -> io::Result<()>;
    /// Creates a detached session named `name` whose only window is the
    /// existing `src_session:src_index` window, moved rather than copied (it
    /// keeps its tmux window id). Returns Err, leaving no new session behind,
    /// if either step fails (e.g. a duplicate name).
    fn break_out_window(&self, src_session: &str, src_index: u32, name: &str) -> io::Result<()>;
    fn kill_session(&self, name: &str) -> io::Result<()>;
    fn kill_window(&self, session: &str, index: u32) -> io::Result<()>;
    fn detach_on_destroy_off(&self, session: &str) -> bool;
    /// The (session, stable window id) the invoking client is currently
    /// attached to and viewing, resolved implicitly against "this client"
    /// the same way `switch_session` already resolves an implicit target --
    /// works identically whether rolomux is running inside a popup or a
    /// plain pane. `None` if it can't be resolved.
    fn attached_window(&self) -> Option<(String, String)>;
    /// Where a stable tmux window id (`@N`, from `attached_window`)
    /// currently lives on the server, if it still exists -- used to
    /// relocate a window whose index (or session) may have shifted as a
    /// side effect of a swap/move it wasn't even involved in.
    fn locate_window(&self, window_id: &str) -> Option<(String, u32)>;
    fn set_global_option(&self, name: &str, value: &str) -> io::Result<()>;
}

pub struct RealTmux {
    /// The server socket rolomux was launched from (`$TMUX`'s first field). `None`
    /// when rolomux runs outside tmux, in which case tmux's default socket is used.
    socket: Option<String>,
}

impl RealTmux {
    /// Bind to the tmux server rolomux was launched from, resolved from `$TMUX`.
    /// Without this, every subprocess would talk to tmux's *default* socket, so
    /// a picker launched from a non-default socket would see the wrong server's
    /// sessions (or none) and switch-client would target the wrong server.
    pub fn new() -> Self {
        RealTmux { socket: tmux_socket(std::env::var("TMUX").ok().as_deref()) }
    }

    /// A `tmux` invocation already pointed at the launching server via `-S`.
    fn command(&self) -> Command {
        let mut c = Command::new("tmux");
        if let Some(sock) = &self.socket {
            c.arg("-S").arg(sock);
        }
        c
    }
}

impl Default for RealTmux {
    fn default() -> Self {
        Self::new()
    }
}

impl Tmux for RealTmux {
    fn gather(&self) -> Gathered {
        let out = self
            .command()
            .args(["list-panes", "-a", "-F", FMT])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let lossy = String::from_utf8_lossy(&o.stdout);
                let raw = normalize_separators(&lossy);
                let raw = raw.as_ref();
                let sessions = parse_windows(raw);
                let mut agents = parse_agents(raw);
                if let Some(dir) = crate::claude_session::sessions_dir() {
                    let claude_sessions = crate::claude_session::read_sessions(&dir, crate::claude_session::pid_alive);
                    merge_sessions(&mut agents, &parse_pane_locations(raw), &claude_sessions, |pid, pane_pid| {
                        crate::claude_session::descends_from(pid, pane_pid, crate::claude_session::parent_pid)
                    });
                }
                let panes = parse_panes(raw);
                let server_start = parse_server_start(raw);
                let current = current_session(raw, std::env::var("TMUX").ok().as_deref());
                crate::debug::log(|| {
                    format!(
                        "gather: ok socket={:?} status=0 stdout_bytes={} stdout_lines={} sessions={} current={:?}",
                        self.socket,
                        o.stdout.len(),
                        raw.lines().count(),
                        sessions.len(),
                        current,
                    )
                });
                // A running tmux server can't have zero sessions, so parsing
                // zero out of non-empty stdout means the lines didn't match
                // FMT's expected `FIELDS`-field shape. Log a preview to diagnose
                // field-report crashes without needing raw output relayed by hand.
                if sessions.is_empty() && !raw.trim().is_empty() {
                    crate::debug::log(|| {
                        let preview: String = raw.chars().take(400).collect();
                        format!("gather: parsed zero sessions from non-empty stdout, raw preview: {preview:?}")
                    });
                }
                Gathered { sessions, current, agents, panes, server_start }
            }
            Ok(o) => {
                crate::debug::log(|| {
                    format!(
                        "gather: tmux exited non-zero socket={:?} status={:?} stderr={:?}",
                        self.socket,
                        o.status.code(),
                        String::from_utf8_lossy(&o.stderr).trim(),
                    )
                });
                Gathered::default()
            }
            Err(e) => {
                crate::debug::log(|| format!("gather: failed to spawn tmux: {e} (is tmux on PATH for this process?)"));
                Gathered::default()
            }
        }
    }

    fn switch_session(&self, name: &str) -> io::Result<()> {
        let target = session_target(name);
        self.command()
            .args(["switch-client", "-t", &target])
            .status()
            .map(|_| ())
    }

    fn select_window(&self, name: &str, index: u32) -> io::Result<()> {
        let target = format!("{name}:{index}");
        self.command()
            .args(["select-window", "-t", &target])
            .status()
            .map(|_| ())
    }

    fn select_pane(&self, pane_id: &str) -> io::Result<()> {
        self.command()
            .args(["select-pane", "-t", pane_id])
            .status()
            .map(|_| ())
    }

    fn rename_session(&self, old: &str, new: &str) -> io::Result<()> {
        let target = session_target(old);
        self.command()
            .args(["rename-session", "-t", &target, new])
            .status()
            .map(|_| ())
    }

    fn rename_window(&self, session: &str, index: u32, new: &str) -> io::Result<()> {
        let target = format!("{session}:{index}");
        self.command()
            .args(["rename-window", "-t", &target, new])
            .status()
            .map(|_| ())
    }

    fn swap_window(&self, session: &str, a: u32, b: u32) -> io::Result<()> {
        let src = format!("{session}:{a}");
        let dst = format!("{session}:{b}");
        self.command()
            .args(["swap-window", "-d", "-s", &src, "-t", &dst])
            .status()
            .map(|_| ())
    }

    fn move_window(&self, src_session: &str, src_index: u32, dst_session: &str, dst_anchor_index: u32, before: bool) -> io::Result<()> {
        let src = format!("{src_session}:{src_index}");
        let anchor = format!("{dst_session}:{dst_anchor_index}");
        let flag = if before { "-b" } else { "-a" };
        // `-d`: without it, the incoming window steals "current" status in
        // the destination session -- if an attached client happens to be
        // looking at that session, its view visibly jumps to the newly
        // arrived window even though it wasn't the one being moved.
        // Verified empirically against a live tmux 3.7b (swap-window
        // already carried `-d` for the analogous reason; move-window had
        // been missed).
        self.command()
            .args(["move-window", "-d", flag, "-s", &src, "-t", &anchor])
            .status()
            .map(|_| ())
    }

    fn new_placeholder_window(&self, session: &str) -> io::Result<()> {
        let target = session_target(session);
        self.command()
            .args(["new-window", "-d", "-t", &target, "-n", "(empty)"])
            .status()
            .map(|_| ())
    }

    fn new_session(&self, name: &str, window: Option<&str>) -> io::Result<()> {
        let mut args = vec!["new-session", "-d", "-s", name];
        if let Some(w) = window {
            args.push("-n");
            args.push(w);
        }
        let out = self.command().args(&args).output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other("tmux new-session failed"))
        }
    }

    fn new_window(&self, session: &str, below: u32, name: Option<&str>) -> io::Result<()> {
        let target = format!("{session}:{below}");
        let mut args = vec!["new-window", "-a", "-t", &target];
        if let Some(n) = name {
            args.push("-n");
            args.push(n);
        }
        let out = self.command().args(&args).output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other("tmux new-window failed"))
        }
    }

    fn break_out_window(&self, src_session: &str, src_index: u32, name: &str) -> io::Result<()> {
        // tmux has no single "new session from this window" command, so
        // create the session with a throwaway seed window and then move the
        // real window on top of it: `-k` kills the seed in the same step, so
        // the session is never left empty (which would destroy it).
        let out = self.command().args(["new-session", "-d", "-s", name, "-P", "-F", "#{window_id}"]).output()?;
        if !out.status.success() {
            return Err(io::Error::other("tmux new-session failed"));
        }
        let seed = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let src = format!("{src_session}:{src_index}");
        let moved = self.command().args(["move-window", "-k", "-s", &src, "-t", &seed]).status()?;
        if moved.success() {
            Ok(())
        } else {
            let _ = self.kill_session(name);
            Err(io::Error::other("tmux move-window failed"))
        }
    }

    fn kill_session(&self, name: &str) -> io::Result<()> {
        let target = session_target(name);
        self.command()
            .args(["kill-session", "-t", &target])
            .status()
            .map(|_| ())
    }

    fn kill_window(&self, session: &str, index: u32) -> io::Result<()> {
        let target = format!("{session}:{index}");
        self.command()
            .args(["kill-window", "-t", &target])
            .status()
            .map(|_| ())
    }

    fn detach_on_destroy_off(&self, session: &str) -> bool {
        let session_scoped = self
            .command()
            .args(["show-options", "-t", session, "detach-on-destroy"])
            .output()
            .ok();
        if let Some(v) = session_scoped
            .as_ref()
            .and_then(|o| parse_detach_on_destroy(&String::from_utf8_lossy(&o.stdout)))
        {
            return v;
        }
        let global = self.command().args(["show-options", "-g", "detach-on-destroy"]).output().ok();
        global
            .as_ref()
            .and_then(|o| parse_detach_on_destroy(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(false)
    }

    fn attached_window(&self) -> Option<(String, String)> {
        let out = self
            .command()
            .args(["display-message", "-p", "#{session_name}\x1f#{window_id}"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_attached_window(&String::from_utf8_lossy(&out.stdout))
    }

    fn set_global_option(&self, name: &str, value: &str) -> io::Result<()> {
        self.command()
            .args(["set-option", "-g", name, value])
            .status()
            .map(|_| ())
    }

    fn locate_window(&self, window_id: &str) -> Option<(String, u32)> {
        let filter = format!("#{{==:#{{window_id}},{window_id}}}");
        let out = self
            .command()
            .args(["list-windows", "-a", "-f", &filter, "-F", "#{session_name}\x1f#{window_index}"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_located_window(&String::from_utf8_lossy(&out.stdout))
    }
}

/// Parses `display-message -p "#{session_name}\x1f#{window_id}"` output.
/// Pure so it's unit-testable without a live tmux.
pub fn parse_attached_window(output: &str) -> Option<(String, String)> {
    let mut parts = output.trim().splitn(2, '\u{1f}');
    let session = parts.next()?.to_string();
    let window_id = parts.next()?.to_string();
    if session.is_empty() || window_id.is_empty() {
        None
    } else {
        Some((session, window_id))
    }
}

/// Parses `list-windows -F "#{session_name}\x1f#{window_index}"` output,
/// taking the first line only -- a window-id filter should match at most
/// one line across the whole server. Pure so it's unit-testable without a
/// live tmux.
pub fn parse_located_window(output: &str) -> Option<(String, u32)> {
    let line = output.lines().next()?;
    let mut parts = line.splitn(2, '\u{1f}');
    let session = parts.next()?.to_string();
    let index: u32 = parts.next()?.trim().parse().ok()?;
    Some((session, index))
}

/// Extract the tmux server socket path from `$TMUX` (its first comma-separated
/// field, e.g. `/tmp/tmux-501/default`). Returns `None` when `$TMUX` is absent
/// or empty so callers fall back to tmux's default socket. Pure (env passed in)
/// so it is unit-testable, mirroring `current_session`.
pub fn tmux_socket(tmux_env: Option<&str>) -> Option<String> {
    let sock = tmux_env?.split(',').next()?.trim();
    if sock.is_empty() {
        None
    } else {
        Some(sock.to_string())
    }
}

/// Builds a `-t` target that names a session and nothing else. Without the
/// trailing colon, a bare session name is ambiguous with tmux's
/// `window.pane` target syntax whenever the name itself contains a `.` or
/// `:` (e.g. `jeffdt.com`): with no colon anywhere in the string, tmux
/// parses it as a `window.pane` spec in the *current* session rather than a
/// session name, and the switch/kill/rename silently targets the wrong
/// thing or errors out (issue #185, confirmed against a live tmux 3.7b).
/// The trailing colon forces session-only parsing. Window-scoped targets
/// (`{session}:{index}`) are already unambiguous and don't need this.
pub fn session_target(name: &str) -> String {
    format!("{name}:")
}

/// Parses `show-options ... detach-on-destroy` output (e.g.
/// `"detach-on-destroy off\n"`) into whether it's explicitly `off`. `None`
/// means the query produced no output at all -- which is exactly what a
/// session with no local override prints at session scope (verified against
/// a live tmux 3.7b); callers fall back to the global query in that case.
/// Pure (output passed in) so it's unit-testable.
pub fn parse_detach_on_destroy(output: &str) -> Option<bool> {
    let line = output.trim();
    if line.is_empty() {
        return None;
    }
    let value = line.rsplit(' ').next()?;
    Some(value == "off")
}

pub fn apply_action(t: &dyn Tmux, action: &Action) -> io::Result<()> {
    match action {
        Action::SwitchSession(name) => t.switch_session(name),
        Action::SwitchWindow(name, index) => {
            t.switch_session(name)?;
            t.select_window(name, *index)
        }
        Action::SwitchPane(name, index, pane) => {
            t.switch_session(name)?;
            t.select_window(name, *index)?;
            t.select_pane(pane)
        }
    }
}

/// Publish `name` to the `@rolomux_target` option instead of switching. A
/// `switch-client` run by an external process resets the client's key table,
/// which breaks `bind -r` repeat; letting the binding do the switch itself
/// keeps it inside the binding's repeat state.
pub fn publish_target(t: &dyn Tmux, name: &str) -> io::Result<()> {
    t.set_global_option("@rolomux_target", &session_target(name))
}

/// Resolve the session the popup was launched from by matching the session-id
/// field of `$TMUX` (its 3rd comma-separated component, e.g. `7`) against the
/// `#{session_id}` column (e.g. `$7`) in the gather output. Returns `None` when
/// `$TMUX` is absent or too short, or nothing matches; callers then fall back
/// to the `attached` flag. Pure (env passed in) so it is unit-testable.
pub fn current_session(raw: &str, tmux_env: Option<&str>) -> Option<String> {
    let id_num = tmux_env?.split(',').nth(2)?.trim();
    if id_num.is_empty() {
        return None;
    }
    for line in raw.lines() {
        let f: Vec<&str> = line.splitn(FIELDS, '\u{1f}').collect();
        if f.len() == FIELDS && f[7].trim_start_matches('$') == id_num {
            return Some(f[0].to_string());
        }
    }
    None
}

/// Normalize the field separator in `-F` output. tmux 3.5 renders the `0x1F`
/// unit separator rolomux uses in its format as the literal 4-character octal
/// escape `\037` instead of the raw control byte; left as-is, every line becomes
/// a single unsplittable field and the picker sees zero sessions. Convert the
/// escape back to the real separator. Records stay newline-separated either way.
/// Borrows (no allocation) for tmux versions that already emit the raw byte.
pub fn normalize_separators(raw: &str) -> std::borrow::Cow<'_, str> {
    if raw.contains("\\037") {
        std::borrow::Cow::Owned(raw.replace("\\037", "\u{1f}"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    }
}

pub fn parse_windows(raw: &str) -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        let f: Vec<&str> = line.splitn(FIELDS, '\u{1f}').collect();
        if f.len() != FIELDS {
            continue;
        }
        let name = f[0].to_string();
        let window = Window {
            id: f[8].to_string(),
            index: f[4].parse().unwrap_or(0),
            name: f[5].to_string(),
            active: f[6] == "1",
        };
        if let Some(s) = sessions.iter_mut().find(|s| s.name == name) {
            if s.windows.last().map(|w| w.id.as_str()) != Some(f[8]) {
                s.windows.push(window);
            }
        } else {
            sessions.push(Session {
                id: f[7].to_string(),
                name,
                activity: f[1].parse().unwrap_or(0),
                created: f[2].parse().unwrap_or(0),
                attached: f[3] == "1",
                windows: vec![window],
            });
        }
    }
    sessions
}

/// Every pane as `(session, window_index, pane_index, pane_id)`, in output order.
pub fn parse_panes(raw: &str) -> Vec<(String, u32, u32, String)> {
    raw.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(FIELDS, '\u{1f}').collect();
            (f.len() == FIELDS).then(|| (f[0].to_string(), f[4].parse().unwrap_or(0), f[15].parse().unwrap_or(0), f[9].to_string()))
        })
        .collect()
}

/// The tmux server start time from the first well-formed line; 0 when absent or unparsable.
pub fn parse_server_start(raw: &str) -> i64 {
    raw.lines()
        .map(|line| line.splitn(FIELDS, '\u{1f}').collect::<Vec<_>>())
        .find(|f| f.len() == FIELDS)
        .and_then(|f| f[16].parse().ok())
        .unwrap_or(0)
}

/// Resolves the state to show for a pane from its hook-reported state, background
/// and cron counts, and the live Claude Code session status when a session file matched.
pub fn resolve_state(hook: AgentState, background: u32, cron: u32, session: Option<SessionStatus>) -> AgentState {
    match session {
        Some(SessionStatus::Busy) if hook == AgentState::Waiting => AgentState::Waiting,
        Some(SessionStatus::Busy) => AgentState::Working,
        Some(SessionStatus::Waiting) => AgentState::Waiting,
        Some(SessionStatus::Shell) => AgentState::Watching,
        Some(SessionStatus::Idle) if cron > 0 => AgentState::Watching,
        Some(SessionStatus::Idle) => AgentState::Done,
        None if hook == AgentState::Done && (background > 0 || cron > 0) => AgentState::Watching,
        None => hook,
    }
}

/// Collects panes whose `@rolomux_agent_state` parses, grouped by window id (field 8),
/// in output order.
pub fn parse_agents(raw: &str) -> HashMap<String, Vec<AgentPane>> {
    let mut agents: HashMap<String, Vec<AgentPane>> = HashMap::new();
    for line in raw.lines() {
        let f: Vec<&str> = line.splitn(FIELDS, '\u{1f}').collect();
        if f.len() != FIELDS {
            continue;
        }
        if let Some(reported_state) = AgentState::parse(f[10]) {
            let background: u32 = f[12].parse().unwrap_or(0);
            let cron: u32 = f[18].parse().unwrap_or(0);
            let state = resolve_state(reported_state, background, cron, None);
            agents.entry(f[8].to_string()).or_default().push(AgentPane {
                pane_id: f[9].to_string(),
                state,
                reported_state,
                path: f[11].to_string(),
                background,
                cron,
                since: f[13].parse().unwrap_or(0),
                title: f[14].to_string(),
                pane_index: f[15].parse().unwrap_or(0),
                note: f[19].to_string(),
            });
        }
    }
    agents
}

/// A pane's identity and location, as needed to match Claude Code session files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneLocation {
    pub pane_id: String,
    pub pane_pid: u32,
    pub window_id: String,
    pub path: String,
    pub pane_index: u32,
}

/// Every pane with a parsable `pane_pid`, in output order.
pub fn parse_pane_locations(raw: &str) -> Vec<PaneLocation> {
    raw.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(FIELDS, '\u{1f}').collect();
            if f.len() != FIELDS {
                return None;
            }
            Some(PaneLocation {
                pane_id: f[9].to_string(),
                pane_pid: f[17].parse().ok()?,
                window_id: f[8].to_string(),
                path: f[11].to_string(),
                pane_index: f[15].parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Folds Claude Code session files into the hook-derived agents: a matched
/// session overrides the hook state and `since`, and panes with no hook state
/// are added as discovered agents. `descends(pid, pane_pid)` tells whether a
/// session's process lives in the pane's process tree; the newest such claimant wins.
pub fn merge_sessions(
    agents: &mut HashMap<String, Vec<AgentPane>>,
    panes: &[PaneLocation],
    sessions: &HashMap<String, Vec<ClaudeSession>>,
    descends: impl Fn(u32, u32) -> bool,
) {
    for pane in panes {
        let Some(session) = sessions
            .get(&pane.pane_id)
            .into_iter()
            .flatten()
            .filter(|s| descends(s.pid, pane.pane_pid))
            .max_by_key(|s| s.started_at)
        else {
            continue;
        };
        let window = agents.entry(pane.window_id.clone()).or_default();
        if let Some(agent) = window.iter_mut().find(|a| a.pane_id == pane.pane_id) {
            if let Some(note) = &session.job_note {
                // The pane's hook stopped firing when the conversation was parked, so its state and counts are stale.
                agent.state = resolve_state(AgentState::Done, 0, 0, Some(session.status));
                agent.background = 0;
                agent.cron = 0;
                agent.note = note.clone();
            } else {
                agent.state = resolve_state(agent.reported_state, agent.background, agent.cron, Some(session.status));
                if session.status != SessionStatus::Shell {
                    agent.background = 0;
                }
            }
            if session.since > 0 {
                agent.since = session.since;
            }
            if !session.title.is_empty() {
                agent.title = session.title.clone();
            }
        } else {
            let reported_state = match session.status {
                SessionStatus::Busy => AgentState::Working,
                SessionStatus::Waiting => AgentState::Waiting,
                SessionStatus::Idle | SessionStatus::Shell => AgentState::Done,
            };
            window.push(AgentPane {
                pane_id: pane.pane_id.clone(),
                state: resolve_state(reported_state, 0, 0, Some(session.status)),
                reported_state,
                path: pane.path.clone(),
                background: 0,
                cron: 0,
                since: session.since,
                note: session.job_note.clone().unwrap_or_default(),
                title: session.title.clone(),
                pane_index: pane.pane_index,
            });
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeTmux {
    pub calls: std::cell::RefCell<Vec<String>>,
    gathered: std::cell::RefCell<Gathered>,
    detach_on_destroy_off: std::cell::Cell<bool>,
    new_session_fails: std::cell::Cell<bool>,
    attached_window: std::cell::RefCell<Option<(String, String)>>,
    located_windows: std::cell::RefCell<std::collections::HashMap<String, (String, u32)>>,
}

#[cfg(test)]
impl FakeTmux {
    pub fn with_gather(gathered: Gathered) -> Self {
        FakeTmux {
            calls: std::cell::RefCell::new(Vec::new()),
            gathered: std::cell::RefCell::new(gathered),
            detach_on_destroy_off: std::cell::Cell::new(false),
            new_session_fails: std::cell::Cell::new(false),
            attached_window: std::cell::RefCell::new(None),
            located_windows: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }

    pub fn with_detach_on_destroy_off(self, off: bool) -> Self {
        self.detach_on_destroy_off.set(off);
        self
    }

    pub fn with_new_session_fails(self, fails: bool) -> Self {
        self.new_session_fails.set(fails);
        self
    }

    /// Configure what `attached_window()` returns -- the (session, window
    /// id) the invoking client was on before a move.
    pub fn with_attached_window(self, session: &str, window_id: &str) -> Self {
        *self.attached_window.borrow_mut() = Some((session.to_string(), window_id.to_string()));
        self
    }

    /// Configure what `locate_window(window_id)` returns -- where that
    /// window lives after the move.
    pub fn with_located_window(self, window_id: &str, session: &str, index: u32) -> Self {
        self.located_windows.borrow_mut().insert(window_id.to_string(), (session.to_string(), index));
        self
    }
}

#[cfg(test)]
impl Tmux for FakeTmux {
    fn gather(&self) -> Gathered {
        self.gathered.borrow().clone()
    }
    fn switch_session(&self, name: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("switch:{name}"));
        Ok(())
    }
    fn select_window(&self, name: &str, index: u32) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("select:{name}:{index}"));
        Ok(())
    }
    fn select_pane(&self, pane_id: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("select_pane:{pane_id}"));
        Ok(())
    }
    fn rename_session(&self, old: &str, new: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("rename-session:{old}:{new}"));
        Ok(())
    }
    fn rename_window(&self, session: &str, index: u32, new: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("rename-window:{session}:{index}:{new}"));
        Ok(())
    }
    fn swap_window(&self, session: &str, a: u32, b: u32) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("swap-window:{session}:{a}:{b}"));
        Ok(())
    }
    fn move_window(&self, src_session: &str, src_index: u32, dst_session: &str, dst_anchor_index: u32, before: bool) -> std::io::Result<()> {
        let dir = if before { "before" } else { "after" };
        self.calls
            .borrow_mut()
            .push(format!("move-window:{src_session}:{src_index}:{dst_session}:{dst_anchor_index}:{dir}"));
        Ok(())
    }
    fn new_placeholder_window(&self, session: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("new-window:{session}"));
        Ok(())
    }
    fn new_session(&self, name: &str, window: Option<&str>) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("new-session:{name}:{window:?}"));
        if self.new_session_fails.get() {
            Err(io::Error::other("tmux new-session failed"))
        } else {
            Ok(())
        }
    }
    fn new_window(&self, session: &str, below: u32, name: Option<&str>) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("new-window:{session}:{below}:{name:?}"));
        Ok(())
    }
    fn break_out_window(&self, src_session: &str, src_index: u32, name: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("break-out:{src_session}:{src_index}:{name}"));
        if self.new_session_fails.get() {
            Err(io::Error::other("tmux new-session failed"))
        } else {
            Ok(())
        }
    }
    fn kill_session(&self, name: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("kill-session:{name}"));
        Ok(())
    }
    fn kill_window(&self, session: &str, index: u32) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("kill-window:{session}:{index}"));
        Ok(())
    }
    fn detach_on_destroy_off(&self, _session: &str) -> bool {
        self.detach_on_destroy_off.get()
    }
    fn attached_window(&self) -> Option<(String, String)> {
        self.attached_window.borrow().clone()
    }
    fn locate_window(&self, window_id: &str) -> Option<(String, u32)> {
        self.located_windows.borrow().get(window_id).cloned()
    }
    fn set_global_option(&self, name: &str, value: &str) -> std::io::Result<()> {
        self.calls.borrow_mut().push(format!("set-option:{name}:{value}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exercises the real `break_out_window` against a throwaway tmux
    /// server on its own socket (never the user's). Skipped without tmux.
    #[test]
    fn real_break_out_moves_the_window_keeping_its_id() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return;
        }
        let sock = std::env::temp_dir().join(format!("rolomux-break-out-{}.sock", std::process::id()));
        let sock = sock.to_string_lossy().to_string();
        let t = RealTmux { socket: Some(sock.clone()) };
        let run = |args: &[&str]| t.command().args(args).output().unwrap();
        run(&["-f", "/dev/null", "new-session", "-d", "-s", "src", "-n", "editor"]);
        run(&["new-window", "-t", "src:", "-n", "logs"]);
        let logs_id = String::from_utf8_lossy(&run(&["display", "-p", "-t", "src:1", "#{window_id}"]).stdout).trim().to_string();

        t.break_out_window("src", 1, "split").unwrap();
        let dup = t.break_out_window("src", 0, "split");

        let listing = String::from_utf8_lossy(&run(&["list-windows", "-a", "-F", "#{session_name} #{window_name} #{window_id}"]).stdout).to_string();
        run(&["kill-server"]);
        let _ = std::fs::remove_file(&sock);
        assert!(listing.contains(&format!("split logs {logs_id}")), "window moved with its id intact:\n{listing}");
        assert_eq!(listing.lines().filter(|l| l.starts_with("split ")).count(), 1, "no seed window left behind:\n{listing}");
        assert!(listing.contains("src editor"), "source keeps its other window:\n{listing}");
        assert!(dup.is_err(), "duplicate session name is refused");
    }
    use crate::model::Action;

    #[test]
    fn session_target_appends_trailing_colon_so_a_dotted_name_cant_be_read_as_windowpane() {
        assert_eq!(session_target("jeffdt.com"), "jeffdt.com:");
        assert_eq!(session_target("work"), "work:");
    }

    #[test]
    fn parses_two_sessions_grouping_windows_in_order() {
        // Fields separated by the unit separator \x1f; one line per window.
        // Trailing field is #{window_id}; #{session_id} is second-to-last.
        let raw = "\
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}1\u{1f}my logs\u{1f}0\u{1f}$3\u{1f}@2\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
scratch\u{1f}50\u{1f}5\u{1f}0\u{1f}0\u{1f}shell\u{1f}1\u{1f}$8\u{1f}@3\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
";
        let sessions = parse_windows(raw);
        assert_eq!(
            sessions,
            vec![
                Session { id: "$3".into(),
                    name: "work".into(),
                    activity: 100,
                    created: 10,
                    attached: true,
                    windows: vec![
                        Window { id: "@1".into(), index: 0, name: "editor".into(), active: true },
                        Window { id: "@2".into(), index: 1, name: "my logs".into(), active: false },
                    ],
                },
                Session { id: "$8".into(),
                    name: "scratch".into(),
                    activity: 50,
                    created: 5,
                    attached: false,
                    windows: vec![Window { id: "@3".into(), index: 0, name: "shell".into(), active: true }],
                },
            ]
        );
    }

    #[test]
    fn parse_windows_populates_one_session_id_per_session() {
        let raw = "\
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}1\u{1f}my logs\u{1f}0\u{1f}$3\u{1f}@2\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
scratch\u{1f}50\u{1f}5\u{1f}0\u{1f}0\u{1f}shell\u{1f}1\u{1f}$8\u{1f}@3\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
";
        let sessions = parse_windows(raw);
        assert_eq!(sessions.len(), 2, "two sessions, ids collapse per-session not per-window");
        assert_eq!(sessions[0].id, "$3");
        assert_eq!(sessions[1].id, "$8");
    }

    #[test]
    fn gathered_window_ids_lists_every_live_window() {
        let g = Gathered {
            sessions: vec![Session {
                id: "$3".into(),
                name: "work".into(),
                activity: 0,
                created: 0,
                attached: true,
                windows: vec![
                    Window { id: "@1".into(), index: 0, name: "editor".into(), active: true },
                    Window { id: "@2".into(), index: 1, name: "logs".into(), active: false },
                ],
            }],
            current: None,
            ..Default::default()
        };
        assert_eq!(
            g.window_ids(),
            vec![
                ("work".to_string(), 0, "@1".to_string()),
                ("work".to_string(), 1, "@2".to_string()),
            ]
        );
    }

    const SAMPLE: &str = "\
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
scratch\u{1f}50\u{1f}5\u{1f}0\u{1f}0\u{1f}shell\u{1f}1\u{1f}$8\u{1f}@2\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
";

    #[test]
    fn normalize_separators_handles_tmux35_octal_escape() {
        // tmux 3.5 emits the 0x1F field separator as the literal escape `\037`
        // (backslash-zero-three-seven), with records still newline-separated.
        // This is the exact shape from a real 3.5a field report.
        let escaped =
            "0\\0371782948598\\0371782748885\\0371\\0371\\0372.1.198\\0371\\037$0\\037@1\\037%0\\037\\037/p\\037\\037\\037\\037\\037\\037\\037\\037\n\
             0\\0371782948598\\0371782748885\\0371\\0372\\037zsh\\0370\\037$0\\037@2\\037%1\\037\\037/p\\037\\037\\037\\037\\037\\037\\037\\037\n";
        let normalized = normalize_separators(escaped);
        assert!(normalized.contains('\u{1f}'), "escape converted to real separator");
        assert!(!normalized.contains("\\037"), "no literal escape remains");

        let sessions = parse_windows(&normalized);
        assert_eq!(sessions.len(), 1, "the two window lines fold into one session");
        assert_eq!(sessions[0].name, "0");
        assert!(sessions[0].attached);
        assert_eq!(sessions[0].windows.len(), 2);
        assert_eq!(sessions[0].windows[0].name, "2.1.198");
        assert_eq!(sessions[0].windows[1].name, "zsh");
    }

    #[test]
    fn normalize_separators_passes_raw_byte_form_through_unallocated() {
        // tmux versions that emit the raw 0x1F byte are borrowed, not copied.
        let raw = "work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%0\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}";
        assert!(matches!(normalize_separators(raw), std::borrow::Cow::Borrowed(_)));
        let sessions = parse_windows(&normalize_separators(raw));
        assert_eq!(sessions.len(), 1);
    }

    #[test]
    fn current_session_matches_tmux_env_session_id() {
        // $TMUX = socket,pid,session-id -> "8" should map to scratch ($8).
        let env = "/tmp/tmux-501/default,32102,8";
        assert_eq!(current_session(SAMPLE, Some(env)).as_deref(), Some("scratch"));
    }

    #[test]
    fn tmux_socket_extracts_first_field_or_none() {
        // $TMUX = socket,pid,session-id -> the socket is the first field.
        assert_eq!(
            tmux_socket(Some("/tmp/tmux-501/default,32102,7")).as_deref(),
            Some("/tmp/tmux-501/default")
        );
        // A non-default socket (e.g. `tmux -L work`) is honored verbatim.
        assert_eq!(
            tmux_socket(Some("/private/tmp/tmux-501/work,111,2")).as_deref(),
            Some("/private/tmp/tmux-501/work")
        );
        // Absent or empty $TMUX -> None, so callers use tmux's default socket.
        assert_eq!(tmux_socket(None), None);
        assert_eq!(tmux_socket(Some("")), None);
        assert_eq!(tmux_socket(Some(",123,4")), None);
    }

    #[test]
    fn current_session_none_when_env_missing_or_no_match() {
        assert_eq!(current_session(SAMPLE, None), None);
        // session id 99 is not present
        assert_eq!(current_session(SAMPLE, Some("sock,123,99")), None);
        // too few comma fields
        assert_eq!(current_session(SAMPLE, Some("sock,123")), None);
    }

    #[test]
    fn apply_switch_session_calls_switch_only() {
        let t = FakeTmux::default();
        apply_action(&t, &Action::SwitchSession("work".into())).unwrap();
        assert_eq!(*t.calls.borrow(), vec!["switch:work"]);
    }

    #[test]
    fn apply_switch_window_switches_then_selects() {
        let t = FakeTmux::default();
        apply_action(&t, &Action::SwitchWindow("work".into(), 2)).unwrap();
        assert_eq!(*t.calls.borrow(), vec!["switch:work", "select:work:2"]);
    }

    #[test]
    fn pane_rows_of_one_window_yield_one_window() {
        let raw = "\
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%1\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%2\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
";
        let sessions = parse_windows(raw);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].windows.len(), 1);
    }

    #[test]
    fn agent_state_containing_separator_keeps_window_and_is_not_an_agent() {
        let raw = "work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%1\u{1f}wait\u{1f}ing\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\n";
        let sessions = parse_windows(raw);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].windows.len(), 1);
        assert!(parse_agents(raw).is_empty());
        assert_eq!(current_session(raw, Some("/tmp/x,1,3")), Some("work".to_string()));
    }

    #[test]
    fn parse_agents_keeps_only_panes_with_a_known_state() {
        let raw = "\
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%1\u{1f}waiting\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%2\u{1f}working\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%3\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}%4\u{1f}bogus\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
work\u{1f}100\u{1f}10\u{1f}1\u{1f}1\u{1f}logs\u{1f}0\u{1f}$3\u{1f}@2\u{1f}%5\u{1f}\u{1f}/p\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}
";
        let agents = parse_agents(raw);
        assert_eq!(
            agents["@1"],
            vec![
                AgentPane { pane_id: "%1".into(), state: AgentState::Waiting, reported_state: AgentState::Waiting, path: "/p".into(), background: 0, since: 0, note: String::new(), title: String::new(), pane_index: 0, cron: 0 },
                AgentPane { pane_id: "%2".into(), state: AgentState::Working, reported_state: AgentState::Working, path: "/p".into(), background: 0, since: 0, note: String::new(), title: String::new(), pane_index: 0, cron: 0 },
            ]
        );
        assert!(!agents.contains_key("@2"));
        assert_eq!(agents["@1"][0].path, "/p");
    }

    fn agent_line(pane: &str, state: &str, bg: &str, note: &str) -> String {
        format!("work\u{1f}100\u{1f}10\u{1f}1\u{1f}0\u{1f}editor\u{1f}1\u{1f}$3\u{1f}@1\u{1f}{pane}\u{1f}{state}\u{1f}/p\u{1f}{bg}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}{note}\n")
    }

    fn with_field(line: &str, index: usize, value: &str) -> String {
        let mut f: Vec<&str> = line.trim_end_matches('\n').split('\u{1f}').collect();
        f[index] = value;
        format!("{}\n", f.join("\u{1f}"))
    }

    #[test]
    fn parse_agents_reads_since_and_treats_bad_values_as_unknown() {
        let line = |since: &str| with_field(&agent_line("%1", "waiting", "", "n"), 13, since);
        assert_eq!(parse_agents(&line("1700000000"))["@1"][0].since, 1_700_000_000);
        assert_eq!(parse_agents(&line("soon"))["@1"][0].since, 0);
    }

    #[test]
    fn parse_agents_reads_pane_index() {
        let raw = with_field(&agent_line("%1", "waiting", "", ""), 15, "2");
        assert_eq!(parse_agents(&raw)["@1"][0].pane_index, 2);
    }

    #[test]
    fn gather_parse_lists_every_pane_with_index() {
        let raw = format!(
            "{}{}",
            with_field(&agent_line("%1", "waiting", "", ""), 15, "0"),
            with_field(&agent_line("%2", "", "", ""), 15, "1"),
        );
        assert_eq!(parse_panes(&raw), vec![("work".to_string(), 0, 0, "%1".to_string()), ("work".to_string(), 0, 1, "%2".to_string())]);
    }

    #[test]
    fn gather_parse_reads_server_start() {
        let with = |start: &str| with_field(&agent_line("%1", "", "", ""), 16, start);
        assert_eq!(parse_server_start(&with("1700000000")), 1_700_000_000);
        assert_eq!(parse_server_start(&with("soon")), 0);
    }

    #[test]
    fn parse_agents_reads_note_and_background() {
        let p = &parse_agents(&agent_line("%1", "working", "3", "fixing tests"))["@1"][0];
        assert_eq!((p.background, p.note.as_str(), p.state), (3, "fixing tests", AgentState::Working));
    }

    #[test]
    fn parse_agents_reads_title_between_since_and_note() {
        let raw = with_field(&agent_line("%1", "waiting", "", "n"), 14, "fix-login");
        let p = &parse_agents(&raw)["@1"][0];
        assert_eq!((p.title.as_str(), p.note.as_str()), ("fix-login", "n"));
    }

    #[test]
    fn parse_agents_reads_cron_and_treats_bad_values_as_zero() {
        let cron = |v: &str| parse_agents(&with_field(&agent_line("%1", "waiting", "", ""), 18, v))["@1"][0].cron;
        assert_eq!((cron("2"), cron(""), cron("x")), (2, 0, 0));
    }

    #[test]
    fn done_with_cron_and_idle_session_is_watching_through_merge() {
        let raw = with_field(&agent_line("%1", "done", "", "n"), 18, "1");
        let mut agents = parse_agents(&raw);
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions_of(vec![claude(10, "%1", SessionStatus::Idle, 1)]), |a, b| a == b);
        assert_eq!((agents["@1"][0].state, agents["@1"][0].cron), (AgentState::Watching, 1));
    }

    #[test]
    fn parse_agents_treats_bad_background_as_zero() {
        for bg in ["", "abc", "-1"] {
            assert_eq!(parse_agents(&agent_line("%1", "waiting", bg, ""))["@1"][0].background, 0);
        }
    }

    #[test]
    fn done_with_background_counts_as_watching_but_keeps_reported_state() {
        let p = &parse_agents(&agent_line("%1", "done", "2", ""))["@1"][0];
        assert_eq!((p.state, p.reported_state), (AgentState::Watching, AgentState::Done));
        let idle = &parse_agents(&agent_line("%1", "done", "0", ""))["@1"][0];
        assert_eq!(idle.state, AgentState::Done);
    }

    fn pane_loc(id: &str, pane_pid: u32, window: &str, index: u32) -> PaneLocation {
        PaneLocation { pane_id: id.into(), pane_pid, window_id: window.into(), path: "/w".into(), pane_index: index }
    }

    fn claude(pid: u32, pane: &str, status: SessionStatus, started_at: i64) -> crate::claude_session::ClaudeSession {
        crate::claude_session::ClaudeSession { pid, pane_id: pane.into(), status, since: 500 + pid as i64, title: format!("t{pid}"), started_at, parked_job: None, job_note: None }
    }

    fn hook_pane(id: &str, state: AgentState, bg: u32) -> AgentPane {
        AgentPane { pane_id: id.into(), state: resolve_state(state, bg, 0, None), reported_state: state, path: "/p".into(), background: bg, cron: 0, since: 7, note: "n".into(), title: String::new(), pane_index: 0 }
    }

    fn sessions_of(list: Vec<crate::claude_session::ClaudeSession>) -> HashMap<String, Vec<crate::claude_session::ClaudeSession>> {
        let mut m: HashMap<String, Vec<_>> = HashMap::new();
        for s in list {
            m.entry(s.pane_id.clone()).or_default().push(s);
        }
        m
    }

    #[test]
    fn parse_pane_locations_reads_pane_pid_and_skips_bad_pids() {
        let line = |pane: &str, pid: &str| with_field(&with_field(&agent_line(pane, "", "", ""), 15, "3"), 17, pid);
        let raw = format!("{}{}", line("%1", "4242"), line("%2", "x"));
        assert_eq!(
            parse_pane_locations(&raw),
            vec![PaneLocation { pane_id: "%1".into(), pane_pid: 4242, window_id: "@1".into(), path: "/p".into(), pane_index: 3 }]
        );
    }

    #[test]
    fn merge_sessions_discovers_agents_without_hook_state() {
        let mut agents = HashMap::new();
        let sessions = sessions_of(vec![claude(10, "%1", SessionStatus::Busy, 1), claude(11, "%2", SessionStatus::Idle, 1), claude(12, "%3", SessionStatus::Waiting, 1), claude(13, "%4", SessionStatus::Shell, 1)]);
        let panes = [pane_loc("%1", 10, "@1", 0), pane_loc("%2", 11, "@1", 1), pane_loc("%3", 12, "@2", 0), pane_loc("%4", 13, "@2", 1)];
        merge_sessions(&mut agents, &panes, &sessions, |pid, pane_pid| pid == pane_pid);
        let got = &agents["@1"];
        assert_eq!(got[0], AgentPane { pane_id: "%1".into(), state: AgentState::Working, reported_state: AgentState::Working, path: "/w".into(), background: 0, cron: 0, since: 510, note: String::new(), title: "t10".into(), pane_index: 0 });
        assert_eq!((got[1].state, got[1].reported_state, got[1].pane_index), (AgentState::Done, AgentState::Done, 1));
        assert_eq!((agents["@2"][0].state, agents["@2"][0].reported_state), (AgentState::Waiting, AgentState::Waiting));
        assert_eq!((agents["@2"][1].state, agents["@2"][1].reported_state), (AgentState::Watching, AgentState::Done));
    }

    #[test]
    fn merge_sessions_overrides_stale_hook_state_and_takes_since_and_title() {
        let mut agents = HashMap::from([("@1".to_string(), vec![hook_pane("%1", AgentState::Done, 2), hook_pane("%2", AgentState::Done, 0)])]);
        let sessions = sessions_of(vec![claude(10, "%1", SessionStatus::Idle, 1), claude(11, "%2", SessionStatus::Busy, 1)]);
        let panes = [pane_loc("%1", 10, "@1", 0), pane_loc("%2", 11, "@1", 1)];
        merge_sessions(&mut agents, &panes, &sessions, |pid, pane_pid| pid == pane_pid);
        let (a, b) = (&agents["@1"][0], &agents["@1"][1]);
        assert_eq!((a.state, a.background, a.note.as_str(), a.since, a.title.as_str()), (AgentState::Done, 0, "n", 510, "t10"));
        assert_eq!((b.state, b.reported_state), (AgentState::Working, AgentState::Done));
        assert_eq!(a.background, 0);
    }

    #[test]
    fn merge_sessions_keeps_hook_background_while_session_is_in_shell() {
        let mut agents = HashMap::from([("@1".to_string(), vec![hook_pane("%1", AgentState::Done, 2)])]);
        let sessions = sessions_of(vec![claude(10, "%1", SessionStatus::Shell, 1)]);
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions, |a, b| a == b);
        assert_eq!(agents["@1"][0].background, 2);
    }

    #[test]
    fn merge_sessions_keeps_hook_since_when_session_has_no_timestamp() {
        let mut agents = HashMap::from([("@1".to_string(), vec![hook_pane("%1", AgentState::Done, 0)])]);
        let hook_since = agents["@1"][0].since;
        let mut s = claude(10, "%1", SessionStatus::Idle, 1);
        s.since = 0;
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions_of(vec![s]), |a, b| a == b);
        assert_eq!(agents["@1"][0].since, hook_since);
    }

    #[test]
    fn merge_sessions_keeps_hook_title_when_session_has_none() {
        let mut pane = hook_pane("%1", AgentState::Working, 0);
        pane.title = "hooked".into();
        let mut agents = HashMap::from([("@1".to_string(), vec![pane])]);
        let mut s = claude(10, "%1", SessionStatus::Busy, 1);
        s.title.clear();
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions_of(vec![s]), |a, b| a == b);
        assert_eq!(agents["@1"][0].title, "hooked");
    }

    #[test]
    fn merge_sessions_ignores_claimants_outside_the_pane_process_tree() {
        let mut agents = HashMap::new();
        let sessions = sessions_of(vec![claude(99, "%1", SessionStatus::Busy, 1)]);
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions, |_, _| false);
        assert!(agents.is_empty());
    }

    #[test]
    fn merge_sessions_attaches_a_pid_equal_to_the_pane_pid() {
        let mut agents = HashMap::new();
        let sessions = sessions_of(vec![claude(10, "%1", SessionStatus::Busy, 1)]);
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions, |pid, pane_pid| pid == pane_pid);
        assert_eq!(agents["@1"].len(), 1);
    }

    #[test]
    fn merge_sessions_matches_by_pane_id_after_a_session_rename() {
        let mut agents = HashMap::new();
        let sessions = sessions_of(vec![claude(10, "%5", SessionStatus::Busy, 1)]);
        merge_sessions(&mut agents, &[pane_loc("%5", 10, "@1", 0)], &sessions, |a, b| a == b);
        assert_eq!(agents["@1"][0].pane_id, "%5");
    }

    #[test]
    fn merge_sessions_prefers_the_newest_descending_claimant() {
        let mut agents = HashMap::new();
        let sessions = sessions_of(vec![claude(20, "%1", SessionStatus::Idle, 1), claude(21, "%1", SessionStatus::Busy, 9), claude(22, "%1", SessionStatus::Waiting, 99)]);
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &sessions, |pid, _| pid != 22);
        assert_eq!(agents["@1"][0].state, AgentState::Working);
    }

    #[test]
    fn merge_sessions_trusts_a_parked_job_over_the_frozen_hook() {
        let mut agents: HashMap<String, Vec<AgentPane>> = HashMap::new();
        let mut waiting = hook_pane("%1", AgentState::Waiting, 2);
        waiting.cron = 1;
        agents.insert("@1".into(), vec![waiting, hook_pane("%2", AgentState::Done, 0)]);
        let mut working = claude(10, "%1", SessionStatus::Busy, 1);
        working.job_note = Some(String::new());
        let mut blocked = claude(11, "%2", SessionStatus::Idle, 1);
        blocked.job_note = Some("OK to post?".into());
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0), pane_loc("%2", 11, "@1", 1)], &sessions_of(vec![working, blocked]), |a, b| a == b);
        let got = &agents["@1"];
        assert_eq!((got[0].state, got[0].background, got[0].cron, got[0].note.as_str()), (AgentState::Working, 0, 0, ""));
        assert_eq!((got[1].state, got[1].note.as_str()), (AgentState::Done, "OK to post?"));
    }

    #[test]
    fn merge_sessions_with_no_sessions_changes_nothing() {
        let mut agents = HashMap::from([("@1".to_string(), vec![hook_pane("%1", AgentState::Working, 0)])]);
        let before = agents.clone();
        merge_sessions(&mut agents, &[pane_loc("%1", 10, "@1", 0)], &HashMap::new(), |_, _| true);
        assert_eq!(agents, before);
    }

    #[test]
    fn resolve_state_follows_the_session_status_table() {
        use AgentState::*;
        use SessionStatus as S;
        let cases = [
            ((Waiting, 0, 0, S::Busy), Waiting),
            ((Working, 0, 0, S::Busy), Working),
            ((Done, 0, 0, S::Busy), Working),
            ((Done, 0, 0, S::Waiting), Waiting),
            ((Working, 0, 0, S::Shell), Watching),
            ((Done, 0, 0, S::Shell), Watching),
            ((Done, 0, 1, S::Idle), Watching),
            ((Done, 2, 0, S::Idle), Done),
            ((Working, 0, 0, S::Idle), Done),
            ((Waiting, 0, 0, S::Idle), Done),
        ];
        for ((hook, bg, cron, status), want) in cases {
            assert_eq!(resolve_state(hook, bg, cron, Some(status)), want, "{hook:?} bg={bg} cron={cron} {status:?}");
        }
    }

    #[test]
    fn resolve_state_without_a_session_file_trusts_the_hook() {
        use AgentState::*;
        assert_eq!(resolve_state(Done, 2, 0, None), Watching);
        assert_eq!(resolve_state(Done, 0, 1, None), Watching);
        assert_eq!(resolve_state(Done, 0, 0, None), Done);
        assert_eq!(resolve_state(Working, 2, 1, None), Working);
        assert_eq!(resolve_state(Waiting, 2, 1, None), Waiting);
    }

    #[test]
    fn note_with_raw_newline_is_truncated_without_bogus_rows() {
        let raw = format!("{}the rest of the note\n{}", agent_line("%1", "working", "0", "first line\n"), agent_line("%2", "done", "0", "ok"));
        let agents = parse_agents(&raw);
        assert_eq!(agents["@1"].len(), 2);
        assert_eq!(agents["@1"][0].note, "first line");
        assert_eq!(parse_windows(&raw)[0].windows.len(), 1);
    }

    #[test]
    fn agent_state_parse_round_trips_and_rejects_unknown() {
        assert_eq!(AgentState::parse("waiting"), Some(AgentState::Waiting));
        assert_eq!(AgentState::parse("done"), Some(AgentState::Done));
        assert_eq!(AgentState::parse("working"), Some(AgentState::Working));
        assert_eq!(AgentState::parse(""), None);
        assert_eq!(AgentState::parse("Waiting"), None);
    }

    #[test]
    fn apply_switch_pane_switches_selects_window_then_pane() {
        let t = FakeTmux::default();
        apply_action(&t, &Action::SwitchPane("work".into(), 2, "%7".into())).unwrap();
        assert_eq!(*t.calls.borrow(), vec!["switch:work", "select:work:2", "select_pane:%7"]);
    }

    #[test]
    fn publish_target_sets_option_instead_of_switching() {
        let t = FakeTmux::default();
        publish_target(&t, "jeffdt.com").unwrap();
        assert_eq!(*t.calls.borrow(), vec!["set-option:@rolomux_target:jeffdt.com:"]);
    }

    #[test]
    fn fake_tmux_records_rename_session_call() {
        let t = FakeTmux::default();
        t.rename_session("old", "new").unwrap();
        assert_eq!(*t.calls.borrow(), vec!["rename-session:old:new"]);
    }

    #[test]
    fn fake_tmux_records_rename_window_call() {
        let t = FakeTmux::default();
        t.rename_window("work", 2, "logs").unwrap();
        assert_eq!(*t.calls.borrow(), vec!["rename-window:work:2:logs"]);
    }

    #[test]
    fn fake_tmux_with_gather_returns_configured_snapshot() {
        let t = FakeTmux::with_gather(Gathered {
            sessions: vec![Session {
                id: "$3".into(),
                name: "work".into(),
                activity: 0,
                created: 0,
                attached: true,
                windows: vec![],
            }],
            current: Some("work".to_string()),
            ..Default::default()
        });
        let g = t.gather();
        assert_eq!(g.current.as_deref(), Some("work"));
        assert_eq!(g.sessions[0].id, "$3");
    }

    #[test]
    fn parse_detach_on_destroy_reads_off() {
        assert_eq!(parse_detach_on_destroy("detach-on-destroy off\n"), Some(true));
    }

    #[test]
    fn parse_detach_on_destroy_reads_on() {
        assert_eq!(parse_detach_on_destroy("detach-on-destroy on\n"), Some(false));
    }

    #[test]
    fn parse_detach_on_destroy_empty_output_is_none() {
        // A session with no local override prints nothing at session scope
        // (verified empirically against a live tmux 3.7b) -- callers must
        // fall back to the global query, not assume "on".
        assert_eq!(parse_detach_on_destroy(""), None);
        assert_eq!(parse_detach_on_destroy("\n"), None);
    }

    #[test]
    fn parse_attached_window_reads_session_and_window_id() {
        assert_eq!(
            parse_attached_window("work\u{1f}@42\n"),
            Some(("work".to_string(), "@42".to_string()))
        );
    }

    #[test]
    fn parse_attached_window_missing_fields_is_none() {
        assert_eq!(parse_attached_window(""), None);
        assert_eq!(parse_attached_window("work\u{1f}"), None);
    }

    #[test]
    fn parse_located_window_reads_first_matching_line() {
        assert_eq!(
            parse_located_window("beta\u{1f}0\n"),
            Some(("beta".to_string(), 0))
        );
    }

    #[test]
    fn parse_located_window_empty_output_is_none() {
        assert_eq!(parse_located_window(""), None);
    }

    #[test]
    fn fake_tmux_records_swap_and_move_and_placeholder_calls() {
        let t = FakeTmux::with_gather(Gathered::default());
        t.swap_window("work", 2, 1).unwrap();
        t.move_window("alpha", 1, "beta", 0, true).unwrap();
        t.move_window("alpha", 1, "beta", 3, false).unwrap();
        t.new_placeholder_window("alpha").unwrap();
        assert_eq!(
            *t.calls.borrow(),
            vec![
                "swap-window:work:2:1".to_string(),
                "move-window:alpha:1:beta:0:before".to_string(),
                "move-window:alpha:1:beta:3:after".to_string(),
                "new-window:alpha".to_string(),
            ]
        );
    }

    #[test]
    fn fake_tmux_detach_on_destroy_off_defaults_false_and_is_settable() {
        let t = FakeTmux::with_gather(Gathered::default());
        assert!(!t.detach_on_destroy_off("any"));
        let t2 = FakeTmux::with_gather(Gathered::default()).with_detach_on_destroy_off(true);
        assert!(t2.detach_on_destroy_off("any"));
    }

    #[test]
    fn fake_tmux_records_new_session_with_name_and_window() {
        let t = FakeTmux::default();
        t.new_session("proj", Some("editor")).unwrap();
        assert_eq!(*t.calls.borrow(), vec!["new-session:proj:Some(\"editor\")"]);
    }

    #[test]
    fn fake_tmux_records_new_session_with_name_only() {
        let t = FakeTmux::default();
        t.new_session("scratch", None).unwrap();
        assert_eq!(*t.calls.borrow(), vec!["new-session:scratch:None"]);
    }

    #[test]
    fn fake_tmux_new_session_fails_when_configured() {
        let t = FakeTmux::default().with_new_session_fails(true);
        let result = t.new_session("proj", Some("editor"));
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Other);
    }
}
