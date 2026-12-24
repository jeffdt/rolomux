use crate::model::{
    CaretStyle, ColorPolicy, Group, HEADER_COLORS, Session,
    SessionMetric, ensure_inbox_last, ensure_single_inbox, WorkingAnimation,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

// Bump whenever the on-disk schema changes in a way that isn't already
// tolerated by serde defaults (i.e. a rename or a semantic change, not a
// plain new-field addition). Add the migration step in `Config::migrate`
// and a matching test. See AGENTS.md "Configuration".
//
// v1 -> v2: dropped `sort` (issue #15, sort-mode cycling removed). No
// transform needed: the field is simply no longer read or written, and no
// existing data (`groups`, `manual_order`) is affected.
//
// v2 -> v3: the residual `manual_order` list is folded into `groups` as a
// real, flagged `inbox` group (issue #23). `manual_order` becomes
// migration-input-only, exactly as `pinned` was for v0 -> v1.
//
// v3 -> v4: `hide_dormant` renamed to `focus_mode` (issue #100), same
// boolean, no semantic change. `hide_dormant` becomes migration-input-only.
//
// v4 -> v5: `new_group_position` setting retired (unified group altitude
// design supersedes it -- group creation no longer has a configurable
// insertion point). No data transform: the key is simply no longer read or
// written, and dropped on next save like any other stale key.
//
// v5 -> v6: the `agents_flat` bool becomes the three-way `agents_layout`
// (`true` maps to `flat`, anything else to the default `states`).
// `agents_flat` becomes migration-input-only.
//
// v6 -> v7: `default_mode` and `border_active_palette` retired (the launch
// flags choose the start screen; border and group colors share
// `active_palette`), dropped on next save. `start_focus_mode` retired too
// and ignored: the saved `focus_mode` alone decides the opening state.
pub const CONFIG_VERSION: u32 = 7;

/// A single window-level dormant entry: `session`/`index` locate it the
/// same way `SwitchWindow`/`focus_window` address any window, and `id`
/// (tmux `#{window_id}`) is what `reconcile` uses to recover the entry
/// across an index reuse (closing a window frees its index; the next
/// created window can reuse it) or a `move-window` to a different
/// session. `#[serde(default)]` on `id` so a hand-edited entry missing it
/// loads cleanly (and self-heals: reconcile treats an empty id as "not
/// found live" and drops the entry next launch).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DormantWindow {
    pub session: String,
    pub index: u32,
    #[serde(default)]
    pub id: String,
}

/// A single pane-level dormant entry: `session`/`window`/`pane` locate it by
/// index, and `id` (tmux `#{pane_id}`) lets `reconcile` recover it after
/// indexes shift. `#[serde(default)]` on `id` so a hand-edited entry missing
/// it loads cleanly. `since` is the agent's own `since` when it was parked;
/// the park ends once the agent reports a different one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DormantPane {
    pub session: String,
    pub window: u32,
    pub pane: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub since: i64,
}

/// A pinned agent pane, located and recovered exactly like a `DormantPane`.
/// Entries keep their pin order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PinnedPane {
    pub session: String,
    pub window: u32,
    pub pane: u32,
    #[serde(default)]
    pub id: String,
}

/// How the agent view arranges its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentLayout {
    /// One section per agent state.
    #[default]
    States,
    /// Sections ordered by how urgently the agent needs attention.
    Attention,
    /// One list with no sections.
    Flat,
    /// One section per picker group, in the picker's group order.
    Groups,
}

impl AgentLayout {
    /// Parses a stored layout name, falling back to the default for anything unrecognized.
    pub fn from_config_str(s: &str) -> AgentLayout {
        match s {
            "attention" => AgentLayout::Attention,
            "flat" => AgentLayout::Flat,
            "groups" => AgentLayout::Groups,
            _ => AgentLayout::States,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub groups: Vec<Group>,
    pub dormant: Vec<String>,
    pub dormant_windows: Vec<DormantWindow>,
    pub dormant_panes: Vec<DormantPane>,
    /// Agent panes pinned to the top of the agent view, in pin order.
    pub pinned_panes: Vec<PinnedPane>,
    /// tmux server start time the pane ids in `dormant_panes` and `pinned_panes` belong to.
    pub server_start: i64,
    pub focus_mode: bool,
    /// Agent view lists the longest-waiting agent first instead of the newest.
    pub agents_oldest_first: bool,
    /// How the agent view arranges its rows.
    pub agents_layout: AgentLayout,
    /// Agent view leaves out agents that are working.
    pub agents_hide_working: bool,
    pub number_dormant_sessions: bool,
    /// Jump keys run 0-9 (then Option+0-9) instead of 1-9,0.
    pub zero_based_jumps: bool,
    pub clear_dormant_on_attach: bool,
    pub search_window_names: bool,
    pub new_group_color_policy: ColorPolicy,
    pub static_color: String,
    pub active_palette: Vec<String>,
    pub border_color: String,
    pub border_color_policy: ColorPolicy,
    pub inbox_icon: String,
    pub background_badge: String,
    /// Whether the tree shows agent badges on session and window rows.
    pub agent_badges: bool,
    pub working_animation: &'static WorkingAnimation,
    /// Whether the agent view re-gathers agent state on its own while open.
    pub agent_auto_refresh: bool,
    /// Hours of inactivity after which blocked and done agents move to the STALE section; 0 disables it.
    pub stale_after_hours: u32,
    pub remember_expanded_sessions: bool,
    pub expanded: Vec<String>,
    pub session_metric: SessionMetric,
    pub shortcut_color: String,
    pub always_show_shortcuts: bool,
    pub caret_style: CaretStyle,
    pub caret_blink: bool,
    /// Last-known tmux `session_id` (e.g. `"$3"`) for every name currently
    /// tracked in a group's `members`, in `dormant`, or in `expanded`. Used
    /// by `reconcile` to recover tracking across a plain tmux rename
    /// (issue #38) — untracked sessions are never recorded here, since
    /// there's nothing to recover for them.
    pub session_ids: HashMap<String, String>,
}

/// The active palette a fresh `Config` starts with, and the fallback when a
/// loaded config has no (or an empty) `active_palette`.
fn default_active_palette() -> Vec<String> {
    HEADER_COLORS.iter().map(|s| s.to_string()).collect()
}

impl Default for Config {
    fn default() -> Config {
        Config {
            groups: Vec::new(),
            dormant: Vec::new(),
            dormant_windows: Vec::new(),
            dormant_panes: Vec::new(),
            pinned_panes: Vec::new(),
            server_start: 0,
            focus_mode: false,
            agents_oldest_first: false,
            agents_layout: AgentLayout::default(),
            agents_hide_working: false,
            number_dormant_sessions: true,
            zero_based_jumps: false,
            clear_dormant_on_attach: false,
            search_window_names: false,
            new_group_color_policy: ColorPolicy::default(),
            static_color: "cyan".to_string(),
            active_palette: default_active_palette(),
            border_color: "green".to_string(),
            border_color_policy: ColorPolicy::Static,
            inbox_icon: "⊛".to_string(),
            background_badge: "↻".to_string(),
            agent_badges: true,
            working_animation: WorkingAnimation::from_config_str("twinkle"),
            agent_auto_refresh: true,
            stale_after_hours: 0,
            remember_expanded_sessions: false,
            expanded: Vec::new(),
            session_metric: SessionMetric::default(),
            shortcut_color: "gray".to_string(),
            always_show_shortcuts: true,
            caret_style: CaretStyle::default(),
            caret_blink: false,
            session_ids: HashMap::new(),
        }
    }
}

#[derive(serde::Deserialize)]
struct RawGroup {
    name: String,
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    color: String,
    #[serde(default)]
    inbox: bool,
}

#[derive(Deserialize, Default)]
struct RawSettings {
    #[serde(default)]
    number_dormant_sessions: Option<bool>,
    #[serde(default)]
    zero_based_jumps: Option<bool>,
    #[serde(default)]
    clear_dormant_on_attach: Option<bool>,
    #[serde(default)]
    search_window_names: Option<bool>,
    #[serde(default)]
    new_group_color_policy: Option<String>,
    #[serde(default)]
    static_color: Option<String>,
    #[serde(default)]
    active_palette: Option<Vec<String>>,
    #[serde(default)]
    border_color: Option<String>,
    #[serde(default)]
    border_color_policy: Option<String>,
    #[serde(default)]
    inbox_icon: Option<String>,
    #[serde(default)]
    background_badge: Option<String>,
    agent_badges: Option<bool>,
    #[serde(default)]
    working_animation: Option<String>,
    #[serde(default)]
    agent_auto_refresh: Option<bool>,
    #[serde(default)]
    stale_after_hours: Option<u32>,
    #[serde(default)]
    remember_expanded_sessions: Option<bool>,
    #[serde(default)]
    session_metric: Option<String>,
    #[serde(default)]
    shortcut_color: Option<String>,
    #[serde(default)]
    always_show_shortcuts: Option<bool>,
    #[serde(default)]
    caret_style: Option<String>,
    #[serde(default)]
    caret_blink: Option<bool>,
}

#[derive(serde::Serialize)]
struct OutSettings {
    number_dormant_sessions: bool,
    zero_based_jumps: bool,
    clear_dormant_on_attach: bool,
    search_window_names: bool,
    new_group_color_policy: String,
    static_color: String,
    active_palette: Vec<String>,
    border_color: String,
    border_color_policy: String,
    inbox_icon: String,
    background_badge: String,
    agent_badges: bool,
    working_animation: String,
    agent_auto_refresh: bool,
    stale_after_hours: u32,
    remember_expanded_sessions: bool,
    session_metric: String,
    shortcut_color: String,
    always_show_shortcuts: bool,
    caret_style: String,
    caret_blink: bool,
}

#[derive(Deserialize, Default)]
struct RawConfig {
    // Absent on any file written before config_version existed; defaults to
    // 0, which is treated as "pre-versioning legacy schema".
    #[serde(default)]
    config_version: u32,
    #[serde(default)]
    pinned: Vec<String>, // migration input only, superseded by `groups` at version 1
    #[serde(default)]
    groups: Vec<RawGroup>,
    #[serde(default)]
    manual_order: Vec<String>, // migration input only, superseded by an `inbox`-flagged group at version 3
    // `sort` (v1 and earlier) is intentionally not modeled here: serde
    // ignores unknown fields by default, so a v1 file with `sort = "..."`
    // still loads cleanly, and the value is dropped on next save.
    #[serde(default)]
    dormant: Vec<String>,
    #[serde(default)]
    dormant_windows: Vec<DormantWindow>,
    #[serde(default)]
    dormant_panes: Vec<DormantPane>,
    #[serde(default)]
    pinned_panes: Vec<PinnedPane>,
    #[serde(default)]
    server_start: i64,
    // migration input only, superseded by `focus_mode` at version 4
    #[serde(default)]
    hide_dormant: bool,
    #[serde(default)]
    focus_mode: bool,
    #[serde(default)]
    agents_oldest_first: bool,
    // migration input only, superseded by `agents_layout` at version 6
    #[serde(default)]
    agents_flat: bool,
    #[serde(default)]
    agents_layout: Option<String>,
    #[serde(default)]
    agents_hide_working: bool,
    #[serde(default)]
    settings: RawSettings,
    #[serde(default)]
    expanded: Vec<String>,
    #[serde(default)]
    session_ids: HashMap<String, String>,
}

#[derive(serde::Serialize)]
struct OutGroup {
    name: String,
    members: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    color: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    inbox: bool,
}

#[derive(serde::Serialize)]
struct OutConfig {
    config_version: u32,
    groups: Vec<OutGroup>,
    dormant: Vec<String>,
    dormant_windows: Vec<DormantWindow>,
    dormant_panes: Vec<DormantPane>,
    pinned_panes: Vec<PinnedPane>,
    server_start: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    focus_mode: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    agents_oldest_first: bool,
    agents_layout: AgentLayout,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    agents_hide_working: bool,
    settings: OutSettings,
    expanded: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    session_ids: BTreeMap<String, String>,
}

impl Config {
    pub fn load_from(path: &Path) -> Config {
        let raw: RawConfig = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        Config::migrate(raw)
    }

    // Applies every migration step the loaded file hasn't already been
    // through, gated on `raw.config_version`. Each step should be additive
    // and idempotent-safe within its own version guard so re-running
    // `load_from` on an already-migrated file is a no-op.
    fn migrate(raw: RawConfig) -> Config {
        let mut groups = if raw.config_version < 1 && raw.groups.is_empty() && !raw.pinned.is_empty()
        {
            // v0 -> v1: single legacy `pinned` list becomes one PINNED group.
            vec![Group { name: "PINNED".into(), members: raw.pinned, ..Default::default() }]
        } else {
            raw.groups
                .into_iter()
                .map(|g| Group { name: g.name, members: g.members, color: g.color, inbox: g.inbox })
                .collect()
        };
        if raw.config_version < 3 && !groups.iter().any(|g| g.inbox) {
            // v2 -> v3: manual_order becomes a real, flagged inbox group.
            groups.push(Group {
                name: "INBOX".into(),
                members: raw.manual_order,
                color: "cyan".into(),
                inbox: true,
            });
        }
        ensure_single_inbox(&mut groups);
        ensure_inbox_last(&mut groups);
        let new_group_color_policy = raw
            .settings
            .new_group_color_policy
            .as_deref()
            .map(ColorPolicy::from_config_str)
            .unwrap_or_default();
        let static_color = raw.settings.static_color.unwrap_or_else(|| "cyan".to_string());
        let border_color = raw.settings.border_color.unwrap_or_else(|| "green".to_string());
        let border_color_policy = raw
            .settings
            .border_color_policy
            .as_deref()
            .map(ColorPolicy::from_config_str)
            .unwrap_or(ColorPolicy::Static);
        let inbox_icon = raw.settings.inbox_icon.unwrap_or_else(|| "⊛".to_string());
        let background_badge = raw.settings.background_badge.unwrap_or_else(|| "↻".to_string());
        let agent_badges = raw.settings.agent_badges.unwrap_or(true);
        let working_animation = WorkingAnimation::from_config_str(raw.settings.working_animation.as_deref().unwrap_or_default());
        let active_palette = raw
            .settings
            .active_palette
            .filter(|p| !p.is_empty())
            .unwrap_or_else(default_active_palette);
        let session_metric = raw
            .settings
            .session_metric
            .as_deref()
            .map(SessionMetric::from_config_str)
            .unwrap_or_default();
        let shortcut_color = raw.settings.shortcut_color.unwrap_or_else(|| "gray".to_string());
        let always_show_shortcuts = raw.settings.always_show_shortcuts.unwrap_or(true);
        let caret_style = raw
            .settings
            .caret_style
            .as_deref()
            .map(CaretStyle::from_config_str)
            .unwrap_or_default();
        let caret_blink = raw.settings.caret_blink.unwrap_or(false);
        let focus_mode = if raw.config_version < 4 { raw.hide_dormant } else { raw.focus_mode };
        let agents_layout = if raw.config_version < 6 {
            if raw.agents_flat { AgentLayout::Flat } else { AgentLayout::States }
        } else {
            raw.agents_layout.as_deref().map(AgentLayout::from_config_str).unwrap_or_default()
        };
        Config {
            groups,
            dormant: raw.dormant,
            dormant_windows: raw.dormant_windows,
            dormant_panes: raw.dormant_panes,
            pinned_panes: raw.pinned_panes,
            server_start: raw.server_start,
            focus_mode,
            agents_oldest_first: raw.agents_oldest_first,
            agents_layout,
            agents_hide_working: raw.agents_hide_working,
            number_dormant_sessions: raw.settings.number_dormant_sessions.unwrap_or(true),
            zero_based_jumps: raw.settings.zero_based_jumps.unwrap_or(false),
            clear_dormant_on_attach: raw.settings.clear_dormant_on_attach.unwrap_or(false),
            search_window_names: raw.settings.search_window_names.unwrap_or(false),
            new_group_color_policy,
            static_color,
            active_palette,
            border_color,
            border_color_policy,
            inbox_icon,
            background_badge,
            agent_badges,
            working_animation,
            agent_auto_refresh: raw.settings.agent_auto_refresh.unwrap_or(true),
            stale_after_hours: raw.settings.stale_after_hours.unwrap_or(0),
            remember_expanded_sessions: raw.settings.remember_expanded_sessions.unwrap_or(false),
            expanded: raw.expanded,
            session_metric,
            shortcut_color,
            always_show_shortcuts,
            caret_style,
            caret_blink,
            session_ids: raw.session_ids,
        }
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut dormant = self.dormant.clone();
        dormant.sort();
        let mut dormant_windows = self.dormant_windows.clone();
        dormant_windows.sort_by(|a, b| a.session.cmp(&b.session).then(a.index.cmp(&b.index)));
        let mut dormant_panes = self.dormant_panes.clone();
        dormant_panes.sort_by(|a, b| {
            (&a.session, a.window, a.pane).cmp(&(&b.session, b.window, b.pane))
        });
        let mut expanded = self.expanded.clone();
        expanded.sort();
        let session_ids: BTreeMap<String, String> = self.session_ids.clone().into_iter().collect();
        let out = OutConfig {
            config_version: CONFIG_VERSION,
            groups: self
                .groups
                .iter()
                .filter(|g| !g.name.is_empty())
                .map(|g| OutGroup {
                    name: g.name.clone(),
                    members: g.members.clone(),
                    color: g.color.clone(),
                    inbox: g.inbox,
                })
                .collect(),
            dormant,
            dormant_windows,
            dormant_panes,
            pinned_panes: self.pinned_panes.clone(),
            server_start: self.server_start,
            focus_mode: self.focus_mode,
            agents_oldest_first: self.agents_oldest_first,
            agents_layout: self.agents_layout,
            agents_hide_working: self.agents_hide_working,
            settings: OutSettings {
                number_dormant_sessions: self.number_dormant_sessions,
                zero_based_jumps: self.zero_based_jumps,
                clear_dormant_on_attach: self.clear_dormant_on_attach,
                search_window_names: self.search_window_names,
                new_group_color_policy: self.new_group_color_policy.as_config_str().to_string(),
                static_color: self.static_color.clone(),
                active_palette: self.active_palette.clone(),
                border_color: self.border_color.clone(),
                border_color_policy: self.border_color_policy.as_config_str().to_string(),
                inbox_icon: self.inbox_icon.clone(),
                background_badge: self.background_badge.clone(),
                agent_badges: self.agent_badges,
                working_animation: self.working_animation.name.to_lowercase(),
                agent_auto_refresh: self.agent_auto_refresh,
                stale_after_hours: self.stale_after_hours,
                remember_expanded_sessions: self.remember_expanded_sessions,
                session_metric: self.session_metric.as_config_str().to_string(),
                shortcut_color: self.shortcut_color.clone(),
                always_show_shortcuts: self.always_show_shortcuts,
                caret_style: self.caret_style.as_config_str().to_string(),
                caret_blink: self.caret_blink,
            },
            expanded,
            session_ids,
        };
        let body = toml::to_string(&out).map_err(io::Error::other)?;
        std::fs::write(path, body)
    }

    fn tracked_names(&self) -> HashSet<String> {
        let mut names: HashSet<String> = HashSet::new();
        for g in &self.groups {
            names.extend(g.members.iter().cloned());
        }
        names.extend(self.dormant.iter().cloned());
        names.extend(self.expanded.iter().cloned());
        names
    }

    /// Drops dead tracking and carries live tracking across renames and tmux
    /// restarts. Window and pane ids only survive within one tmux server, so
    /// when `server_start` differs from the recorded one (a restart restores
    /// locations but assigns new ids) entries are matched by location instead.
    pub fn reconcile(
        &mut self,
        live: &[(String, String)],
        live_windows: &[(String, u32, String)],
        live_panes: &[(String, u32, u32, String)],
        server_start: i64,
    ) -> bool {
        let live_by_name: HashMap<&str, &str> =
            live.iter().map(|(n, i)| (n.as_str(), i.as_str())).collect();
        let live_by_id: HashMap<&str, &str> =
            live.iter().map(|(n, i)| (i.as_str(), n.as_str())).collect();

        // A tracked name that's gone dark: if its last-known id now belongs to
        // a different live name, that's a plain-tmux rename, not a dead
        // session -- carry the tracking forward under the new name.
        // Session ids are reissued after a restart, so a saved id matching a
        // different live name is only a rename within the same server. An
        // unknown saved start (0) keeps the pre-upgrade rename behavior.
        let same_server = self.server_start != 0 && self.server_start == server_start;
        let mut renames: HashMap<String, String> = HashMap::new();
        for name in self.tracked_names() {
            if !(same_server || self.server_start == 0) || live_by_name.contains_key(name.as_str()) {
                continue;
            }
            if let Some(id) = self.session_ids.get(&name) {
                if let Some(&new_name) = live_by_id.get(id.as_str()) {
                    if new_name != name {
                        renames.insert(name, new_name.to_string());
                    }
                }
            }
        }

        let before: usize = self.groups.iter().map(|g| g.members.len()).sum::<usize>()
            + self.dormant.len()
            + self.expanded.len();

        for g in &mut self.groups {
            for m in &mut g.members {
                if let Some(new_name) = renames.get(m) {
                    *m = new_name.clone();
                }
            }
        }
        for name in &mut self.dormant {
            if let Some(new_name) = renames.get(name) {
                *name = new_name.clone();
            }
        }
        for name in &mut self.expanded {
            if let Some(new_name) = renames.get(name) {
                *name = new_name.clone();
            }
        }

        let is_live = |name: &String| live_by_name.contains_key(name.as_str());
        for g in &mut self.groups {
            g.members.retain(&is_live);
            dedup_preserving_order(&mut g.members);
        }
        self.dormant.retain(&is_live);
        dedup_preserving_order(&mut self.dormant);
        self.expanded.retain(&is_live);
        dedup_preserving_order(&mut self.expanded);

        let after: usize = self.groups.iter().map(|g| g.members.len()).sum::<usize>()
            + self.dormant.len()
            + self.expanded.len();

        let mut new_ids: HashMap<String, String> = HashMap::new();
        for name in self.tracked_names() {
            if let Some(&id) = live_by_name.get(name.as_str()) {
                new_ids.insert(name, id.to_string());
            }
        }
        let ids_changed = new_ids != self.session_ids;
        self.session_ids = new_ids;

        let windows_before = self.dormant_windows.clone();
        let panes_before = self.dormant_panes.clone();
        let pins_before = self.pinned_panes.clone();
        for w in &mut self.dormant_windows {
            if let Some(new_name) = renames.get(&w.session) {
                w.session = new_name.clone();
            }
        }
        for p in &mut self.dormant_panes {
            if let Some(new_name) = renames.get(&p.session) {
                p.session = new_name.clone();
            }
        }
        for p in &mut self.pinned_panes {
            if let Some(new_name) = renames.get(&p.session) {
                p.session = new_name.clone();
            }
        }

        let mut new_dormant_windows: Vec<DormantWindow> = Vec::new();
        for w in &self.dormant_windows {
            let at_spot = live_windows.iter().find(|(s, i, _)| s == &w.session && *i == w.index);
            let found = if same_server {
                match at_spot {
                    Some((_, _, id)) if id == &w.id => Some((&w.session, w.index, &w.id)),
                    _ => live_windows.iter().find(|(_, _, id)| id == &w.id).map(|(s, i, id)| (s, *i, id)),
                }
            } else {
                at_spot.map(|(s, i, id)| (s, *i, id))
            };
            if let Some((session, index, id)) = found {
                let entry = DormantWindow { session: session.clone(), index, id: id.clone() };
                if !new_dormant_windows.contains(&entry) {
                    new_dormant_windows.push(entry);
                }
            }
        }
        self.dormant_windows = new_dormant_windows;

        let mut new_dormant_panes: Vec<DormantPane> = Vec::new();
        for p in &self.dormant_panes {
            if let Some((session, window, pane, id)) = relocate_pane(live_panes, same_server, &p.session, p.window, p.pane, &p.id) {
                let entry = DormantPane { session, window, pane, id, since: p.since };
                if !new_dormant_panes.contains(&entry) {
                    new_dormant_panes.push(entry);
                }
            }
        }
        self.dormant_panes = new_dormant_panes;

        let mut new_pinned_panes: Vec<PinnedPane> = Vec::new();
        for p in &self.pinned_panes {
            if let Some((session, window, pane, id)) = relocate_pane(live_panes, same_server, &p.session, p.window, p.pane, &p.id) {
                let entry = PinnedPane { session, window, pane, id };
                if !new_pinned_panes.contains(&entry) {
                    new_pinned_panes.push(entry);
                }
            }
        }
        self.pinned_panes = new_pinned_panes;

        let server_start_changed = self.server_start != server_start;
        self.server_start = server_start;
        let dormant_changed = self.dormant_windows != windows_before || self.dormant_panes != panes_before
            || self.pinned_panes != pins_before;

        before != after || !renames.is_empty() || ids_changed || dormant_changed || server_start_changed
    }
}

/// Where a stored pane entry lives now: on the same server it follows its id
/// (falling back to nothing if the id is gone); across a restart ids are
/// reissued, so it stays only if some live pane occupies the same location.
fn relocate_pane(
    live_panes: &[(String, u32, u32, String)],
    same_server: bool,
    session: &str,
    window: u32,
    pane: u32,
    id: &str,
) -> Option<(String, u32, u32, String)> {
    let at_spot = live_panes.iter().find(|(s, w, pi, _)| s == session && *w == window && *pi == pane);
    let found = if same_server {
        match at_spot {
            Some((_, _, _, live_id)) if live_id == id => at_spot,
            _ => live_panes.iter().find(|(_, _, _, live_id)| live_id == id),
        }
    } else {
        at_spot
    };
    found.cloned()
}

impl Config {
    /// Marks a live session (`name`) or window (`name:window`, the window by
    /// index or name) dormant or awake. Session and window flags stay
    /// independent, exactly as the picker's `d` toggle treats them.
    pub fn set_dormant(&mut self, live: &[Session], target: &str, dormant: bool) -> Result<(), String> {
        let (session_name, window_spec) = match target.split_once(':') {
            Some((s, w)) => (s, Some(w)),
            None => (target, None),
        };
        let session = live
            .iter()
            .find(|s| s.name == session_name)
            .ok_or_else(|| format!("no session named '{session_name}'"))?;
        let Some(spec) = window_spec else {
            self.dormant.retain(|n| n != session_name);
            if dormant {
                self.dormant.push(session_name.to_string());
            }
            return Ok(());
        };
        let by_index = spec.parse::<u32>().ok().and_then(|i| session.windows.iter().find(|w| w.index == i));
        let window = match by_index {
            Some(w) => w,
            None => {
                let mut named = session.windows.iter().filter(|w| w.name == spec);
                match (named.next(), named.next()) {
                    (Some(w), None) => w,
                    (Some(_), Some(_)) => {
                        return Err(format!("more than one window named '{spec}' in '{session_name}'; use its index"))
                    }
                    (None, _) => return Err(format!("no window '{spec}' in session '{session_name}'")),
                }
            }
        };
        self.dormant_windows.retain(|w| !(w.session == session_name && w.index == window.index));
        if dormant {
            self.dormant_windows.push(DormantWindow {
                session: session_name.to_string(),
                index: window.index,
                id: window.id.clone(),
            });
        }
        Ok(())
    }
}

fn dedup_preserving_order(v: &mut Vec<String>) {
    let mut seen = HashSet::new();
    v.retain(|x| seen.insert(x.clone()));
}

pub fn config_path() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("rolomux").join("config.toml");
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".config").join("rolomux").join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_sessions() -> Vec<Session> {
        use crate::model::{test_support::{session_with_windows, win}, Window};
        let windows = [(0, "nvim", "@1"), (1, "zsh", "@2"), (2, "zsh", "@3")]
            .map(|(index, name, id)| Window { id: id.into(), ..win(index, name) });
        vec![session_with_windows("work", 0, windows.to_vec())]
    }

    #[test]
    fn set_dormant_marks_and_wakes_a_session_without_touching_its_windows() {
        let live = live_sessions();
        let mut cfg = Config::default();
        cfg.set_dormant(&live, "work:1", true).unwrap();
        cfg.set_dormant(&live, "work", true).unwrap();
        cfg.set_dormant(&live, "work", true).unwrap();
        assert_eq!(cfg.dormant, vec!["work".to_string()]);
        cfg.set_dormant(&live, "work", false).unwrap();
        assert!(cfg.dormant.is_empty());
        assert_eq!(cfg.dormant_windows.len(), 1);
    }

    #[test]
    fn set_dormant_resolves_a_window_by_index_or_unique_name() {
        let live = live_sessions();
        let mut cfg = Config::default();
        cfg.set_dormant(&live, "work:nvim", true).unwrap();
        cfg.set_dormant(&live, "work:2", true).unwrap();
        cfg.set_dormant(&live, "work:2", true).unwrap();
        assert_eq!(
            cfg.dormant_windows,
            vec![dw("work", 0, "@1"), dw("work", 2, "@3")]
        );
        cfg.set_dormant(&live, "work:0", false).unwrap();
        assert_eq!(cfg.dormant_windows.len(), 1);
        assert!(cfg.dormant.is_empty());
    }

    #[test]
    fn set_dormant_rejects_unknown_and_ambiguous_targets() {
        let live = live_sessions();
        let mut cfg = Config::default();
        assert!(cfg.set_dormant(&live, "nope", true).is_err());
        assert!(cfg.set_dormant(&live, "work:9", true).is_err());
        assert!(cfg.set_dormant(&live, "work:zsh", true).unwrap_err().contains("use its index"));
        assert!(cfg.dormant.is_empty() && cfg.dormant_windows.is_empty());
    }

    #[test]
    fn missing_file_yields_defaults() {
        let cfg = Config::load_from(Path::new("/nonexistent/rolomux/config.toml"));
        assert_eq!(cfg.groups.len(), 1);
        assert!(cfg.groups[0].inbox);
        assert!(cfg.dormant.is_empty());
        assert!(!cfg.focus_mode);
        assert!(cfg.number_dormant_sessions);
    }

    #[test]
    fn round_trips_dormant_sessions() {
        let dir = std::env::temp_dir().join(format!("rolomux-dormant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            groups: vec![],
            dormant: vec!["zebra".into(), "alpha".into()],
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        // Saved sorted for a stable diff, regardless of insertion order.
        assert_eq!(reloaded.dormant, vec!["alpha".to_string(), "zebra".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn session_ids_round_trips_through_toml() {
        let dir = std::env::temp_dir().join(format!("rolomux-sessionids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            session_ids: HashMap::from([("work".to_string(), "$3".to_string())]),
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.session_ids.get("work"), Some(&"$3".to_string()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_config_without_session_ids_defaults_to_empty_map() {
        let dir = std::env::temp_dir().join(format!("rolomux-nosessionids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 3\n").unwrap();
        let cfg = Config::load_from(&path);
        assert!(cfg.session_ids.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn empty_session_ids_are_omitted_from_saved_toml() {
        let dir = std::env::temp_dir().join(format!("rolomux-emptysessionids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config::default().save_to(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("session_ids"), "empty map should be skipped: {written}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_focus_mode_preference() {
        let dir = std::env::temp_dir().join(format!("rolomux-focus-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { focus_mode: true, ..Default::default() };
        cfg.save_to(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("focus_mode = true"));
        let reloaded = Config::load_from(&path);
        assert!(reloaded.focus_mode);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hide_dormant_migrates_to_focus_mode_preserving_value() {
        let dir = std::env::temp_dir().join(format!("rolomux-mig-v3-focus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 3\nhide_dormant = true\n").unwrap();
        let cfg = Config::load_from(&path);
        assert!(cfg.focus_mode, "legacy hide_dormant value carries into focus_mode");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn current_version_config_ignores_stray_legacy_hide_dormant_key() {
        let dir = std::env::temp_dir().join(format!("rolomux-nomig-focus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!("config_version = {CONFIG_VERSION}\nhide_dormant = true\nfocus_mode = false\n"),
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert!(!cfg.focus_mode, "current-version file reads focus_mode, not the stale legacy key");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn config_with_removed_attached_and_dot_color_keys_still_loads() {
        let dir = std::env::temp_dir().join(format!("rolomux-removed-dot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!("config_version = {CONFIG_VERSION}\n[settings]\ndot_color_mode = \"group\"\ndot_color = \"red\"\nattached_color = \"blue\"\nattached_color_mode = \"match\"\nborder_color = \"blue\"\n"),
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.border_color, "blue", "other settings survive the stale keys");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reconcile_drops_dead_dormant_entries() {
        let mut cfg = Config {
            groups: vec![],
            dormant: vec!["a".into(), "gone".into()],
            ..Default::default()
        };
        let changed = cfg.reconcile(&live_ids(&["a"]), &[], &[], 0);
        assert!(changed);
        assert_eq!(cfg.dormant, vec!["a".to_string()]);
    }

    #[test]
    fn load_then_save_round_trips_pins() {
        let dir = std::env::temp_dir().join(format!("rolomux-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "pinned = [\"pr-review\", \"my session\"]\n").unwrap();

        // Legacy pinned field migrates to a single PINNED group, plus a synthesized INBOX.
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "PINNED");
        assert_eq!(
            cfg.groups[0].members,
            vec!["pr-review".to_string(), "my session".to_string()]
        );
        assert!(cfg.groups[1].inbox);

        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let reloaded = Config::load_from(&out);
        assert_eq!(reloaded.groups, cfg.groups);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_manual_order() {
        let dir = std::env::temp_dir().join(format!("rolomux-manual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "pinned = []\nmanual_order = [\"a\", \"my session\"]\n").unwrap();

        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 1);
        assert!(cfg.groups[0].inbox);
        assert_eq!(cfg.groups[0].members, vec!["a".to_string(), "my session".to_string()]);

        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let reloaded = Config::load_from(&out);
        assert_eq!(reloaded.groups[0].members, cfg.groups[0].members);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reconcile_drops_dead_manual_order_entries() {
        let mut cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "INBOX".into(), members: vec!["a".into(), "gone".into(), "b".into()], inbox: true, ..Default::default() }
            ],
            ..Default::default()
        };
        let live = live_ids(&["a", "b"]);
        let changed = cfg.reconcile(&live, &[], &[], 0);
        assert!(changed);
        assert_eq!(cfg.groups[0].members, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn legacy_pinned_migrates_to_single_group() {
        let dir = std::env::temp_dir().join(format!("rolomux-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "pinned = [\"a\", \"b\"]\nsort = \"activity\"\n").unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "PINNED");
        assert_eq!(cfg.groups[0].members, vec!["a".to_string(), "b".to_string()]);
        assert!(cfg.groups[1].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_stamps_current_config_version() {
        let dir = std::env::temp_dir().join(format!("rolomux-ver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { groups: vec![], ..Default::default() };
        cfg.save_to(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains(&format!("config_version = {CONFIG_VERSION}")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v1_sort_field_is_dropped_on_load_and_resave() {
        let dir = std::env::temp_dir().join(format!("rolomux-sortdrop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 1\ngroups = [{ name = \"PINNED\", members = [\"a\"] }]\nsort = \"activity\"\n",
        )
        .unwrap();

        // Loads without error despite the stale `sort` key, plus synthesizes INBOX.
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "PINNED");
        assert!(cfg.groups[1].inbox);

        // Next save no longer writes `sort` at all.
        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let written = std::fs::read_to_string(&out).unwrap();
        assert!(!written.contains("sort"), "sort field should be dropped: {written}");
        assert!(written.contains(&format!("config_version = {CONFIG_VERSION}")));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migration_does_not_rerun_once_versioned() {
        // A file already stamped at the current version is never re-migrated,
        // even if it happens to still carry a stale `pinned` list (e.g. from
        // manual editing). Version gating, not field presence, decides.
        // However, ensure_single_inbox still runs and synthesizes INBOX if needed.
        let dir = std::env::temp_dir().join(format!("rolomux-nomig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!("config_version = {CONFIG_VERSION}\npinned = [\"a\"]\nsort = \"activity\"\n"),
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        // No PINNED group (v-current files ignore `pinned`), but INBOX is synthesized.
        assert_eq!(cfg.groups.len(), 1);
        assert!(cfg.groups[0].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v4_file_with_new_group_position_loads_and_drops_key_on_rewrite() {
        let dir = std::env::temp_dir().join(format!("rolomux-v4-newgrouppos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 4\n\n[settings]\nnew_group_position = \"top\"\n").unwrap();

        // Loads without error despite the retired key.
        let cfg = Config::load_from(&path);

        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let written = std::fs::read_to_string(&out).unwrap();
        assert!(!written.contains("new_group_position"), "retired key dropped on rewrite: {written}");
        assert!(written.contains(&format!("config_version = {CONFIG_VERSION}")));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v6_default_mode_key_loads_and_is_dropped_on_save() {
        let dir = std::env::temp_dir().join(format!("rolomux-v6-defaultmode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 6\n\n[settings]\ndefault_mode = \"search\"\n").unwrap();

        let cfg = Config::load_from(&path);
        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let written = std::fs::read_to_string(&out).unwrap();
        assert!(!written.contains("default_mode"));
        assert!(written.contains("config_version = 7"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v5_file_is_never_remigrated() {
        // Mirrors migration_does_not_rerun_once_versioned: a file already
        // stamped at the current version round-trips unchanged even if it
        // still carries the retired new_group_position key, e.g. from
        // manual editing.
        let dir = std::env::temp_dir().join(format!("rolomux-v5-noremigrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 5\n\n[settings]\nnew_group_position = \"top\"\nnumber_dormant_sessions = false\n",
        )
        .unwrap();

        let cfg = Config::load_from(&path);
        assert!(!cfg.number_dormant_sessions, "current-version file reads real settings normally");

        let out = dir.join("out.toml");
        cfg.save_to(&out).unwrap();
        let written = std::fs::read_to_string(&out).unwrap();
        assert!(!written.contains("new_group_position"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn config_version_ahead_of_current_loads_without_migration() {
        // A colleague on a newer rolomux writes a higher config_version than
        // this binary knows about; loading it must not panic or misfire an
        // old migration, just read the current-shape fields as-is, plus ensure_single_inbox.
        let dir = std::env::temp_dir().join(format!("rolomux-future-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 99\ngroups = [{ name = \"PINNED\", members = [\"a\"] }]\nsort = \"activity\"\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "PINNED");
        assert!(cfg.groups[1].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_named_groups() {
        let dir = std::env::temp_dir().join(format!("rolomux-grp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            dormant: vec![], groups: vec![
                Group { name: "CONFIG".into(), members: vec!["claude".into()], color: String::new(), ..Default::default() },
                Group { name: "TOOLS".into(), members: vec![], color: String::new(), ..Default::default() },
                Group { name: "INBOX".into(), members: vec![], inbox: true, ..Default::default() },
            ],
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.groups, cfg.groups);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reconcile_drops_dead_members_but_keeps_empty_group() {
        let mut cfg = Config {
            dormant: vec![], groups: vec![Group { name: "G".into(), members: vec!["a".into(), "gone".into()], color: String::new(), ..Default::default() }],
            ..Default::default()
        };
        let live = live_ids(&["a"]);
        assert!(cfg.reconcile(&live, &[], &[], 0));
        assert_eq!(cfg.groups[0].members, vec!["a".to_string()]);
        // Even if all members die, the group survives.
        assert!(cfg.reconcile(&[], &[], &[], 0));
        assert_eq!(cfg.groups.len(), 1);
        assert!(cfg.groups[0].members.is_empty());
    }

    #[test]
    fn default_config_seeds_settings_from_header_colors() {
        let cfg = Config::default();
        assert!(cfg.number_dormant_sessions);
        assert_eq!(cfg.new_group_color_policy, ColorPolicy::Rotate);
        assert_eq!(cfg.static_color, "cyan");
        assert_eq!(cfg.border_color, "green");
        assert_eq!(
            cfg.active_palette,
            HEADER_COLORS.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn legacy_config_without_settings_table_defaults_cleanly() {
        let dir = std::env::temp_dir().join(format!("rolomux-nosettings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A config_version=1 file from before [settings] existed.
        std::fs::write(&path, "config_version = 1\nsort = \"activity\"\n").unwrap();
        let cfg = Config::load_from(&path);
        assert!(cfg.number_dormant_sessions);
        assert_eq!(cfg.new_group_color_policy, ColorPolicy::Rotate);
        assert_eq!(cfg.static_color, "cyan");
        assert_eq!(cfg.border_color, "green");
        assert_eq!(
            cfg.active_palette,
            HEADER_COLORS.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migrates_v2_manual_order_into_a_flagged_inbox_group() {
        let dir = std::env::temp_dir().join(format!("rolomux-mig-v2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
config_version = 2
manual_order = ["scratch", "misc-session"]

[[groups]]
name = "WORK"
members = ["proj-a"]
color = "green"
"#,
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "WORK");
        assert!(!cfg.groups[0].inbox);
        assert_eq!(cfg.groups[1].name, "INBOX");
        assert!(cfg.groups[1].inbox);
        assert_eq!(cfg.groups[1].members, vec!["scratch".to_string(), "misc-session".to_string()]);
        assert_eq!(cfg.groups[1].color, "cyan");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v3_file_with_no_flagged_inbox_is_repaired_not_remigrated() {
        let dir = std::env::temp_dir().join(format!("rolomux-mig-v3-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
config_version = 3

[[groups]]
name = "WORK"
members = ["proj-a"]
"#,
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        // No re-migration from manual_order (there is none); the missing-inbox
        // repair still runs and appends a fresh one rather than promoting WORK.
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].name, "WORK");
        assert!(!cfg.groups[0].inbox);
        assert_eq!(cfg.groups[1].name, "INBOX");
        assert!(cfg.groups[1].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v3_file_with_two_flagged_inboxes_keeps_the_first() {
        let dir = std::env::temp_dir().join(format!("rolomux-mig-v3-dup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
config_version = 3

[[groups]]
name = "FIRST"
inbox = true

[[groups]]
name = "SECOND"
inbox = true
"#,
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        // "FIRST" keeps the inbox flag (ensure_single_inbox), then
        // ensure_inbox_last relocates it to the trailing slot.
        assert_eq!(cfg.groups[0].name, "SECOND");
        assert!(!cfg.groups[0].inbox);
        assert_eq!(cfg.groups[1].name, "FIRST");
        assert!(cfg.groups[1].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_then_load_round_trips_inbox_flag_and_omits_it_for_ordinary_groups() {
        let dir = std::env::temp_dir().join(format!("rolomux-inbox-roundtrip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            groups: vec![
                Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() },
                Group { name: "INBOX".into(), members: vec!["b".into()], inbox: true, ..Default::default() },
            ],
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(!body.contains("manual_order"), "manual_order should no longer be written");
        assert!(body.contains("inbox = true"));
        // Ordinary group's block has no `inbox` key at all.
        let work_block_end = body.find("[[groups]]").unwrap();
        let second_block = body[work_block_end + 10..].find("[[groups]]").map(|i| i + work_block_end + 10);
        let work_block = &body[work_block_end..second_block.unwrap_or(body.len())];
        assert!(!work_block.contains("inbox"));

        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.groups.len(), 2);
        assert!(!reloaded.groups[0].inbox);
        assert!(reloaded.groups[1].inbox);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn empty_active_palette_on_disk_falls_back_to_default() {
        // Guards the same invariant the settings-mode min-1 UI guard protects at
        // runtime: a hand-edited config can never load a zero-length palette.
        let dir = std::env::temp_dir().join(format!("rolomux-emptypal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 1\nsort = \"activity\"\n\n[settings]\nactive_palette = []\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(
            cfg.active_palette,
            HEADER_COLORS.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_settings_table() {
        let dir = std::env::temp_dir().join(format!("rolomux-settings-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            number_dormant_sessions: false,
            new_group_color_policy: ColorPolicy::Static,
            static_color: "magenta".to_string(),
            active_palette: vec!["magenta".to_string(), "white".to_string()],
            border_color: "yellow".to_string(),
            search_window_names: true,
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert!(reloaded.search_window_names);
        assert!(!reloaded.number_dormant_sessions);
        assert_eq!(reloaded.new_group_color_policy, ColorPolicy::Static);
        assert_eq!(reloaded.static_color, "magenta");
        assert_eq!(reloaded.border_color, "yellow");
        assert_eq!(reloaded.inbox_icon, "⊛");
        assert_eq!(
            reloaded.active_palette,
            vec!["magenta".to_string(), "white".to_string()]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_has_remember_expanded_sessions_off_and_empty_expanded() {
        let cfg = Config::default();
        assert!(!cfg.remember_expanded_sessions);
        assert!(cfg.expanded.is_empty());
    }

    #[test]
    fn round_trips_remember_expanded_sessions_and_expanded_list() {
        let dir = std::env::temp_dir().join(format!("rolomux-expanded-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            remember_expanded_sessions: true,
            expanded: vec!["zebra".into(), "alpha".into()],
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert!(reloaded.remember_expanded_sessions);
        // Saved sorted for a stable diff, regardless of insertion order.
        assert_eq!(reloaded.expanded, vec!["alpha".to_string(), "zebra".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reconcile_drops_dead_expanded_entries() {
        let mut cfg = Config {
            groups: vec![],
            expanded: vec!["a".into(), "gone".into()],
            ..Default::default()
        };
        let changed = cfg.reconcile(&live_ids(&["a"]), &[], &[], 0);
        assert!(changed);
        assert_eq!(cfg.expanded, vec!["a".to_string()]);
    }

    #[test]
    fn default_config_has_clear_dormant_on_attach_off() {
        let cfg = Config::default();
        assert!(!cfg.clear_dormant_on_attach);
        assert!(!cfg.search_window_names);
    }

    #[test]
    fn round_trips_clear_dormant_on_attach() {
        let dir = std::env::temp_dir().join(format!("rolomux-clear-dormant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { clear_dormant_on_attach: true, ..Default::default() };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert!(reloaded.clear_dormant_on_attach);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_has_inbox_icon_of_circled_asterisk() {
        let cfg = Config::default();
        assert_eq!(cfg.inbox_icon, "⊛");
    }

    #[test]
    fn round_trips_inbox_icon() {
        let dir = std::env::temp_dir().join(format!("rolomux-inbox-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { inbox_icon: "♧".to_string(), ..Default::default() };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.inbox_icon, "♧");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_has_clockwise_arrow_background_badge() {
        assert_eq!(Config::default().background_badge, "↻");
    }

    #[test]
    fn round_trips_background_badge() {
        let dir = std::env::temp_dir().join(format!("rolomux-bg-badge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { background_badge: "◔".to_string(), ..Default::default() };
        cfg.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).background_badge, "◔");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_after_hours_round_trips_and_absent_key_loads_off() {
        assert_eq!(Config::default().stale_after_hours, 0);
        let dir = std::env::temp_dir().join(format!("rolomux-stale-after-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { stale_after_hours: 6, ..Default::default() }.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).stale_after_hours, 6);
        std::fs::write(&path, "[settings]\ninbox_icon = \"♧\"\n").unwrap();
        assert_eq!(Config::load_from(&path).stale_after_hours, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn agent_auto_refresh_default_on_round_trip_and_absent_key_loads_on() {
        assert!(Config::default().agent_auto_refresh);
        let dir = std::env::temp_dir().join(format!("rolomux-agent-auto-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { agent_auto_refresh: false, ..Default::default() }.save_to(&path).unwrap();
        assert!(!Config::load_from(&path).agent_auto_refresh);
        std::fs::write(&path, "[settings]\ninbox_icon = \"♧\"\n").unwrap();
        assert!(Config::load_from(&path).agent_auto_refresh);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn agent_badges_default_on_round_trip_and_absent_key_loads_on() {
        assert!(Config::default().agent_badges);
        let dir = std::env::temp_dir().join(format!("rolomux-agent-badges-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { agent_badges: false, ..Default::default() }.save_to(&path).unwrap();
        assert!(!Config::load_from(&path).agent_badges);
        std::fs::write(&path, "[settings]\ninbox_icon = \"♧\"\n").unwrap();
        assert!(Config::load_from(&path).agent_badges);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn working_animation_round_trips_and_absent_key_loads_twinkle() {
        let dir = std::env::temp_dir().join(format!("rolomux-working-animation-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { working_animation: WorkingAnimation::from_config_str("pie"), ..Default::default() }.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).working_animation.name, "Pie");
        std::fs::write(&path, "[settings]\ninbox_icon = \"♧\"\n").unwrap();
        assert_eq!(Config::load_from(&path).working_animation.name, "Twinkle");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn absent_background_badge_key_loads_the_default() {
        let dir = std::env::temp_dir().join(format!("rolomux-bg-badge-absent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[settings]\ninbox_icon = \"♧\"\n").unwrap();
        assert_eq!(Config::load_from(&path).background_badge, "↻");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn live_ids(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| (n.to_string(), format!("id-{n}"))).collect()
    }

    fn live_windows(entries: &[(&str, u32, &str)]) -> Vec<(String, u32, String)> {
        entries.iter().map(|(s, i, id)| (s.to_string(), *i, id.to_string())).collect()
    }

    fn live_panes(entries: &[(&str, u32, u32, &str)]) -> Vec<(String, u32, u32, String)> {
        entries.iter().map(|(s, w, p, id)| (s.to_string(), *w, *p, id.to_string())).collect()
    }

    fn dw(session: &str, index: u32, id: &str) -> DormantWindow {
        DormantWindow { session: session.into(), index, id: id.into() }
    }

    fn dp(session: &str, window: u32, pane: u32, id: &str) -> DormantPane {
        DormantPane { session: session.into(), window, pane, id: id.into(), since: 0 }
    }

    fn pp(session: &str, window: u32, pane: u32, id: &str) -> PinnedPane {
        PinnedPane { session: session.into(), window, pane, id: id.into() }
    }

    #[test]
    fn pinned_panes_absent_key_loads_empty() {
        let cfg = load_toml("pins-absent", "config_version = 6\n");
        assert!(cfg.pinned_panes.is_empty());
    }

    #[test]
    fn reconcile_relocates_pinned_pane_across_restart() {
        let mut cfg = Config { pinned_panes: vec![pp("a", 1, 0, "%5")], server_start: 100, ..Default::default() };
        let changed = cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%9")]), 200);
        assert!(changed);
        assert_eq!(cfg.pinned_panes, vec![pp("a", 1, 0, "%9")]);
    }

    #[test]
    fn reconcile_drops_pinned_pane_that_no_longer_exists() {
        let mut cfg = Config { pinned_panes: vec![pp("a", 1, 3, "%5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%9")]), 200);
        assert!(cfg.pinned_panes.is_empty());
    }

    #[test]
    fn pinned_panes_round_trip_in_order() {
        let dir = std::env::temp_dir().join(format!("rolomux-pinned-round-trip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { pinned_panes: vec![pp("work", 1, 0, "%5"), pp("alpha", 0, 2, "%3")], ..Default::default() };
        cfg.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).pinned_panes, cfg.pinned_panes);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restart_keeps_window_at_same_location() {
        let mut cfg = Config { dormant_windows: vec![dw("a", 1, "@5")], server_start: 100, ..Default::default() };
        let changed = cfg.reconcile(&live_ids(&["a"]), &live_windows(&[("a", 1, "@9")]), &[], 200);
        assert!(changed);
        assert_eq!(cfg.dormant_windows, vec![dw("a", 1, "@9")]);
    }

    #[test]
    fn restart_drops_window_whose_location_is_gone() {
        let mut cfg = Config { dormant_windows: vec![dw("a", 2, "@5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &live_windows(&[("a", 1, "@9")]), &[], 200);
        assert!(cfg.dormant_windows.is_empty());
    }

    #[test]
    fn same_server_reused_window_index_drops_entry() {
        let mut cfg = Config { dormant_windows: vec![dw("a", 1, "@5")], server_start: 100, ..Default::default() };
        let changed = cfg.reconcile(&live_ids(&["a"]), &live_windows(&[("a", 1, "@9")]), &[], 100);
        assert!(changed);
        assert!(cfg.dormant_windows.is_empty());
    }

    #[test]
    fn same_server_moved_pane_follows_id() {
        let mut cfg = Config { dormant_panes: vec![dp("a", 1, 0, "%5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 2, 1, "%5")]), 100);
        assert_eq!(cfg.dormant_panes, vec![dp("a", 2, 1, "%5")]);
    }

    #[test]
    fn same_server_closed_pane_dropped() {
        let mut cfg = Config { dormant_panes: vec![dp("a", 1, 0, "%5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%9")]), 100);
        assert!(cfg.dormant_panes.is_empty());
    }

    #[test]
    fn restart_keeps_pane_at_same_location() {
        let mut cfg = Config { dormant_panes: vec![dp("a", 1, 0, "%5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%9")]), 200);
        assert_eq!(cfg.dormant_panes, vec![dp("a", 1, 0, "%9")]);
    }

    #[test]
    fn restart_drops_pane_whose_location_is_gone() {
        let mut cfg = Config { dormant_panes: vec![dp("a", 1, 3, "%5")], server_start: 100, ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%9")]), 200);
        assert!(cfg.dormant_panes.is_empty());
    }

    #[test]
    fn non_agent_live_pane_keeps_dormant_entry() {
        let mut cfg = Config { dormant_panes: vec![dp("a", 1, 0, "%5")], server_start: 100, ..Default::default() };
        let changed = cfg.reconcile(&live_ids(&["a"]), &[], &live_panes(&[("a", 1, 0, "%5")]), 100);
        assert!(!changed);
        assert_eq!(cfg.dormant_panes, vec![dp("a", 1, 0, "%5")]);
    }

    #[test]
    fn same_server_rename_moves_dormant_window_and_pane() {
        let mut cfg = Config {
            dormant: vec!["old".into()],
            session_ids: [("old".to_string(), "$3".to_string())].into(),
            dormant_windows: vec![dw("old", 1, "@5")],
            dormant_panes: vec![dp("old", 1, 0, "%5")],
            server_start: 100,
            ..Default::default()
        };
        cfg.reconcile(
            &[("new".to_string(), "$3".to_string())],
            &live_windows(&[("new", 1, "@5")]),
            &live_panes(&[("new", 1, 0, "%5")]),
            100,
        );
        assert_eq!(cfg.dormant_windows, vec![dw("new", 1, "@5")]);
        assert_eq!(cfg.dormant_panes, vec![dp("new", 1, 0, "%5")]);
    }

    #[test]
    fn restart_does_not_treat_reissued_session_id_as_rename() {
        let mut cfg = Config {
            dormant: vec!["old".into()],
            session_ids: [("old".to_string(), "$12".to_string())].into(),
            dormant_windows: vec![dw("old", 1, "@5")],
            server_start: 100,
            ..Default::default()
        };
        cfg.reconcile(
            &[("b".to_string(), "$12".to_string())],
            &live_windows(&[("b", 1, "@9")]),
            &[],
            200,
        );
        assert!(cfg.dormant_windows.is_empty());
        assert!(cfg.groups.iter().all(|g| !g.members.contains(&"b".to_string())));
        assert!(!cfg.dormant.contains(&"b".to_string()));
    }

    #[test]
    fn saved_zero_server_start_matches_by_location() {
        let mut cfg = Config { dormant_windows: vec![dw("a", 1, "@5")], ..Default::default() };
        cfg.reconcile(&live_ids(&["a"]), &live_windows(&[("a", 1, "@9")]), &[], 200);
        assert_eq!(cfg.dormant_windows, vec![dw("a", 1, "@9")]);
        assert_eq!(cfg.server_start, 200);
    }

    #[test]
    fn saved_zero_server_start_still_detects_rename() {
        let mut cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() }],
            session_ids: HashMap::from([("a".to_string(), "$3".to_string())]),
            ..Default::default()
        };
        cfg.reconcile(&[("b".to_string(), "$3".to_string())], &[], &[], 200);
        assert_eq!(cfg.groups[0].members, vec!["b".to_string()]);
    }

    #[test]
    fn server_start_change_reports_changed() {
        let mut cfg = Config { server_start: 100, ..Default::default() };
        assert!(cfg.reconcile(&[], &[], &[], 200));
        assert_eq!(cfg.server_start, 200);
        assert!(!cfg.reconcile(&[], &[], &[], 200));
    }

    #[test]
    fn reconcile_detects_rename_via_session_id_and_preserves_group_membership() {
        let mut cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["old-name".into()], ..Default::default() }],
            server_start: 100,
            session_ids: HashMap::from([("old-name".to_string(), "$3".to_string())]),
            ..Default::default()
        };
        let changed = cfg.reconcile(&[("new-name".to_string(), "$3".to_string())], &[], &[], 100);
        assert!(changed);
        assert_eq!(cfg.groups[0].members, vec!["new-name".to_string()]);
        assert_eq!(cfg.session_ids.get("new-name"), Some(&"$3".to_string()));
        assert!(!cfg.session_ids.contains_key("old-name"));
    }

    #[test]
    fn reconcile_detects_rename_via_session_id_and_preserves_dormant_status() {
        let mut cfg = Config {
            dormant: vec!["old-name".into()],
            session_ids: HashMap::from([("old-name".to_string(), "$5".to_string())]),
            server_start: 100,
            ..Default::default()
        };
        let changed = cfg.reconcile(&[("new-name".to_string(), "$5".to_string())], &[], &[], 100);
        assert!(changed);
        assert_eq!(cfg.dormant, vec!["new-name".to_string()]);
    }

    #[test]
    fn reconcile_detects_rename_via_session_id_and_preserves_expanded_status() {
        let mut cfg = Config {
            expanded: vec!["old-name".into()],
            session_ids: HashMap::from([("old-name".to_string(), "$7".to_string())]),
            server_start: 100,
            ..Default::default()
        };
        let changed = cfg.reconcile(&[("new-name".to_string(), "$7".to_string())], &[], &[], 100);
        assert!(changed);
        assert_eq!(cfg.expanded, vec!["new-name".to_string()]);
    }

    #[test]
    fn reconcile_still_drops_dead_session_with_no_matching_live_id() {
        let mut cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["gone".into()], ..Default::default() }],
            session_ids: HashMap::from([("gone".to_string(), "$9".to_string())]),
            ..Default::default()
        };
        // "other" is live but its id doesn't match "gone"'s last-known id, so
        // this is a dead session, not a detected rename.
        let changed = cfg.reconcile(&live_ids(&["other"]), &[], &[], 0);
        assert!(changed);
        assert!(cfg.groups[0].members.is_empty());
        assert!(cfg.session_ids.is_empty());
    }

    #[test]
    fn reconcile_prunes_session_ids_for_names_no_longer_tracked() {
        let mut cfg = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["a".into()], ..Default::default() }],
            session_ids: HashMap::from([
                ("a".to_string(), "$1".to_string()),
                ("stale".to_string(), "$2".to_string()),
            ]),
            ..Default::default()
        };
        assert!(cfg.reconcile(&live_ids(&["a"]), &[], &[], 0));
        assert_eq!(cfg.session_ids.len(), 1);
        assert_eq!(cfg.session_ids.get("a"), Some(&"id-a".to_string()));
        assert!(!cfg.session_ids.contains_key("stale"));
    }

    #[test]
    fn reconcile_deduplicates_when_rename_target_collides_with_existing_tracked_entry() {
        let mut cfg = Config {
            groups: vec![Group {
                name: "WORK".into(),
                members: vec!["foo".into(), "oldbar".into()],
                ..Default::default()
            }],
            session_ids: HashMap::from([
                ("foo".to_string(), "$1".to_string()),
                ("oldbar".to_string(), "$2".to_string()),
            ]),
            server_start: 100,
            ..Default::default()
        };
        // "$2" died; "foo"/"$1" was renamed to "oldbar" via plain tmux.
        cfg.reconcile(&[("oldbar".to_string(), "$1".to_string())], &[], &[], 100);
        assert_eq!(cfg.groups[0].members, vec!["oldbar".to_string()]);
    }

    #[test]
    fn reconcile_drops_a_dormant_window_entry_whose_window_closed() {
        let mut cfg = Config {
            dormant_windows: vec![
                DormantWindow { session: "work".into(), index: 0, id: "@1".into() },
                DormantWindow { session: "work".into(), index: 1, id: "@2".into() },
            ],
            server_start: 100,
            ..Default::default()
        };
        // Window @2 (index 1) closed; @1 is still live at the same spot.
        let changed = cfg.reconcile(
            &live_ids(&["work"]),
            &live_windows(&[("work", 0, "@1")]),
            &[],
            100,
        );
        assert!(changed);
        assert_eq!(cfg.dormant_windows, vec![DormantWindow { session: "work".into(), index: 0, id: "@1".into() }]);
    }

    #[test]
    fn reconcile_relocates_a_dormant_window_entry_whose_index_was_reused() {
        // @2 used to be at index 1; it's now at index 3 (something closed
        // and index 1 got reused by an unrelated new window with a
        // different id) -- the entry must follow its id, not stay pinned
        // to the stale index.
        let mut cfg = Config {
            dormant_windows: vec![DormantWindow { session: "work".into(), index: 1, id: "@2".into() }],
            server_start: 100,
            ..Default::default()
        };
        let changed = cfg.reconcile(
            &live_ids(&["work"]),
            &live_windows(&[("work", 1, "@99"), ("work", 3, "@2")]),
            &[],
            100,
        );
        assert!(changed);
        assert_eq!(cfg.dormant_windows, vec![DormantWindow { session: "work".into(), index: 3, id: "@2".into() }]);
    }

    #[test]
    fn reconcile_relocates_a_dormant_window_entry_moved_to_a_different_session() {
        let mut cfg = Config {
            dormant_windows: vec![DormantWindow { session: "work".into(), index: 0, id: "@7".into() }],
            server_start: 100,
            ..Default::default()
        };
        let changed = cfg.reconcile(
            &live_ids(&["work", "personal"]),
            &live_windows(&[("personal", 2, "@7")]),
            &[],
            100,
        );
        assert!(changed);
        assert_eq!(cfg.dormant_windows, vec![DormantWindow { session: "personal".into(), index: 2, id: "@7".into() }]);
    }

    #[test]
    fn reconcile_leaves_dormant_windows_untouched_when_nothing_changed() {
        let mut cfg = Config {
            dormant_windows: vec![DormantWindow { session: "work".into(), index: 0, id: "@1".into() }],
            server_start: 100,
            ..Default::default()
        };
        let changed = cfg.reconcile(&live_ids(&["work"]), &live_windows(&[("work", 0, "@1")]), &[], 100);
        assert!(!changed);
        assert_eq!(cfg.dormant_windows, vec![DormantWindow { session: "work".into(), index: 0, id: "@1".into() }]);
    }

    #[test]
    fn legacy_config_without_expanded_settings_defaults_cleanly() {
        let dir = std::env::temp_dir().join(format!("rolomux-noexpanded-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A config_version=1 file from before this setting existed.
        std::fs::write(&path, "config_version = 1\nsort = \"activity\"\n").unwrap();
        let cfg = Config::load_from(&path);
        assert!(!cfg.remember_expanded_sessions);
        assert!(cfg.expanded.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_has_session_metric_recency() {
        let cfg = Config::default();
        assert_eq!(cfg.session_metric, SessionMetric::Recency);
    }

    #[test]
    fn round_trips_session_metric() {
        let dir = std::env::temp_dir().join(format!("rolomux-session-metric-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { session_metric: SessionMetric::Age, ..Default::default() };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.session_metric, SessionMetric::Age);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_config_without_session_metric_defaults_to_recency() {
        let dir = std::env::temp_dir().join(format!("rolomux-nometric-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 3\n").unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.session_metric, SessionMetric::Recency);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stray_start_focus_mode_is_ignored() {
        let cfg = load_toml("sfm-stray", "config_version = 6\nfocus_mode = true\n\n[settings]\nstart_focus_mode = \"never\"\n");
        assert!(cfg.focus_mode);
    }

    #[test]
    fn saving_writes_no_start_focus_mode() {
        let dir = std::env::temp_dir().join(format!("rolomux-sfm-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config::default().save_to(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("start_focus_mode"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_has_caret_style_bar_and_blink_off() {
        let cfg = Config::default();
        assert_eq!(cfg.caret_style, CaretStyle::Bar);
        assert!(!cfg.caret_blink);
    }

    #[test]
    fn round_trips_caret_style_and_blink() {
        let dir = std::env::temp_dir().join(format!("rolomux-caret-style-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { caret_style: CaretStyle::Block, caret_blink: true, ..Default::default() };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.caret_style, CaretStyle::Block);
        assert!(reloaded.caret_blink);
    }

    #[test]
    fn legacy_config_without_caret_style_defaults_to_bar_and_blink_off() {
        let dir = std::env::temp_dir().join(format!("rolomux-caret-style-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 5\n[settings]\n").unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.caret_style, CaretStyle::Bar);
        assert!(!cfg.caret_blink);
    }

    #[test]
    fn border_color_policy_defaults_to_static_on_a_fresh_config() {
        let cfg = Config::default();
        assert_eq!(cfg.border_color_policy, ColorPolicy::Static);
    }

    #[test]
    fn legacy_config_without_border_color_policy_defaults_to_static() {
        let dir = std::env::temp_dir().join(format!("rolomux-noborderpolicy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "config_version = 4\n").unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.border_color_policy, ColorPolicy::Static);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_border_color_policy() {
        let dir = std::env::temp_dir().join(format!("rolomux-border-color-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { border_color_policy: ColorPolicy::Rotate, ..Default::default() };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.border_color_policy, ColorPolicy::Rotate);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn load_toml(tag: &str, body: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("rolomux-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, body).unwrap();
        let cfg = Config::load_from(&path);
        std::fs::remove_dir_all(&dir).ok();
        cfg
    }

    #[test]
    fn v5_agents_flat_true_migrates_to_flat_layout() {
        let cfg = load_toml("flat-true", "config_version = 5\nagents_flat = true\n");
        assert_eq!(cfg.agents_layout, AgentLayout::Flat);
    }

    #[test]
    fn v5_agents_flat_absent_migrates_to_states_layout() {
        let cfg = load_toml("flat-absent", "config_version = 5\n");
        assert_eq!(cfg.agents_layout, AgentLayout::States);
    }

    #[test]
    fn newer_config_version_reads_agents_layout_as_is() {
        let cfg = load_toml(
            "layout-newer",
            "config_version = 99\nagents_layout = \"attention\"\nagents_flat = true\n",
        );
        assert_eq!(cfg.agents_layout, AgentLayout::Attention);
    }

    #[test]
    fn unknown_agents_layout_value_falls_back_without_losing_groups() {
        let cfg = load_toml(
            "layout-bogus",
            "config_version = 6\nagents_layout = \"bogus\"\n\n[[groups]]\nname = \"WORK\"\nmembers = [\"a\"]\n",
        );
        assert_eq!(cfg.agents_layout, AgentLayout::States);
        assert!(cfg.groups.iter().any(|g| g.name == "WORK" && g.members == ["a"]));
    }

    #[test]
    fn dormant_pane_without_since_loads_as_zero() {
        let dir = std::env::temp_dir().join(format!("rolomux-dormant-pane-since-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 6\n\n[[dormant_panes]]\nsession = \"a\"\nwindow = 1\npane = 2\nid = \"%5\"\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.dormant_panes.len(), 1);
        assert_eq!(cfg.dormant_panes[0].since, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dormant_panes_and_server_start_round_trip() {
        let dir = std::env::temp_dir().join(format!("rolomux-dormant-panes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            dormant_panes: vec![
                DormantPane { session: "work".into(), window: 1, pane: 0, id: "%5".into(), since: 10 },
                DormantPane { session: "work".into(), window: 0, pane: 2, id: "%3".into(), since: 20 },
                DormantPane { session: "work".into(), window: 0, pane: 1, id: "%2".into(), since: 30 },
                DormantPane { session: "alpha".into(), window: 4, pane: 0, id: "%9".into(), since: 40 },
            ],
            server_start: 1_700_000_000,
            agents_layout: AgentLayout::Attention,
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        let keys: Vec<_> =
            reloaded.dormant_panes.iter().map(|p| (p.session.as_str(), p.window, p.pane)).collect();
        assert_eq!(keys, vec![("alpha", 4, 0), ("work", 0, 1), ("work", 0, 2), ("work", 1, 0)]);
        assert_eq!(reloaded.dormant_panes[1].id, "%2");
        assert_eq!(reloaded.dormant_panes.iter().map(|p| p.since).collect::<Vec<_>>(), vec![40, 30, 20, 10]);
        assert_eq!(reloaded.server_start, 1_700_000_000);
        assert_eq!(reloaded.agents_layout, AgentLayout::Attention);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn groups_agents_layout_parses_and_round_trips() {
        assert_eq!(AgentLayout::from_config_str("groups"), AgentLayout::Groups);
        let dir = std::env::temp_dir().join(format!("rolomux-groups-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        Config { agents_layout: AgentLayout::Groups, ..Default::default() }.save_to(&path).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("agents_layout = \"groups\""));
        assert_eq!(Config::load_from(&path).agents_layout, AgentLayout::Groups);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trips_dormant_windows() {
        let dir = std::env::temp_dir().join(format!("rolomux-dormant-windows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config {
            dormant_windows: vec![
                DormantWindow { session: "work".into(), index: 2, id: "@5".into() },
                DormantWindow { session: "scratch".into(), index: 0, id: "@1".into() },
            ],
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let reloaded = Config::load_from(&path);
        assert_eq!(
            reloaded.dormant_windows,
            vec![
                DormantWindow { session: "scratch".into(), index: 0, id: "@1".into() },
                DormantWindow { session: "work".into(), index: 2, id: "@5".into() },
            ],
            "round-trips through save/load, sorted by (session, index) for a stable diff"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_dormant_windows_field_defaults_to_empty() {
        let dir = std::env::temp_dir().join(format!("rolomux-no-dormant-windows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, format!("config_version = {CONFIG_VERSION}\n")).unwrap();
        let cfg = Config::load_from(&path);
        assert!(cfg.dormant_windows.is_empty(), "a config written before this feature loads cleanly");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn current_version_config_ignores_stray_shortcut_visibility_key() {
        let dir = std::env::temp_dir().join(format!("rolomux-nomig-shortcutvis-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!("config_version = {CONFIG_VERSION}\n\n[settings]\nshortcut_visibility = \"on_demand\"\n"),
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert!(cfg.always_show_shortcuts, "stray legacy shortcut_visibility key is ignored; always_show_shortcuts keeps its default");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn v6_differing_border_palette_is_dropped_and_active_palette_kept() {
        let dir = std::env::temp_dir().join(format!("rolomux-borderpal-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 6\n\n[settings]\nactive_palette = [\"red\", \"cyan\"]\nborder_active_palette = [\"white\"]\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.active_palette, vec!["red".to_string(), "cyan".to_string()]);
        cfg.save_to(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("border_active_palette"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
