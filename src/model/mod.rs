mod types;
pub use types::*;

mod reorder;
pub use reorder::WindowMove;
use reorder::PendingWindowMove;

mod kill;
pub use kill::KillTarget;
use kill::PendingKill;

mod rename;
pub use rename::{PendingRename, RenameTarget};

mod settings;
pub use settings::SettingsRow;
use settings::SettingsUiState;

mod groups;
use groups::PendingGroupDelete;

mod move_mode;
pub use move_mode::MovingWindow;

mod quick_create;

mod create;
pub use create::{CreateStage, PendingCreate};
pub use create::CreatePlacement;
#[cfg(test)]
pub use create::BreakOutSource;
use create::CreatePrompt;

mod search;

mod dormant;

mod swap_indicator;
pub use swap_indicator::SwapDirection;
use swap_indicator::SwapIndicator;

mod blink;
pub use blink::WorkingAnimation;

mod agents;

pub mod note;

use crate::store::{AgentLayout, Config};
use std::collections::{HashMap, HashSet};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Current unix time in seconds, 0 if the clock is before the epoch.
fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub struct PickerState {
    all: Vec<Session>,
    pub groups: Vec<Group>,
    expanded: HashSet<String>,
    /// Sessions expanded only because a window move passed into them; the
    /// next move out of one collapses it again. Never persisted.
    pub passed_through: HashSet<String>,
    dormant: HashSet<String>,
    dormant_windows: HashSet<(String, u32)>,
    /// Parked agent panes by pane id, with the agent's `since` when parked.
    dormant_panes: HashMap<String, i64>,
    /// Pinned agent pane ids in pin order.
    pinned_panes: Vec<String>,
    focus_mode: bool,
    /// Session-only suspension of focus mode; never persisted.
    peeking: bool,
    /// Session the popup was opened from, as resolved from `$TMUX`.
    pub current_session: Option<String>,
    /// Agent view lists the longest-waiting agent first instead of the newest.
    pub agents_oldest_first: bool,
    /// Agent view shows one list instead of a section per state.
    pub agents_layout: AgentLayout,
    /// Agent view leaves out agents that are working.
    pub agents_hide_working: bool,
    pub cursor: usize,
    pub dirty: bool,
    pub mode: Mode,
    pub query: String,
    search_cursor: usize,
    /// Cursor position within the group list in `Mode::Groups`.
    pub group_cursor: usize,
    /// In-flight rename buffer; `Some` while a rename is in progress.
    pub group_edit: Option<String>,
    /// The session (and window index, if the cursor was on a window row)
    /// the cursor was on when `g` raised to group altitude; `exit_groups`'s
    /// target to return to. Tracked by identity, not a raw `visible_rows`
    /// index, because a reorder or delete performed while raised changes
    /// which row that index points at without changing the row count.
    /// `None` outside group altitude.
    altitude_origin: Option<(String, Option<u32>)>,
    /// The window locked by `m` while the user picks a destination session.
    moving_window: Option<MovingWindow>,
    /// The session locked by `m` while the user picks a destination group.
    moving_session: Option<String>,
    /// In-flight session/window rename buffer; `Some` while a rename is in progress.
    rename_edit: Option<String>,
    /// In-flight `⇧N` quick-create buffer; `Some` while naming a new empty
    /// group placed below the currently-selected session's group. See
    /// `src/model/quick_create.rs`.
    quick_create_edit: Option<String>,
    /// Set when the in-flight quick-create came from `b` on a session: the
    /// new group takes that session with it instead of starting empty.
    quick_create_carries_session: bool,
    /// In-flight two-stage session-create buffer; `Some` while naming a new
    /// session (session-name stage, then optional window-name stage). See
    /// `src/model/create.rs`.
    create_prompt: Option<CreatePrompt>,
    /// In-flight window-move confirmation, armed when a press would destroy
    /// a session; `Some` until the same-direction key repeats it or any
    /// other key clears it.
    pending_window_move: Option<PendingWindowMove>,
    /// In-flight kill confirmation, armed when `x` targets a session or
    /// window; `Some` until a second `x` confirms it or any other key
    /// clears it. See `src/model/kill.rs`.
    pending_kill: Option<PendingKill>,
    /// The brief post-⇧J/⇧K directional flash (issue #130): `Some` for about
    /// a second after a session/window/group reorder, then cleared by
    /// `tick_swap_indicator`.
    swap_indicator: Option<SwapIndicator>,
    /// One-shot flag set when `group_reorder` refuses to move the inbox;
    /// cleared by any other group-mode input, mirroring
    /// `pending_window_move`'s clear-on-any-other-key lifecycle.
    group_reorder_blocked: bool,
    /// One-shot: `b` was pressed on a session's only window.
    break_out_blocked: bool,
    /// In-flight park confirmation in the agent view: the pane `d` was pressed
    /// on and the prompt shown for it, until a second `d` or any other key.
    pending_park: Option<(String, String)>,
    /// In-flight group-delete confirmation, armed when `x` targets a
    /// non-inbox group; `Some` until a second `x` confirms it or any other
    /// key clears it. See `src/model/groups.rs`.
    pending_group_delete: Option<PendingGroupDelete>,
    pub number_dormant_sessions: bool,
    pub remember_expanded_sessions: bool,
    pub clear_dormant_on_attach: bool,
    pub search_window_names: bool,
    pub session_metric: SessionMetric,
    pub new_group_color_policy: ColorPolicy,
    pub static_color: String,
    pub active_palette: Vec<String>,
    pub border_color: String,
    pub border_color_policy: ColorPolicy,
    pub shortcut_color: String,
    /// Glyph shown in the agent view for agents with background tasks.
    pub background_badge: String,
    /// Whether tree and search rows show agent badges.
    pub agent_badges: bool,
    pub working_animation: &'static WorkingAnimation,
    pub agent_auto_refresh: bool,
    /// Hours of inactivity before blocked and done agents move to the STALE section; 0 is off.
    pub stale_after_hours: u32,
    /// Current unix time, refreshed whenever agents are gathered; staleness is measured against it.
    pub now: i64,
    pub always_show_shortcuts: bool,
    pub caret_style: CaretStyle,
    pub caret_blink: bool,
    pub zero_based_jumps: bool,
    /// Whether the full-shortcut overlay (opened by `?`) is currently
    /// showing. Never persisted -- each fresh popup starts closed, same as
    /// `remember_expanded_sessions` off. See `help_visible`.
    help_visible: bool,
    pub inbox_icon: String,
    /// Transient per-open state for the settings overlay (see `SettingsUiState`).
    settings_ui: SettingsUiState,
    /// Anchors the slow-blink clock for empty create/rename placeholder text.
    /// See `src/model/blink.rs`.
    blink_since: Instant,
    /// Agent panes per tmux window id, from the latest gather.
    agents: HashMap<String, Vec<AgentPane>>,
    agent_cursor: usize,
    agent_searching: bool,
}

impl PickerState {
    pub fn build(sessions: Vec<Session>, config: &Config) -> PickerState {
        let mut state = Self::build_with_focus(sessions, config, INITIAL_FOCUS, None);
        state.apply_border_color_policy();
        state
    }

    /// Like `build`, but with an explicit initial-focus policy and current
    /// session. `build` calls this with `INITIAL_FOCUS` and no precise current
    /// (the `attached` flag is the fallback); tests use it to exercise each
    /// policy and the precise-current path directly.
    fn build_with_focus(
        sessions: Vec<Session>,
        config: &Config,
        focus: InitialFocus,
        current: Option<&str>,
    ) -> PickerState {
        let mut groups = config.groups.clone();
        ensure_single_inbox(&mut groups);
        ensure_inbox_last(&mut groups);
        let mut state = PickerState {
            all: sessions,
            groups,
            expanded: if config.remember_expanded_sessions {
                config.expanded.iter().cloned().collect()
            } else {
                HashSet::new()
            },
            passed_through: HashSet::new(),
            dormant: config.dormant.iter().cloned().collect(),
            dormant_windows: config
                .dormant_windows
                .iter()
                .map(|w| (w.session.clone(), w.index))
                .collect(),
            dormant_panes: config.dormant_panes.iter().map(|p| (p.id.clone(), p.since)).collect(),
            pinned_panes: config.pinned_panes.iter().map(|p| p.id.clone()).collect(),
            focus_mode: config.focus_mode,
            peeking: false,
            current_session: None,
            agents_oldest_first: config.agents_oldest_first,
            agents_layout: config.agents_layout,
            agents_hide_working: config.agents_hide_working,
            cursor: 0,
            dirty: false,
            mode: Mode::Picker,
            query: String::new(),
            search_cursor: 0,
            group_cursor: 0,
            group_edit: None,
            altitude_origin: None,
            moving_window: None,
            moving_session: None,
            rename_edit: None,
            quick_create_edit: None,
            quick_create_carries_session: false,
            create_prompt: None,
            pending_window_move: None,
            pending_kill: None,
            swap_indicator: None,
            group_reorder_blocked: false,
            break_out_blocked: false,
            pending_park: None,
            pending_group_delete: None,
            number_dormant_sessions: config.number_dormant_sessions,
            remember_expanded_sessions: config.remember_expanded_sessions,
            clear_dormant_on_attach: config.clear_dormant_on_attach,
            search_window_names: config.search_window_names,
            session_metric: config.session_metric,
            new_group_color_policy: config.new_group_color_policy,
            static_color: config.static_color.clone(),
            active_palette: config.active_palette.clone(),
            border_color: config.border_color.clone(),
            border_color_policy: config.border_color_policy,
            shortcut_color: config.shortcut_color.clone(),
            background_badge: config.background_badge.clone(),
            agent_badges: config.agent_badges,
            working_animation: config.working_animation,
            agent_auto_refresh: config.agent_auto_refresh,
            stale_after_hours: config.stale_after_hours,
            now: now_unix(),
            always_show_shortcuts: config.always_show_shortcuts,
            caret_style: config.caret_style,
            caret_blink: config.caret_blink,
            zero_based_jumps: config.zero_based_jumps,
            help_visible: false,
            inbox_icon: config.inbox_icon.clone(),
            settings_ui: SettingsUiState::default(),
            blink_since: Instant::now(),
            agents: HashMap::new(),
            agent_cursor: 0,
            agent_searching: false,
        };
        state.apply_clear_dormant_on_attach();
        state.apply_initial_focus(focus, current);
        state
    }

    /// Like `build`, but seeds the transient expand set from `expanded`
    /// instead of from `config.expanded`/`remember_expanded_sessions`. Used
    /// to rebuild the picker after a mid-run session/window rename, so a
    /// session expanded this run (even with "remember expanded" off)
    /// survives the rebuild under its possibly-new name.
    pub fn build_with_expanded(sessions: Vec<Session>, config: &Config, expanded: Vec<String>) -> PickerState {
        let mut state = Self::build_with_focus(sessions, config, INITIAL_FOCUS, None);
        state.expanded = expanded.into_iter().collect();
        state.mode = Mode::Picker;
        state
    }

    /// Refine the initial cursor with the precise current-session name resolved
    /// from `$TMUX` (which `build` can't see). Only applies under the
    /// `CurrentSession` policy, so swapping `INITIAL_FOCUS` to `FirstRow` is
    /// still honored. Called by `main` right after `build`.
    pub fn refocus_current(&mut self, current: Option<&str>) {
        if let (InitialFocus::CurrentSession, Some(name)) = (INITIAL_FOCUS, current) {
            self.focus_current(name);
        }
    }

    /// Focus the session the popup was launched from: its active window row
    /// when the session is expanded (so the cursor starts where the user
    /// actually is), otherwise its session row.
    fn focus_current(&mut self, name: &str) {
        self.focus_session(name);
        if !self.is_expanded(name) {
            return;
        }
        let active = self
            .all
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.windows.iter().find(|w| w.active))
            .map(|w| w.index);
        if let Some(index) = active {
            self.focus_window(name, index);
        }
    }

    /// Place the cursor according to `focus`. For `CurrentSession`, prefer the
    /// precise `current` name (resolved from `$TMUX`), then the `attached`
    /// flag, then leave it on the first row (the `cursor: 0` default).
    fn apply_initial_focus(&mut self, focus: InitialFocus, current: Option<&str>) {
        if let InitialFocus::CurrentSession = focus {
            let target = current
                .map(str::to_string)
                .or_else(|| self.all.iter().find(|s| s.attached).map(|s| s.name.clone()));
            if let Some(name) = target {
                self.focus_current(&name);
            }
        }
    }

    /// The index of the group that owns `name`: either the group whose
    /// `members` literally lists it, or -- if no group does -- the inbox
    /// group, which absorbs anything not explicitly filed elsewhere. A
    /// session belongs to at most one *explicit* group (first match wins if
    /// config lists it twice); this only returns `None` if the inbox
    /// invariant somehow doesn't hold, which `ensure_single_inbox` prevents.
    pub fn group_index_of(&self, name: &str) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.members.iter().any(|m| m == name))
            .or_else(|| self.inbox_index())
    }

    /// Sessions that fall back to inbox group `gi` (via `group_index_of`)
    /// and aren't excluded by `is_excluded`, sorted oldest-created-first.
    /// Shared by the move logic below (`effective_order`, which excludes
    /// this group's own already-persisted members) and by `ordered()`'s
    /// restructuring in Task 4 (which excludes whatever's already been
    /// placed in the output so far) -- both need "the inbox's virtual,
    /// never-persisted tail," and should not duplicate this filter/sort.
    fn inbox_overflow(&self, gi: usize, mut is_excluded: impl FnMut(&str) -> bool) -> Vec<&Session> {
        let mut rest: Vec<&Session> = self
            .all
            .iter()
            .filter(|s| !is_excluded(&s.name) && self.group_index_of(&s.name) == Some(gi))
            .collect();
        rest.sort_by(|a, b| a.created.cmp(&b.created).then(a.name.cmp(&b.name)));
        rest
    }

    /// The index of the one group flagged `inbox: true`. `PickerState`
    /// always has exactly one after construction (see `build_with_focus`),
    /// so this is only `None` before that invariant is established.
    pub fn inbox_index(&self) -> Option<usize> {
        self.groups.iter().position(|g| g.inbox)
    }

    /// Group id for each entry of `ordered()`. Parallel to `ordered()` so the
    /// UI can emit a section header wherever this value changes. Always
    /// resolvable now -- every session belongs to some group, the inbox at
    /// worst -- so unlike the pre-issue-#23 residual bucket there is no
    /// `None` case left to represent.
    pub fn ordered_group_ids(&self) -> Vec<usize> {
        self.ordered()
            .iter()
            .map(|s| self.group_index_of(&s.name).unwrap_or(0))
            .collect()
    }

    pub fn ordered(&self) -> Vec<&Session> {
        let mut out: Vec<&Session> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (gi, g) in self.groups.iter().enumerate() {
            for name in &g.members {
                if seen.contains(name.as_str()) {
                    continue; // guard against a session listed in two groups
                }
                if let Some(sess) = self.all.iter().find(|s| &s.name == name) {
                    out.push(sess);
                    seen.insert(name.as_str());
                }
            }
            if g.inbox {
                // Sessions nobody has explicitly filed anywhere: they belong
                // to this block too (via group_index_of's fallback), but
                // aren't in `members` yet. Render them right after this
                // group's real members, oldest-created first, wherever this
                // group currently sits -- not appended at the very end of
                // the whole list.
                for sess in self.inbox_overflow(gi, |name| seen.contains(name)) {
                    out.push(sess);
                    seen.insert(sess.name.as_str());
                }
            }
        }
        if self.focus_mode() {
            out.retain(|s| !self.dormant.contains(&s.name) || s.attached);
        }
        out
    }

    pub fn visible_rows(&self) -> Vec<Row> {
        let ordered = self.ordered();
        let mut rows = Vec::new();
        for (si, sess) in ordered.iter().enumerate() {
            rows.push(Row::Session(si));
            if self.expanded.contains(&sess.name) {
                for (wi, w) in sess.windows.iter().enumerate() {
                    if self.window_visible(&sess.name, w.index, w.active) {
                        rows.push(Row::Window(si, wi));
                    }
                }
            }
        }
        rows
    }

    pub fn move_cursor(&mut self, delta: i32) {
        self.cursor = move_index_with_edge_wrap(self.cursor, delta, self.visible_rows().len());
    }

    fn cursor_ordered_index(&self) -> Option<usize> {
        let rows = self.visible_rows();
        rows.get(self.cursor).map(|r| match r {
            Row::Session(si) => *si,
            Row::Window(si, _) => *si,
        })
    }

    /// The identity of the row under the cursor: a session name, plus its
    /// tmux window index if the cursor is on a window row. Unlike a raw
    /// `visible_rows` index, this identity survives a reorder or delete that
    /// shifts row positions -- see `search_cursor_target`, the analogous
    /// helper for search mode's cursor.
    fn cursor_target(&self) -> Option<(String, Option<u32>)> {
        let rows = self.visible_rows();
        let ordered = self.ordered();
        match rows.get(self.cursor)? {
            Row::Session(si) => Some((ordered[*si].name.clone(), None)),
            Row::Window(si, wi) => {
                let sess = ordered[*si];
                Some((sess.name.clone(), Some(sess.windows[*wi].index)))
            }
        }
    }

    /// The visible-rows index currently holding `name` (a session row when
    /// `window` is `None`, else the specific window row), if it's still
    /// visible. The identity-based counterpart to `focus_session`/
    /// `focus_window`, used to re-derive an origin row after a mutation may
    /// have shifted row positions.
    fn row_index_for(&self, name: &str, window: Option<u32>) -> Option<usize> {
        let ordered = self.ordered();
        self.visible_rows().iter().position(|r| match (r, window) {
            (Row::Session(si), None) => ordered[*si].name == name,
            (Row::Window(si, wi), Some(idx)) => {
                ordered[*si].name == name && ordered[*si].windows[*wi].index == idx
            }
            _ => false,
        })
    }

    pub fn cursor_session_name(&self) -> Option<String> {
        let si = self.cursor_ordered_index()?;
        self.ordered().get(si).map(|s| s.name.clone())
    }

    pub fn is_expanded(&self, name: &str) -> bool {
        self.expanded.contains(name)
    }

    pub fn expand(&mut self) {
        if let Some(name) = self.cursor_session_name() {
            self.expand_session(&name);
        }
    }

    pub fn collapse(&mut self) {
        if let Some(name) = self.cursor_session_name() {
            self.expanded.remove(&name);
            if self.remember_expanded_sessions {
                self.dirty = true;
            }
            self.focus_session(&name);
        }
    }

    pub fn expanded_list(&self) -> Vec<String> {
        let mut v: Vec<String> = self.expanded.iter().cloned().collect();
        v.sort();
        v
    }

    /// Copy the current mutable picker state into the persisted config model.
    pub fn apply_to_config(&self, config: &mut Config) {
        config.groups = self.groups.clone();
        config.dormant = self.dormant_list();
        config.dormant_windows = self
            .dormant_windows
            .iter()
            .map(|(session, index)| {
                let id = self
                    .all
                    .iter()
                    .find(|s| &s.name == session)
                    .and_then(|s| s.windows.iter().find(|w| w.index == *index))
                    .map(|w| w.id.clone())
                    .unwrap_or_default();
                crate::store::DormantWindow { session: session.clone(), index: *index, id }
            })
            .collect();
        let mut panes: Vec<(&String, &i64)> = self.dormant_panes.iter().collect();
        panes.sort();
        config.dormant_panes = panes
            .into_iter()
            .filter_map(|(id, &since)| {
                let live = self.all.iter().find_map(|s| {
                    s.windows.iter().find_map(|w| {
                        let a = self.window_agents(w).iter().find(|a| &a.pane_id == id)?;
                        Some(crate::store::DormantPane { session: s.name.clone(), window: w.index, pane: a.pane_index, id: id.clone(), since })
                    })
                });
                live.or_else(|| config.dormant_panes.iter().find(|p| &p.id == id).cloned().map(|p| crate::store::DormantPane { since, ..p }))
            })
            .collect();
        config.pinned_panes = self
            .pinned_panes
            .iter()
            .filter_map(|id| {
                let live = self.all.iter().find_map(|s| {
                    s.windows.iter().find_map(|w| {
                        let a = self.window_agents(w).iter().find(|a| &a.pane_id == id)?;
                        Some(crate::store::PinnedPane { session: s.name.clone(), window: w.index, pane: a.pane_index, id: id.clone() })
                    })
                });
                live.or_else(|| config.pinned_panes.iter().find(|p| &p.id == id).cloned())
            })
            .collect();
        config.focus_mode = self.focus_mode;
        config.agents_oldest_first = self.agents_oldest_first;
        config.agents_layout = self.agents_layout;
        config.agents_hide_working = self.agents_hide_working;
        config.number_dormant_sessions = self.number_dormant_sessions;
        config.new_group_color_policy = self.new_group_color_policy;
        config.static_color = self.static_color.clone();
        config.active_palette = self.active_palette.clone();
        config.border_color = self.border_color.clone();
        config.border_color_policy = self.border_color_policy;
        config.inbox_icon = self.inbox_icon.clone();
        config.background_badge = self.background_badge.clone();
        config.agent_badges = self.agent_badges;
        config.working_animation = self.working_animation;
        config.agent_auto_refresh = self.agent_auto_refresh;
        config.stale_after_hours = self.stale_after_hours;
        config.remember_expanded_sessions = self.remember_expanded_sessions;
        config.clear_dormant_on_attach = self.clear_dormant_on_attach;
        config.search_window_names = self.search_window_names;
        config.session_metric = self.session_metric;
        config.shortcut_color = self.shortcut_color.clone();
        config.always_show_shortcuts = self.always_show_shortcuts;
        config.caret_style = self.caret_style;
        config.caret_blink = self.caret_blink;
        config.zero_based_jumps = self.zero_based_jumps;
        config.expanded = self.expanded_list();
    }

    /// Whether the footer's key-shortcut legend should render this frame:
    /// simply the persisted `always_show_shortcuts` preference (issue #156;
    /// this used to also have a per-popup on-demand reveal, removed when
    /// `?` was repurposed to open the full shortcuts overlay instead).
    pub fn shortcuts_visible(&self) -> bool {
        self.always_show_shortcuts
    }

    /// Whether the full-shortcut overlay (opened by `?`) is showing.
    pub fn help_visible(&self) -> bool {
        self.help_visible
    }

    /// `?` from Picker/Groups/Settings mode: open the full-shortcut overlay.
    /// Not persisted and not `dirty` -- like the search query or an
    /// in-flight rename buffer, this is per-popup UI state.
    pub fn open_help(&mut self) {
        self.help_visible = true;
    }

    /// `?`, `Esc`, or `q` while the overlay is showing: close it.
    pub fn close_help(&mut self) {
        self.help_visible = false;
    }

    pub fn focus_session(&mut self, name: &str) {
        let rows = self.visible_rows();
        let ordered = self.ordered();
        for (i, r) in rows.iter().enumerate() {
            if let Row::Session(si) = r {
                if ordered[*si].name == name {
                    self.cursor = i;
                    return;
                }
            }
        }
    }

    /// Focus a specific window row by session name and stable tmux window
    /// index (unlike a window's name, its index survives a rename). Requires
    /// the session to already be expanded, which holds after a window rename
    /// since only a visible window row can be renamed in the first place.
    pub fn focus_window(&mut self, session: &str, index: u32) {
        let rows = self.visible_rows();
        let ordered = self.ordered();
        for (i, r) in rows.iter().enumerate() {
            if let Row::Window(si, wi) = r {
                if ordered[*si].name == session && ordered[*si].windows[*wi].index == index {
                    self.cursor = i;
                    return;
                }
            }
        }
    }

    /// Force `name` into the expanded set regardless of its prior state. An
    /// explicit expand makes it the user's, so a later window move won't
    /// collapse it.
    pub fn expand_session(&mut self, name: &str) {
        self.passed_through.remove(name);
        self.expanded.insert(name.to_string());
        if self.remember_expanded_sessions {
            self.dirty = true;
        }
    }

    /// Record a window crossing from `src` into `dst`: collapse `src` if the
    /// move itself had expanded it, and expand `dst`, remembering whether it
    /// was already open so a later move out leaves the user's own expansion
    /// alone.
    pub fn window_crossed(&mut self, src: &str, dst: &str) {
        if self.passed_through.remove(src) {
            self.collapse_session(src);
        }
        if !self.is_expanded(dst) {
            self.expand_session(dst);
            self.passed_through.insert(dst.to_string());
        }
    }

    /// Remove `name` from the expanded set regardless of prior state -- the
    /// name-based counterpart to `expand_session`, used by search mode's
    /// collapse (`search_collapse`), which re-focuses within its own row
    /// list rather than picker mode's `visible_rows`.
    pub fn collapse_session(&mut self, name: &str) {
        self.expanded.remove(name);
        if self.remember_expanded_sessions {
            self.dirty = true;
        }
    }

    /// Replace the per-window agent panes from the latest gather, ending any
    /// park whose agent has changed state since it was parked.
    pub fn set_agents(&mut self, agents: HashMap<String, Vec<AgentPane>>) {
        self.agents = agents;
        self.now = now_unix();
        let live: HashMap<&str, i64> = self.agents.values().flatten().map(|a| (a.pane_id.as_str(), a.since)).collect();
        let before = self.dormant_panes.len();
        self.dormant_panes.retain(|id, since| live.get(id.as_str()).is_none_or(|s| s == since));
        if self.dormant_panes.len() != before {
            self.dirty = true;
        }
    }

    /// Agent panes in `win`, in tmux pane order; empty when none.
    pub fn window_agents(&self, win: &Window) -> &[AgentPane] {
        if win.id.is_empty() {
            return &[];
        }
        self.agents.get(&win.id).map_or(&[], Vec::as_slice)
    }

    /// Whether the agent pane `pane_id` is marked dormant, independent of its
    /// window's and session's own flags.
    pub fn is_pane_dormant(&self, pane_id: &str) -> bool {
        self.dormant_panes.contains_key(pane_id)
    }

    /// Whether `win` of `session` is the window the popup was opened from.
    pub(super) fn is_here(&self, session: &str, win: &Window) -> bool {
        win.active && self.current_session.as_deref() == Some(session)
    }

    /// Whether the agent pane `pane_id` is pinned to the top of the agent view.
    pub fn is_pane_pinned(&self, pane_id: &str) -> bool {
        self.pinned_panes.iter().any(|id| id == pane_id)
    }

    /// Whether `agent` in window `win` of session `session` is dormant through
    /// its own flag, its window's, or its session's.
    pub fn is_agent_dormant(&self, session: &str, win: &Window, agent: &AgentPane) -> bool {
        self.is_dormant(session) || self.is_window_dormant(session, win.index) || self.is_pane_dormant(&agent.pane_id)
    }

    /// `(state, dormant)` of every agent in `sess`: live agents first, then
    /// dormant ones, each part most urgent first, so a row clipped at the card
    /// edge loses its dormant and least urgent badges.
    pub fn session_agent_states(&self, sess: &Session) -> Vec<(AgentState, bool)> {
        let mut states: Vec<(AgentState, bool)> = sess
            .windows
            .iter()
            .flat_map(|w| self.window_agents(w).iter().map(move |a| (a, w)))
            .map(|(a, w)| (a.state, self.is_agent_dormant(&sess.name, w, a)))
            .collect();
        states.sort_by_key(|&(state, dormant)| (dormant, state));
        states
    }

    pub fn selected_action(&self) -> Option<Action> {
        let rows = self.visible_rows();
        let ordered = self.ordered();
        match rows.get(self.cursor)? {
            Row::Session(si) => {
                Some(Action::SwitchSession(ordered[*si].name.clone()))
            }
            Row::Window(si, wi) => {
                let sess = ordered[*si];
                Some(Action::SwitchWindow(sess.name.clone(), sess.windows[*wi].index))
            }
        }
    }

    fn numbered_order(&self) -> Vec<&Session> {
        self.ordered()
            .into_iter()
            .filter(|s| self.number_dormant_sessions || !self.is_dormant(&s.name))
            .collect()
    }

    /// Switch action for the session at 1-based display number `n` (grouped #1
    /// down, stable regardless of what is expanded). Visible dormant sessions
    /// participate only when `number_dormant_sessions` is enabled. `None` if
    /// out of range.
    pub fn action_for_session_number(&self, n: usize) -> Option<Action> {
        self.session_name_for_number(n).map(Action::SwitchSession)
    }

    /// Name of the session at 1-based display number `n`, under the same
    /// numbering as `action_for_session_number`. `None` if out of range.
    pub fn session_name_for_number(&self, n: usize) -> Option<String> {
        let idx = n.checked_sub(1)?;
        self.numbered_order().get(idx).map(|s| s.name.clone())
    }

    /// Switch action for the next (`delta` 1) or previous (`delta` -1)
    /// non-dormant session after the current one in visible order, wrapping
    /// at the ends. Backs the UI-less `--next`/`--prev` flags. Dormant
    /// sessions are always skipped, even with focus mode off, since the point
    /// is landing on sessions with live work. `current` falls back to the
    /// `attached` flag, same as initial focus. `None` when no other candidate
    /// exists.
    pub fn cycle_action(&self, current: Option<&str>, delta: i32) -> Option<Action> {
        let ordered = self.ordered();
        let current = current.or_else(|| ordered.iter().find(|s| s.attached).map(|s| s.name.as_str()));
        let len = ordered.len() as i32;
        let start = current
            .and_then(|name| ordered.iter().position(|s| s.name == name))
            .map_or(if delta > 0 { -1 } else { len }, |i| i as i32);
        (1..=len)
            .map(|step| ordered[(start + delta * step).rem_euclid(len) as usize])
            .find(|s| Some(s.name.as_str()) != current && !self.is_dormant(&s.name))
            .map(|s| Action::SwitchSession(s.name.clone()))
    }

    /// Expand every session, or collapse all if everything is already expanded.
    /// Keeps the cursor on the same session.
    pub fn toggle_all(&mut self) {
        let focus = self.cursor_session_name();
        if self.expanded.len() >= self.all.len() {
            self.expanded.clear();
        } else {
            self.expanded = self.all.iter().map(|s| s.name.clone()).collect();
        }
        self.passed_through.clear();
        if self.remember_expanded_sessions {
            self.dirty = true;
        }
        if let Some(name) = focus {
            self.focus_session(&name);
        }
    }
}

/// Move within a bounded list, wrapping one-row cursor steps at the edges.
fn move_index_with_edge_wrap(index: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let max = len - 1;
    let index = index.min(max);
    if delta == -1 && index == 0 {
        max
    } else if delta == 1 && index == max {
        0
    } else {
        (index as i32 + delta).clamp(0, max as i32) as usize
    }
}

/// Shared constructors for the `model` submodule test suites. `pub(crate)` and
/// `#[cfg(test)]` so every module's own `mod tests` can build fixtures the same
/// way without redefining them.
#[cfg(test)]
pub(crate) mod test_support {
    use super::{Group, PickerState, Session, Window};
    use crate::store::Config;

    pub fn s(name: &str, activity: i64, created: i64) -> Session {
        Session { id: String::new(),
            name: name.into(),
            activity,
            created,
            attached: false,
            windows: vec![Window { id: String::new(), index: 0, name: "w".into(), active: true }],
        }
    }

    pub fn win(index: u32, name: &str) -> Window {
        Window { id: String::new(), index, name: name.into(), active: false }
    }

    pub fn win_active(index: u32, name: &str) -> Window {
        Window { id: String::new(), index, name: name.into(), active: index == 0 }
    }

    pub fn session_with_windows(name: &str, created: i64, windows: Vec<Window>) -> Session {
        Session { id: String::new(), name: name.into(), activity: created, created, attached: false, windows }
    }

    pub fn state_with_two_groups() -> PickerState {
        // groups: G1=[a,b], G2=[c]; residual d,e by activity (d 40 > e 30)
        let sessions = vec![s("a", 1, 1), s("b", 1, 2), s("c", 1, 3), s("d", 40, 4), s("e", 30, 5)];
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "G1".into(), members: vec!["a".into(), "b".into()], color: String::new(), ..Default::default() },
                Group { name: "G2".into(), members: vec!["c".into()], color: String::new(), ..Default::default() },
            ],
            ..Default::default()
        };
        PickerState::build(sessions, &cfg)
    }

    pub fn grouped_state() -> PickerState {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2), s("c", 1, 3)];
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "G1".into(), members: vec!["a".into()], color: String::new(), ..Default::default() },
                Group { name: "G2".into(), members: vec!["b".into()], color: String::new(), ..Default::default() },
            ],
            ..Default::default()
        };
        PickerState::build(sessions, &cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::store::Config;

    fn cycle_target(st: &PickerState, current: Option<&str>, delta: i32) -> Option<String> {
        match st.cycle_action(current, delta)? {
            Action::SwitchSession(name) => Some(name),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn cycle_moves_through_visible_order_with_wraparound() {
        let st = grouped_state(); // order: a, b, c
        assert_eq!(cycle_target(&st, Some("a"), 1).as_deref(), Some("b"));
        assert_eq!(cycle_target(&st, Some("c"), 1).as_deref(), Some("a"));
        assert_eq!(cycle_target(&st, Some("a"), -1).as_deref(), Some("c"));
        assert_eq!(cycle_target(&st, Some("b"), -1).as_deref(), Some("a"));
    }

    #[test]
    fn cycle_skips_dormant_even_without_focus_mode() {
        let mut st = grouped_state();
        st.dormant.insert("b".into());
        assert_eq!(cycle_target(&st, Some("a"), 1).as_deref(), Some("c"));
        assert_eq!(cycle_target(&st, Some("c"), -1).as_deref(), Some("a"));
        assert_eq!(cycle_target(&st, Some("b"), 1).as_deref(), Some("c"));
    }

    #[test]
    fn cycle_returns_none_when_nothing_else_is_active() {
        let mut st = grouped_state();
        st.dormant.insert("b".into());
        st.dormant.insert("c".into());
        assert_eq!(cycle_target(&st, Some("a"), 1), None);
    }

    #[test]
    fn cycle_falls_back_to_attached_then_ends() {
        let mut st = grouped_state();
        st.all.iter_mut().find(|s| s.name == "b").unwrap().attached = true;
        assert_eq!(cycle_target(&st, None, 1).as_deref(), Some("c"));
        st.all.iter_mut().for_each(|s| s.attached = false);
        assert_eq!(cycle_target(&st, None, 1).as_deref(), Some("a"));
        assert_eq!(cycle_target(&st, None, -1).as_deref(), Some("c"));
    }

    #[test]
    fn expand_session_marks_dirty_only_when_remembering() {
        let sessions = vec![s("a", 1, 1)];
        let cfg = Config::default();
        let mut st = PickerState::build(sessions, &cfg);
        st.expand_session("a");
        assert!(st.is_expanded("a"));
        assert!(!st.dirty); // remember_expanded_sessions defaults to false
    }

    #[test]
    fn window_crossed_collapses_only_sessions_the_move_expanded() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 1), s("c", 1, 1)];
        let mut st = PickerState::build(sessions, &Config::default());
        st.expand_session("a");
        st.window_crossed("a", "b");
        assert!(st.is_expanded("a"), "user-expanded source stays open");
        assert!(st.is_expanded("b"));
        st.window_crossed("b", "c");
        assert!(!st.is_expanded("b"), "passed-through session collapses");
        assert!(st.is_expanded("c"), "landing session stays open");
        st.focus_session("c");
        st.expand();
        st.window_crossed("c", "a");
        assert!(st.is_expanded("c"), "manual expand claims the session");
        st.window_crossed("a", "b");
        st.toggle_all();
        st.toggle_all();
        st.window_crossed("b", "c");
        assert!(st.is_expanded("b"), "toggle-all claims every session");
    }

    #[test]
    fn collapse_session_removes_regardless_of_cursor_and_marks_dirty_only_when_remembering() {
        let sessions = vec![s("a", 1, 1)];
        let cfg = Config::default();
        let mut st = PickerState::build(sessions, &cfg);
        st.expand_session("a");
        st.collapse_session("a");
        assert!(!st.is_expanded("a"));
        assert!(!st.dirty, "off: collapse_session does not persist");

        st.remember_expanded_sessions = true;
        st.expand_session("a");
        st.dirty = false;
        st.collapse_session("a");
        assert!(st.dirty, "on: collapse_session persists");
    }

    #[test]
    fn group_index_of_falls_back_to_inbox_for_unlisted_sessions() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2)];
        let cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() }],
            ..Default::default()
        };
        let st = PickerState::build(sessions, &cfg);
        assert_eq!(st.group_index_of("a"), Some(0));
        assert_eq!(st.group_index_of("b"), st.inbox_index());
        assert_ne!(st.inbox_index(), Some(0));
    }

    #[test]
    fn all_named_colors_has_sixteen_unique_entries() {
        assert_eq!(ALL_NAMED_COLORS.len(), 16);
        let mut sorted = ALL_NAMED_COLORS.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 16, "no duplicate color names");
    }

    #[test]
    fn initial_focus_prefers_precise_current_over_attached() {
        // Ordered top is "a"; "b" carries the attached flag, but the precise
        // current (from $TMUX) is "c" -- the precise signal must win.
        let mut sessions = vec![s("a", 30, 1), s("b", 20, 2), s("c", 10, 3)];
        sessions[1].attached = true;
        let cfg = Config { groups: vec![], ..Default::default() };
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::CurrentSession, Some("c"));
        assert_eq!(state.cursor_session_name().as_deref(), Some("c"));
    }

    #[test]
    fn initial_focus_current_falls_back_to_attached_flag() {
        // No precise current; the attached flag ("b") is the fallback.
        let mut sessions = vec![s("a", 30, 1), s("b", 10, 2)];
        sessions[1].attached = true;
        let cfg = Config { groups: vec![], ..Default::default() };
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::CurrentSession, None);
        assert_eq!(state.cursor_session_name().as_deref(), Some("b"));
    }

    fn expanded_current_fixture(expanded: bool) -> (Vec<Session>, Config) {
        let mut b = session_with_windows("b", 2, vec![win(0, "editor"), win(1, "logs"), win(2, "tests")]);
        b.windows[1].active = true;
        let sessions = vec![s("a", 30, 1), b];
        let cfg = Config {
            groups: vec![],
            remember_expanded_sessions: true,
            expanded: if expanded { vec!["b".into()] } else { vec![] },
            ..Default::default()
        };
        (sessions, cfg)
    }

    #[test]
    fn initial_focus_lands_on_active_window_when_current_session_is_expanded() {
        let (sessions, cfg) = expanded_current_fixture(true);
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::CurrentSession, Some("b"));
        assert_eq!(state.visible_rows()[state.cursor], Row::Window(1, 1));
    }

    #[test]
    fn initial_focus_stays_on_session_row_when_current_session_is_collapsed() {
        let (sessions, cfg) = expanded_current_fixture(false);
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::CurrentSession, Some("b"));
        assert_eq!(state.visible_rows()[state.cursor], Row::Session(1));
    }

    #[test]
    fn refocus_current_lands_on_active_window_when_expanded() {
        let (sessions, cfg) = expanded_current_fixture(true);
        let mut state = PickerState::build(sessions, &cfg);
        state.refocus_current(Some("b"));
        assert_eq!(state.visible_rows()[state.cursor], Row::Window(1, 1));
    }

    #[test]
    fn initial_focus_first_row_ignores_current_and_attached() {
        let mut sessions = vec![s("a", 30, 1), s("b", 10, 2)];
        sessions[1].attached = true;
        let cfg = Config { groups: vec![], ..Default::default() };
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::FirstRow, Some("b"));
        assert_eq!(state.cursor, 0);
        assert_eq!(state.cursor_session_name().as_deref(), Some("a"));
    }

    #[test]
    fn initial_focus_current_falls_back_to_first_row_when_nothing_matches() {
        let sessions = vec![s("a", 30, 1), s("b", 10, 2)];
        let cfg = Config { groups: vec![], ..Default::default() };
        let state =
            PickerState::build_with_focus(sessions, &cfg, InitialFocus::CurrentSession, None);
        assert_eq!(state.cursor, 0);
        assert_eq!(state.cursor_session_name().as_deref(), Some("a"));
    }

    #[test]
    fn build_defaults_to_current_focus_via_attached_fallback() {
        // Canary for the shipped INITIAL_FOCUS default; update if it is swapped.
        let mut sessions = vec![s("a", 30, 1), s("b", 10, 2)];
        sessions[1].attached = true;
        let cfg = Config { groups: vec![], ..Default::default() };
        let state = PickerState::build(sessions, &cfg);
        assert_eq!(state.cursor_session_name().as_deref(), Some("b"));
    }

    #[test]
    fn refocus_current_moves_to_named_session_and_no_ops_on_none() {
        let sessions = vec![s("a", 30, 1), s("b", 10, 2)];
        let cfg = Config { groups: vec![], ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg); // no attached -> row 0 ("a")
        state.refocus_current(Some("b"));
        assert_eq!(state.cursor_session_name().as_deref(), Some("b"));
        state.refocus_current(None); // no-op
        assert_eq!(state.cursor_session_name().as_deref(), Some("b"));
    }

    #[test]
    fn ordered_lists_groups_in_order_then_residual_by_created() {
        let sessions = vec![s("a", 10, 1), s("b", 30, 2), s("c", 20, 3), s("d", 40, 4)];
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "CONFIG".into(), members: vec!["c".into()], color: String::new(), ..Default::default() },
                Group { name: "TOOLS".into(), members: vec!["a".into()], color: String::new(), ..Default::default() },
            ],
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);
        let names: Vec<&str> = state.ordered().iter().map(|s| s.name.as_str()).collect();
        // groups first in config order (c, then a), residual unlisted by created asc (b 2, d 4)
        assert_eq!(names, vec!["c", "a", "b", "d"]);
    }

    #[test]
    fn ordered_breaks_ties_by_name_ascending() {
        let sessions = vec![s("zebra", 50, 5), s("apple", 50, 5)];
        let cfg = Config { groups: vec![], ..Default::default() };
        let state = PickerState::build(sessions, &cfg);
        let names: Vec<&str> = state.ordered().iter().map(|s| s.name.as_str()).collect();
        // both unranked with the same created time, so sort by name ascending: apple before zebra
        assert_eq!(names, vec!["apple", "zebra"]);
    }

    #[test]
    fn expand_reveals_windows_and_cursor_moves_over_them() {
        let mut sessions = vec![s("a", 10, 1), s("b", 5, 2)];
        sessions[0].windows = vec![
            Window { id: String::new(), index: 0, name: "e".into(), active: true },
            Window { id: String::new(), index: 1, name: "l".into(), active: false },
        ];
        let cfg = Config { groups: vec![], ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg);

        // Collapsed: two session rows only.
        assert_eq!(state.visible_rows().len(), 2);

        // Cursor on "a" (first), expand it.
        assert_eq!(state.cursor_session_name().as_deref(), Some("a"));
        state.expand();
        assert!(state.is_expanded("a"));
        assert!(!state.is_expanded("b"));
        assert_eq!(state.visible_rows().len(), 4); // a, a:0, a:1, b

        // Move down twice -> still within a's windows / onto b.
        state.move_cursor(1);
        state.move_cursor(1);
        assert!(matches!(state.visible_rows()[state.cursor], Row::Window(0, 1)));

        // Large jumps still land on the edge.
        state.move_cursor(5);
        assert_eq!(state.cursor, 3);
        // Moving past either edge wraps.
        state.move_cursor(1);
        assert_eq!(state.cursor, 0);
        state.move_cursor(-1);
        assert_eq!(state.cursor, 3);
    }

    #[test]
    fn selected_action_session_vs_window() {
        let mut sessions = vec![s("a", 30, 1)];
        sessions[0].windows = vec![
            Window { id: String::new(), index: 0, name: "e".into(), active: true },
            Window { id: String::new(), index: 3, name: "l".into(), active: false },
        ];
        let cfg = Config { groups: vec![], ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg);

        // On the session row.
        assert_eq!(state.selected_action(), Some(Action::SwitchSession("a".into())));

        // Expand and move onto the second window (tmux index 3).
        state.expand();
        state.move_cursor(2);
        assert_eq!(state.selected_action(), Some(Action::SwitchWindow("a".into(), 3)));
    }

    fn agent_state(windows: Vec<(&str, Vec<(&str, AgentState)>)>) -> PickerState {
        let mut sessions = vec![s("a", 30, 1)];
        sessions[0].windows = windows
            .iter()
            .enumerate()
            .map(|(i, (id, _))| Window { id: (*id).into(), index: i as u32, name: "w".into(), active: false })
            .collect();
        let cfg = Config { groups: vec![], ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg);
        state.set_agents(
            windows
                .into_iter()
                .map(|(id, ps)| {
                    (id.to_string(), ps.into_iter().map(|(p, st)| AgentPane { pane_id: p.into(), state: st, reported_state: st, path: String::new(), background: 0, since: 0, note: String::new(), title: String::new(), pane_index: 0, cron: 0 }).collect())
                })
                .collect(),
        );
        state
    }

    #[test]
    fn window_agents_looks_up_by_window_id() {
        let state = agent_state(vec![("@1", vec![("%1", AgentState::Done)]), ("@2", vec![])]);
        let w = &state.all[0].windows;
        assert_eq!(state.window_agents(&w[0]).len(), 1);
        assert!(state.window_agents(&w[1]).is_empty());
        assert!(state.window_agents(&win(9, "x")).is_empty());
    }

    #[test]
    fn session_agent_states_sort_most_urgent_first() {
        let state = agent_state(vec![
            ("@1", vec![("%1", AgentState::Working), ("%2", AgentState::Done)]),
            ("@2", vec![("%3", AgentState::Waiting)]),
        ]);
        assert_eq!(
            state.session_agent_states(&state.all[0]),
            vec![(AgentState::Waiting, false), (AgentState::Done, false), (AgentState::Working, false)]
        );
    }

    #[test]
    fn dormant_panes_round_trip_through_config() {
        let mut state = agent_state(vec![("@1", vec![("%1", AgentState::Done), ("%2", AgentState::Waiting)])]);
        state.all[0].windows[0].index = 3;
        for a in state.agents.get_mut("@1").unwrap() {
            a.pane_index = if a.pane_id == "%2" { 5 } else { 4 };
        }
        let cfg = Config {
            groups: vec![],
            dormant_panes: vec![crate::store::DormantPane { session: "a".into(), window: 3, pane: 5, id: "%2".into(), since: 0 }],
            ..Default::default()
        };
        let agents = std::mem::take(&mut state.agents);
        let state = {
            let mut st = PickerState::build(state.all.clone(), &cfg);
            st.set_agents(agents);
            st
        };
        assert!(state.is_pane_dormant("%2"));
        assert!(!state.is_pane_dormant("%1"));
        let mut out = Config::default();
        state.apply_to_config(&mut out);
        assert_eq!(out.dormant_panes, cfg.dormant_panes);
    }

    #[test]
    fn dormant_pane_not_among_current_agents_keeps_its_config_entry() {
        let mut state = agent_state(vec![("@1", vec![])]);
        state.dormant_panes.insert("%9".into(), 0);
        let kept = crate::store::DormantPane { session: "a".into(), window: 4, pane: 2, id: "%9".into(), since: 0 };
        let mut out = Config { dormant_panes: vec![kept.clone()], ..Default::default() };
        state.apply_to_config(&mut out);
        assert_eq!(out.dormant_panes, vec![kept]);
    }

    #[test]
    fn session_badges_put_dormant_last() {
        let mut state = agent_state(vec![("@1", vec![("%1", AgentState::Waiting), ("%2", AgentState::Done)])]);
        state.dormant_panes.insert("%1".into(), 0);
        assert_eq!(
            state.session_agent_states(&state.all[0]),
            vec![(AgentState::Done, false), (AgentState::Waiting, true)]
        );
    }

    #[test]
    fn window_and_session_dormancy_count_as_dormant_in_badges() {
        let mut state = agent_state(vec![("@1", vec![("%1", AgentState::Done)]), ("@2", vec![("%2", AgentState::Done)])]);
        state.dormant_windows.insert(("a".into(), 1));
        assert_eq!(state.session_agent_states(&state.all[0]), vec![(AgentState::Done, false), (AgentState::Done, true)]);
        state.dormant.insert("a".into());
        assert_eq!(state.session_agent_states(&state.all[0]), vec![(AgentState::Done, true), (AgentState::Done, true)]);
    }

    #[test]
    fn window_row_switches_window_even_with_agents() {
        let mut state = agent_state(vec![("@1", vec![("%1", AgentState::Working), ("%2", AgentState::Waiting)])]);
        state.expand();
        state.move_cursor(1);
        assert_eq!(state.selected_action(), Some(Action::SwitchWindow("a".into(), 0)));
    }

    #[test]
    fn window_row_without_agents_still_switches_window() {
        let mut state = agent_state(vec![("@1", vec![])]);
        state.expand();
        state.move_cursor(1);
        assert_eq!(state.selected_action(), Some(Action::SwitchWindow("a".into(), 0)));
    }

    #[test]
    fn search_window_row_switches_window_even_with_agents() {
        let mut state = agent_state(vec![("@1", vec![("%1", AgentState::Working), ("%2", AgentState::Waiting)])]);
        state.enter_search();
        state.expand_session("a");
        state.search_move(1);
        assert_eq!(state.search_selected_action(), Some(Action::SwitchWindow("a".into(), 0)));
    }

    #[test]
    fn action_for_session_number_uses_stable_pinned_first_order() {
        let sessions = vec![s("a", 10, 1), s("b", 30, 2), s("c", 20, 3)];
        let cfg = Config {
            dormant: vec![], groups: vec![Group { name: "PINNED".into(), members: vec!["c".into()], color: String::new(), ..Default::default() }],
            ..Default::default()
        };
        let mut state = PickerState::build(sessions, &cfg); // order: c, a, b (a/b unranked by created asc)

        assert_eq!(state.action_for_session_number(1), Some(Action::SwitchSession("c".into())));
        assert_eq!(state.action_for_session_number(2), Some(Action::SwitchSession("a".into())));
        assert_eq!(state.action_for_session_number(3), Some(Action::SwitchSession("b".into())));
        assert_eq!(state.action_for_session_number(0), None);
        assert_eq!(state.action_for_session_number(4), None);

        // Numbers are stable even when a session is expanded (no renumbering).
        state.expand(); // expands "c" (cursor at top)
        assert_eq!(state.action_for_session_number(2), Some(Action::SwitchSession("a".into())));
        assert_eq!(state.action_for_session_number(3), Some(Action::SwitchSession("b".into())));
    }

    #[test]
    fn action_for_session_number_extends_past_nine() {
        let sessions: Vec<Session> = (1..=12).map(|i| s(&format!("s{i}"), 0, i as i64)).collect();
        let cfg = Config::default();
        let state = PickerState::build(sessions, &cfg);

        assert_eq!(state.action_for_session_number(10), Some(Action::SwitchSession("s10".into())));
        assert_eq!(state.action_for_session_number(11), Some(Action::SwitchSession("s11".into())));
        assert_eq!(state.action_for_session_number(12), Some(Action::SwitchSession("s12".into())));
        assert_eq!(state.action_for_session_number(13), None);
    }

    #[test]
    fn dormant_sessions_can_be_skipped_by_jump_numbering() {
        let sessions = vec![s("alpha", 10, 1), s("beta", 20, 2), s("gamma", 30, 3)];
        let cfg = Config {
            dormant: vec!["beta".into()],
            number_dormant_sessions: false,
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);

        assert_eq!(state.action_for_session_number(1), Some(Action::SwitchSession("alpha".into())));
        assert_eq!(state.action_for_session_number(2), Some(Action::SwitchSession("gamma".into())));
        assert_eq!(state.action_for_session_number(3), None);
    }

    #[test]
    fn hidden_dormant_sessions_are_never_jump_numbered() {
        let sessions = vec![s("alpha", 10, 1), s("beta", 20, 2), s("gamma", 30, 3)];
        let cfg = Config {
            dormant: vec!["beta".into()],
            focus_mode: true,
            number_dormant_sessions: true,
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);

        assert_eq!(state.action_for_session_number(1), Some(Action::SwitchSession("alpha".into())));
        assert_eq!(state.action_for_session_number(2), Some(Action::SwitchSession("gamma".into())));
        assert_eq!(state.action_for_session_number(3), None);
    }

    #[test]
    fn ordered_manual_empty_list_is_created_ascending() {
        // No manual placements yet: ungrouped read oldest -> newest (created asc),
        // so a freshly created session naturally lands at the bottom.
        let sessions = vec![s("a", 99, 3), s("b", 99, 1), s("c", 99, 2)];
        let cfg = Config { groups: vec![], ..Default::default() };
        let state = PickerState::build(sessions, &cfg);
        let names: Vec<&str> = state.ordered().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["b", "c", "a"]); // created 1, 2, 3
    }

    #[test]
    fn ordered_manual_lists_then_remaining_excluding_pinned() {
        let sessions = vec![s("a", 1, 10), s("b", 1, 20), s("c", 1, 30), s("d", 1, 40)];
        // d is in a PINNED group (and also wrongly listed in inbox to prove it is
        // filtered out of the inbox tail); c then a are the inbox placements;
        // b is unlisted and falls in after, by created asc.
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "PINNED".into(), members: vec!["d".into()], ..Default::default() },
                Group { name: "INBOX".into(), members: vec!["d".into(), "c".into(), "a".into()], inbox: true, ..Default::default() }
            ],
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);
        let names: Vec<&str> = state.ordered().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["d", "c", "a", "b"]);
    }

    #[test]
    fn ordered_manual_new_session_sinks_to_bottom() {
        // "x" is the newest (highest created) and unlisted -> appears last.
        let sessions = vec![s("old", 1, 1), s("mid", 1, 2), s("x", 1, 99)];
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "INBOX".into(), members: vec!["mid".into(), "old".into()], inbox: true, ..Default::default() }
            ],
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);
        let names: Vec<&str> = state.ordered().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["mid", "old", "x"]);
    }

    #[test]
    fn build_always_starts_in_picker_mode() {
        let state = PickerState::build(vec![s("alpha", 1, 1)], &Config::default());
        assert_eq!(state.mode, Mode::Picker);
    }

    #[test]
    fn toggle_all_expands_then_collapses_keeping_focus() {
        let sessions = vec![s("a", 30, 1), s("b", 20, 2)];
        let cfg = Config { groups: vec![], ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg);

        assert_eq!(state.visible_rows().len(), 2); // both collapsed

        state.toggle_all(); // expand all -> 2 sessions + 2 windows
        assert!(state.is_expanded("a"));
        assert!(state.is_expanded("b"));
        assert_eq!(state.visible_rows().len(), 4);
        assert_eq!(state.cursor_session_name().as_deref(), Some("a"));

        state.toggle_all(); // collapse all
        assert!(!state.is_expanded("a"));
        assert!(!state.is_expanded("b"));
        assert_eq!(state.visible_rows().len(), 2);
    }

    #[test]
    fn build_seeds_expanded_from_config_only_when_remembering() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2)];

        let cfg_off = Config {
            remember_expanded_sessions: false,
            expanded: vec!["a".to_string()],
            ..Default::default()
        };
        let state_off = PickerState::build(sessions.clone(), &cfg_off);
        assert!(!state_off.is_expanded("a"), "off: config's expanded list is ignored");

        let cfg_on = Config {
            remember_expanded_sessions: true,
            expanded: vec!["a".to_string()],
            ..Default::default()
        };
        let state_on = PickerState::build(sessions, &cfg_on);
        assert!(state_on.is_expanded("a"), "on: config's expanded list is restored");
        assert!(!state_on.is_expanded("b"));
    }

    #[test]
    fn expand_and_collapse_only_mark_dirty_when_remembering() {
        let sessions = vec![s("a", 1, 1)];
        let cfg = Config::default(); // remember_expanded_sessions: false
        let mut state = PickerState::build(sessions, &cfg);
        state.expand();
        assert!(state.is_expanded("a"));
        assert!(!state.dirty, "off: expand does not persist");
        state.collapse();
        assert!(!state.dirty, "off: collapse does not persist");

        state.remember_expanded_sessions = true;
        state.expand();
        assert!(state.dirty, "on: expand persists");
        state.dirty = false;
        state.collapse();
        assert!(state.dirty, "on: collapse persists");
    }

    #[test]
    fn toggle_all_only_marks_dirty_when_remembering() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2)];
        let cfg = Config::default();
        let mut state = PickerState::build(sessions, &cfg);
        state.toggle_all();
        assert!(!state.dirty, "off: toggle_all does not persist");

        state.dirty = false;
        state.remember_expanded_sessions = true;
        state.toggle_all();
        assert!(state.dirty, "on: toggle_all persists");
    }

    #[test]
    fn expanded_list_is_sorted_snapshot() {
        let sessions = vec![s("charlie", 1, 1), s("alpha", 1, 2), s("bravo", 1, 3)];
        let cfg = Config { groups: vec![], remember_expanded_sessions: true, ..Default::default() };
        let mut state = PickerState::build(sessions, &cfg);
        state.focus_session("charlie");
        state.expand();
        state.focus_session("alpha");
        state.expand();
        assert_eq!(state.expanded_list(), vec!["alpha".to_string(), "charlie".to_string()]);
    }

    #[test]
    fn residual_count_excludes_grouped() {
        let st = grouped_state(); // a,b grouped; c residual
        let inbox = st.inbox_index().unwrap();
        assert_eq!(st.all.iter().filter(|s| st.group_index_of(&s.name) == Some(inbox)).count(), 1);
    }

    #[test]
    fn build_seeds_fields_from_config() {
        let sessions = vec![s("a", 30, 1)];
        let cfg = Config {
            number_dormant_sessions: false,
            new_group_color_policy: ColorPolicy::Static,
            static_color: "red".to_string(),
            active_palette: vec!["red".to_string(), "white".to_string()],
            shortcut_color: "lightyellow".to_string(),
            always_show_shortcuts: false,
            ..Default::default()
        };
        let state = PickerState::build(sessions, &cfg);
        assert!(!state.number_dormant_sessions);
        assert_eq!(state.new_group_color_policy, ColorPolicy::Static);
        assert_eq!(state.static_color, "red");
        assert_eq!(state.active_palette, vec!["red".to_string(), "white".to_string()]);
        assert_eq!(state.shortcut_color, "lightyellow");
        assert!(!state.always_show_shortcuts);
    }

    #[test]
    fn shortcuts_visible_is_always_true_by_default() {
        let st = PickerState::build(vec![s("a", 1, 1)], &Config::default());
        assert!(st.shortcuts_visible(), "default always_show_shortcuts is true");
    }

    #[test]
    fn shortcuts_visible_follows_always_show_shortcuts_directly() {
        let cfg = Config { always_show_shortcuts: false, ..Default::default() };
        let st = PickerState::build(vec![s("a", 1, 1)], &cfg);
        assert!(!st.shortcuts_visible(), "false means the footer legend never renders");
    }

    #[test]
    fn open_and_close_help_toggle_visibility_without_dirtying() {
        let mut st = PickerState::build(vec![s("a", 1, 1)], &Config::default());
        assert!(!st.help_visible());
        st.open_help();
        assert!(st.help_visible());
        assert!(!st.dirty, "the help overlay is transient UI state, not a persisted preference");
        st.close_help();
        assert!(!st.help_visible());
    }

    #[test]
    fn build_normalizes_a_stored_inbox_position_back_to_the_trailing_slot() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2), s("new", 1, 3)];
        // A config saved before issue #111 pinned the inbox down (or a
        // hand-edited TOML) might store the inbox anywhere; `build` must
        // normalize it back to the trailing slot via `ensure_inbox_last`.
        let cfg = Config {
            groups: vec![
                Group { name: "INBOX".into(), members: vec!["b".into()], inbox: true, ..Default::default() },
                Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() },
            ],
            ..Default::default()
        };
        let st = PickerState::build(sessions, &cfg);
        assert_eq!(st.groups.last().map(|g| g.name.as_str()), Some("INBOX"));
        assert_eq!(st.groups.first().map(|g| g.name.as_str()), Some("WORK"));
        let names: Vec<&str> = st.ordered().iter().map(|s| s.name.as_str()).collect();
        // "new" is never explicitly listed anywhere, so it renders inside the
        // inbox's own (now always-trailing) block, right after "b".
        assert_eq!(names, vec!["a", "b", "new"]);
    }

    #[test]
    fn ordered_group_ids_are_never_none() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2)];
        let cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() }],
            ..Default::default()
        };
        let st = PickerState::build(sessions, &cfg);
        let ids = st.ordered_group_ids();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], 0); // "a" in WORK
        assert_eq!(ids[1], st.inbox_index().unwrap()); // "b" falls back to inbox
    }

    #[test]
    fn ordered_group_ids_track_sections() {
        let st = state_with_two_groups(); // G1=[a,b], G2=[c], residual d,e (falls back to inbox)
        let inbox = st.inbox_index().unwrap();
        assert_eq!(
            st.ordered_group_ids(),
            vec![0, 0, 1, inbox, inbox]
        );
    }

    #[test]
    fn apply_to_config_persists_settings_preferences() {
        let dir = std::env::temp_dir().join(format!("rolomux-state-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut cfg = Config::default();
        let mut session = s("a", 1, 1);
        session.windows = vec![
            Window { id: "@1".into(), index: 0, name: "e".into(), active: true },
            Window { id: "@2".into(), index: 1, name: "l".into(), active: false },
        ];
        let mut st = PickerState::build(vec![session], &cfg);
        st.expand();
        st.move_cursor(2); // land on window index 1
        st.toggle_dormant();
        st.border_color = "yellow".to_string();
        st.number_dormant_sessions = false;
        st.focus_mode = true;
        st.new_group_color_policy = ColorPolicy::Static;
        st.static_color = "white".to_string();
        st.active_palette = vec!["red".to_string(), "white".to_string()];
        st.remember_expanded_sessions = true;
        st.clear_dormant_on_attach = true;
        st.session_metric = SessionMetric::Age;
        st.shortcut_color = "lightcyan".to_string();
        st.always_show_shortcuts = false;
        st.caret_style = CaretStyle::Underline;
        st.caret_blink = true;
        st.agents_oldest_first = true;
        st.agents_layout = AgentLayout::Flat;

        st.apply_to_config(&mut cfg);
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);

        assert!(reloaded.agents_oldest_first && reloaded.agents_layout == AgentLayout::Flat);
        assert_eq!(reloaded.border_color, "yellow");
        assert!(!reloaded.number_dormant_sessions);
        assert!(reloaded.focus_mode);
        assert_eq!(reloaded.new_group_color_policy, ColorPolicy::Static);
        assert_eq!(reloaded.static_color, "white");
        assert_eq!(reloaded.active_palette, vec!["red".to_string(), "white".to_string()]);
        assert!(reloaded.remember_expanded_sessions);
        assert!(reloaded.clear_dormant_on_attach);
        assert_eq!(reloaded.session_metric, SessionMetric::Age);
        assert_eq!(reloaded.shortcut_color, "lightcyan");
        assert!(!reloaded.always_show_shortcuts);
        assert_eq!(reloaded.caret_style, CaretStyle::Underline);
        assert!(reloaded.caret_blink);
        assert_eq!(
            reloaded.dormant_windows,
            vec![crate::store::DormantWindow { session: "a".to_string(), index: 1, id: "@2".to_string() }],
            "the window's real live id is captured at save time, not left empty"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn build_with_expanded_seeds_expand_set_regardless_of_remember_setting() {
        let sessions = vec![s("alpha", 1, 1), s("beta", 1, 2)];
        let cfg = Config { remember_expanded_sessions: false, ..Default::default() };
        let st = PickerState::build_with_expanded(sessions, &cfg, vec!["alpha".to_string()]);
        assert!(st.is_expanded("alpha"));
        assert!(!st.is_expanded("beta"));
    }

    #[test]
    fn build_with_expanded_ignores_config_expanded_field() {
        let sessions = vec![s("alpha", 1, 1)];
        let cfg = Config {
            remember_expanded_sessions: true,
            expanded: vec!["alpha".to_string()],
            ..Default::default()
        };
        // Even though config.expanded lists "alpha", the explicit (empty) override wins.
        let st = PickerState::build_with_expanded(sessions, &cfg, vec![]);
        assert!(!st.is_expanded("alpha"));
    }

    #[test]
    fn build_with_expanded_does_not_reapply_border_color_policy() {
        let mut config = Config { border_color_policy: ColorPolicy::Rotate, ..Default::default() };
        config.border_color = "green".to_string();
        let sessions = vec![s("a", 1, 1)];
        let state = PickerState::build(sessions.clone(), &config);
        assert_ne!(state.border_color, "green", "build() should have applied Rotate once");

        let rebuilt = PickerState::build_with_expanded(sessions, &config, vec![]);
        assert_eq!(
            rebuilt.border_color, config.border_color,
            "build_with_expanded must not re-apply the policy on top of the original config value"
        );
    }
}
