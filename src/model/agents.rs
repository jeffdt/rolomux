//! Agent view: every agent pane across all sessions, sectioned by the chosen
//! layout (state, urgency, picker group, or none). Reads the same
//! `window_agents` data the tree badges use; the cursor is independent of
//! the tree cursor so leaving the view returns to the exact tree row.

use super::{move_index_with_edge_wrap, Action, AgentRow, AgentState, Mode, PickerState, SettingsRow};
use crate::store::AgentLayout;

impl PickerState {
    /// Pinned agents first, in pin order, then the agent panes the tree would
    /// show (focus mode hides dormant sessions and windows here too), live
    /// before stale before dormant, each sorted by the layout's sections (none
    /// when flat), then by time in state (newest first unless
    /// `agents_oldest_first`); panes with no known start time keep tree order
    /// after those that have one. Pinned agents are listed even where focus
    /// mode or `agents_hide_working` would hide them. An agent search with a
    /// query keeps only the rows matching it, best match first.
    pub fn agent_rows(&self) -> Vec<AgentRow> {
        let listed = self.ordered();
        let unlisted = self.all.iter().filter(|s| !listed.iter().any(|l| l.name == s.name));
        let mut rows: Vec<AgentRow> = listed
            .iter()
            .copied()
            .chain(unlisted)
            .flat_map(|sess| {
                let here = |win: &super::Window| self.is_here(&sess.name, win);
                sess.windows.iter().flat_map(move |win| {
                    self.window_agents(win).iter().filter_map(move |p| {
                        let pinned = self.is_pane_pinned(&p.pane_id);
                        let visible = self.session_visible(&sess.name)
                            && self.window_visible(&sess.name, win.index, here(win))
                            && (!self.focus_mode() || !self.is_pane_dormant(&p.pane_id));
                        if !pinned && (!visible || (self.agents_hide_working && matches!(p.state, AgentState::Working | AgentState::Watching))) {
                            return None;
                        }
                        let dormant = !pinned && self.is_agent_dormant(&sess.name, win, p);
                        Some(AgentRow {
                            session: sess.name.clone(),
                            window_index: win.index,
                            window_name: if p.title.is_empty() { win.name.clone() } else { p.title.clone() },
                            pane_id: p.pane_id.clone(),
                            path: p.path.clone(),
                            state: p.state,
                            background: p.background,
                            since: p.since,
                            note: p.note.clone(),
                            dormant,
                            stale: !pinned && !dormant && self.is_stale(p),
                            pinned,
                            here: here(win),
                        })
                    })
                })
            })
            .collect();
        let sign = if self.agents_oldest_first { 1 } else { -1 };
        let layout = self.agents_layout;
        let section = |r: &AgentRow| match layout {
            AgentLayout::States => Some(r.state as usize),
            AgentLayout::Attention => Some(matches!(r.state, AgentState::Working | AgentState::Watching) as usize),
            AgentLayout::Flat => None,
            AgentLayout::Groups => self.group_index_of(&r.session),
        };
        let tier = |r: &AgentRow| if r.pinned { 0 } else if r.dormant { 3 } else { 1 + r.stale as u8 };
        let pin_position = |r: &AgentRow| self.pinned_panes.iter().position(|id| *id == r.pane_id);
        rows.sort_by_key(|r| (tier(r), pin_position(r), if r.stale { None } else { section(r) }, r.since == 0, sign * r.since));
        if self.agent_searching && !self.query.is_empty() {
            let candidates: Vec<_> = rows
                .iter()
                .map(|r| crate::search::Candidate { name: &r.session, windows: vec![(0, r.window_name.as_str())] })
                .collect();
            return crate::search::rank(&self.query, &candidates).into_iter().map(|hit| rows[hit.index].clone()).collect();
        }
        rows
    }

    /// Whether an animated agent glyph is on screen (a live working or watching
    /// agent, or the highlighted animation setting), so the event loop keeps redrawing it.
    pub fn spinner_moving(&self) -> bool {
        self.mode == Mode::Settings && self.current_settings_row() == SettingsRow::WorkingAnimation
            || self.mode == Mode::Agents && self.agent_rows().iter().any(|r| matches!(r.state, AgentState::Working | AgentState::Watching) && !r.dormant)
    }

    /// Whether `pane` is idle (not working) for longer than `stale_after_hours`.
    fn is_stale(&self, pane: &super::AgentPane) -> bool {
        self.stale_after_hours > 0
            && !matches!(pane.state, AgentState::Working | AgentState::Watching)
            && pane.since > 0
            && self.now - pane.since > self.stale_after_hours as i64 * 3600
    }

    /// Parks the selected agent, or brings it back if already parked, keeping
    /// it selected. When that takes more than the agent's own flag (dropping
    /// its pin, or waking its session or window), the first press only arms a
    /// confirm naming the extra change and a second press makes it.
    pub fn toggle_agent_dormant(&mut self) {
        let Some(row) = self.agent_rows().into_iter().nth(self.agent_cursor) else { return };
        let confirm = self.park_confirm_prompt(&row).map(|prompt| (row.pane_id.clone(), prompt));
        if confirm.is_some() && self.pending_park != confirm {
            self.pending_park = confirm;
            return;
        }
        self.pending_park = None;
        self.keep_agent_selected(|st| {
            if row.dormant {
                st.dormant.remove(&row.session);
                st.dormant_windows.remove(&(row.session, row.window_index));
                st.dormant_panes.remove(&row.pane_id);
            } else {
                st.pinned_panes.retain(|id| *id != row.pane_id);
                st.dormant_panes.insert(row.pane_id, row.since);
            }
        });
        self.dirty = true;
    }

    /// What `d` on `row` would change beyond the agent itself, as the footer
    /// prompt asking for a second press, or `None` when it changes nothing else.
    fn park_confirm_prompt(&self, row: &AgentRow) -> Option<String> {
        let window = format!("window {}:{}", row.session, row.window_index);
        let change = match (self.is_dormant(&row.session), self.is_window_dormant(&row.session, row.window_index)) {
            _ if row.pinned => "unpin and park".to_string(),
            (true, true) => format!("wake session '{}' and {window} and unpark", row.session),
            (true, false) => format!("wake session '{}' and unpark", row.session),
            (false, true) => format!("wake {window} and unpark"),
            (false, false) => return None,
        };
        Some(format!("d again to {change} · Esc cancels"))
    }

    /// The footer warning to show while a park confirm is armed, or `None`.
    pub fn pending_park_warning(&self) -> Option<&str> {
        self.pending_park.as_ref().map(|(_, prompt)| prompt.as_str())
    }

    /// Drop any armed park confirm (any key other than `d`).
    pub fn clear_pending_park(&mut self) {
        self.pending_park = None;
    }

    /// Pins the selected agent to the top of the view, or unpins it, keeping it
    /// selected. An agent is never both pinned and parked, so this unparks it.
    pub fn toggle_agent_pin(&mut self) {
        let Some(row) = self.agent_rows().into_iter().nth(self.agent_cursor) else { return };
        self.keep_agent_selected(|st| {
            st.dormant_panes.remove(&row.pane_id);
            match st.pinned_panes.iter().position(|id| *id == row.pane_id) {
                Some(i) => {
                    st.pinned_panes.remove(i);
                }
                None => st.pinned_panes.push(row.pane_id),
            }
        });
        self.dirty = true;
    }

    /// Flips between newest-first and oldest-first, keeping the selected agent selected.
    pub fn toggle_agent_sort(&mut self) {
        self.keep_agent_selected(|st| st.agents_oldest_first = !st.agents_oldest_first);
        self.dirty = true;
    }

    /// Cycles states, attention, flat, then groups, keeping the selected agent selected.
    pub fn toggle_agent_layout(&mut self) {
        self.keep_agent_selected(|st| st.agents_layout = match st.agents_layout {
            AgentLayout::States => AgentLayout::Attention,
            AgentLayout::Attention => AgentLayout::Flat,
            AgentLayout::Flat => AgentLayout::Groups,
            AgentLayout::Groups => AgentLayout::States,
        });
        self.dirty = true;
    }

    /// Hides or shows working agents, keeping the selected agent selected while it stays listed.
    pub fn toggle_agent_hide_working(&mut self) {
        self.keep_agent_selected(|st| st.agents_hide_working = !st.agents_hide_working);
        self.dirty = true;
    }

    fn keep_agent_selected(&mut self, change: impl FnOnce(&mut Self)) {
        let pane = self.agent_rows().into_iter().nth(self.agent_cursor).map(|r| r.pane_id);
        change(self);
        let rows = self.agent_rows();
        self.agent_cursor = pane.and_then(|id| rows.iter().position(|r| r.pane_id == id)).unwrap_or(self.agent_cursor.min(rows.len().saturating_sub(1)));
    }

    /// Swaps in freshly gathered agent panes so the view re-sorts, keeping the selected agent selected.
    pub fn refresh_agents(&mut self, agents: std::collections::HashMap<String, Vec<super::AgentPane>>) {
        self.keep_agent_selected(|st| st.set_agents(agents));
    }

    /// Enter the agent view with the cursor on the first unpinned agent, or the
    /// first row when every agent is pinned.
    pub fn enter_agents(&mut self) {
        self.mode = Mode::Agents;
        self.agent_cursor = self.agent_rows().iter().position(|r| !r.pinned).unwrap_or(0);
    }

    /// Leave the agent view; the tree cursor is untouched.
    pub fn exit_agents(&mut self) {
        self.mode = Mode::Picker;
    }

    /// Start searching the listed agents, keeping the selected one until the query changes.
    pub fn enter_agent_search(&mut self) {
        self.query.clear();
        self.agent_searching = true;
    }

    /// Back to the full list, keeping the selected agent selected.
    pub fn exit_agent_search(&mut self) {
        self.keep_agent_selected(|st| {
            st.agent_searching = false;
            st.query.clear();
        });
    }

    /// Whether the agent view's search prompt is open.
    pub fn agent_searching(&self) -> bool {
        self.agent_searching
    }

    /// Index of the selected row in `agent_rows`.
    pub fn agent_cursor(&self) -> usize {
        self.agent_cursor
    }

    /// Moves the agent cursor by `delta` rows, wrapping at the ends.
    pub fn agent_move(&mut self, delta: i32) {
        self.agent_cursor = move_index_with_edge_wrap(self.agent_cursor, delta, self.agent_rows().len());
    }

    /// Action that switches to the highlighted agent pane, if any.
    pub fn agent_selected_action(&self) -> Option<Action> {
        self.agent_action_at(self.agent_cursor)
    }

    /// Action for the 1-based jump number `n` (only 1..=20 are valid).
    pub fn action_for_agent_number(&self, n: usize) -> Option<Action> {
        if !(1..=20).contains(&n) {
            return None;
        }
        self.agent_action_at(n - 1)
    }

    fn agent_action_at(&self, i: usize) -> Option<Action> {
        let r = self.agent_rows().into_iter().nth(i)?;
        Some(Action::SwitchPane(r.session, r.window_index, r.pane_id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::model::{AgentPane, AgentState, Group};
    use crate::store::Config;

    fn pane(id: &str, state: AgentState) -> AgentPane {
        AgentPane { pane_id: id.into(), state, reported_state: state, path: format!("/p/{id}"), background: 0, since: 0, note: String::new(), title: String::new(), pane_index: 0, cron: 0 }
    }

    /// Sessions `a` (window @1) and `b` (window @2), in that order.
    fn two_sessions(a: Vec<AgentPane>, b: Vec<AgentPane>) -> PickerState {
        let mut sa = s("a", 1, 1);
        sa.windows = vec![crate::model::Window { id: "@1".into(), index: 3, name: "wa".into(), active: false }];
        let mut sb = s("b", 1, 2);
        sb.windows = vec![crate::model::Window { id: "@2".into(), index: 0, name: "wb".into(), active: false }];
        let cfg = Config {
            groups: vec![Group { name: "G".into(), members: vec!["a".into(), "b".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };
        let mut st = PickerState::build(vec![sa, sb], &cfg);
        st.set_agents([("@1".to_string(), a), ("@2".to_string(), b)].into_iter().collect());
        st
    }

    fn dormant_active_window_state(current: &str) -> PickerState {
        let mut st = two_sessions(vec![pane("%1", AgentState::Waiting)], vec![]);
        st.all.iter_mut().find(|s| s.name == "a").unwrap().windows[0].active = true;
        st.dormant_windows.insert(("a".into(), 3));
        st.current_session = Some(current.into());
        st.toggle_focus_mode();
        st
    }

    #[test]
    fn focus_mode_hides_dormant_active_window_of_other_session() {
        assert!(dormant_active_window_state("b").agent_rows().is_empty());
    }

    #[test]
    fn focus_mode_keeps_dormant_window_you_opened_from() {
        assert_eq!(dormant_active_window_state("a").agent_rows().len(), 1);
    }

    fn mixed() -> PickerState {
        two_sessions(
            vec![pane("%1", AgentState::Working), pane("%2", AgentState::Waiting)],
            vec![pane("%3", AgentState::Waiting), pane("%4", AgentState::Done)],
        )
    }

    #[test]
    fn reported_title_replaces_the_window_name() {
        let titled = AgentPane { title: "fix-login".into(), ..pane("%1", AgentState::Waiting) };
        let st = two_sessions(vec![titled], vec![pane("%2", AgentState::Waiting)]);
        let names: Vec<_> = st.agent_rows().into_iter().map(|r| (r.session, r.window_name)).collect();
        assert!(names.contains(&("a".into(), "fix-login".into())) && names.contains(&("b".into(), "wb".into())));
    }

    fn stale_state(agents: Vec<AgentPane>) -> PickerState {
        let mut st = two_sessions(agents, vec![]);
        st.stale_after_hours = 3;
        st.now = 100_000;
        st
    }

    fn since(id: &str, state: AgentState, since: i64) -> AgentPane {
        AgentPane { since, ..pane(id, state) }
    }

    #[test]
    fn done_agent_past_threshold_is_stale_and_sorts_after_live() {
        let st = stale_state(vec![since("%1", AgentState::Done, 100_000 - 4 * 3600), since("%2", AgentState::Waiting, 100_000 - 60)]);
        let rows = st.agent_rows();
        assert_eq!(rows.iter().map(|r| (r.pane_id.as_str(), r.stale)).collect::<Vec<_>>(), [("%2", false), ("%1", true)]);
    }

    #[test]
    fn working_and_unknown_since_are_never_stale() {
        let st = stale_state(vec![since("%1", AgentState::Working, 1), since("%2", AgentState::Done, 0)]);
        assert!(st.agent_rows().iter().all(|r| !r.stale));
    }

    #[test]
    fn watching_is_never_stale() {
        let st = stale_state(vec![since("%1", AgentState::Watching, 1)]);
        assert!(st.agent_rows().iter().all(|r| !r.stale));
    }

    #[test]
    fn hide_working_also_hides_watching() {
        let mut st = stale_state(vec![since("%1", AgentState::Watching, 5), since("%2", AgentState::Working, 5), since("%3", AgentState::Done, 5)]);
        st.toggle_agent_hide_working();
        assert_eq!(st.agent_rows().iter().map(|r| r.pane_id.as_str()).collect::<Vec<_>>(), ["%3"]);
    }

    #[test]
    fn states_sort_puts_watching_just_before_working() {
        let mut st = stale_state(vec![since("%1", AgentState::Working, 99_990), since("%2", AgentState::Watching, 99_990), since("%3", AgentState::Done, 99_990), since("%4", AgentState::Waiting, 99_990)]);
        st.agents_layout = AgentLayout::States;
        assert_eq!(st.agent_rows().iter().map(|r| r.pane_id.as_str()).collect::<Vec<_>>(), ["%4", "%3", "%2", "%1"]);
    }

    #[test]
    fn attention_sort_groups_watching_with_working() {
        let mut st = stale_state(vec![since("%1", AgentState::Watching, 99_992), since("%2", AgentState::Done, 99_990), since("%3", AgentState::Working, 99_991)]);
        st.agents_layout = AgentLayout::Attention;
        st.agents_oldest_first = true;
        assert_eq!(st.agent_rows().iter().map(|r| r.pane_id.as_str()).collect::<Vec<_>>(), ["%2", "%3", "%1"]);
    }

    #[test]
    fn stale_off_by_default() {
        let mut st = stale_state(vec![since("%1", AgentState::Done, 1)]);
        st.stale_after_hours = 0;
        assert!(!st.agent_rows()[0].stale);
    }

    #[test]
    fn stale_agents_survive_focus_mode() {
        let mut st = stale_state(vec![since("%1", AgentState::Done, 1)]);
        st.toggle_focus_mode();
        assert!(st.agent_rows()[0].stale);
    }

    fn select(st: &mut PickerState, id: &str) {
        st.agent_cursor = st.agent_rows().iter().position(|r| r.pane_id == id).unwrap();
    }

    fn pin(st: &mut PickerState, id: &str) {
        select(st, id);
        st.toggle_agent_pin();
    }

    fn row_ids(st: &PickerState) -> Vec<String> {
        st.agent_rows().into_iter().map(|r| r.pane_id).collect()
    }

    #[test]
    fn pin_moves_agent_to_top_and_keeps_selection() {
        let mut st = mixed();
        pin(&mut st, "%4");
        assert_eq!(row_ids(&st)[0], "%4");
        assert_eq!(st.agent_cursor, 0);
        assert!(st.agent_rows()[0].pinned && st.dirty);
        st.toggle_agent_pin();
        assert_eq!(row_ids(&st), ["%2", "%3", "%4", "%1"]);
        assert_eq!(st.agent_rows()[st.agent_cursor].pane_id, "%4");
    }

    #[test]
    fn pins_keep_pin_order() {
        let mut st = mixed();
        pin(&mut st, "%4");
        pin(&mut st, "%1");
        assert_eq!(&row_ids(&st)[..2], ["%4", "%1"]);
    }

    #[test]
    fn pinned_agent_shows_in_focus_mode_even_when_dormant_or_parked() {
        let mut st = mixed();
        pin(&mut st, "%2");
        pin(&mut st, "%3");
        st.dormant.insert("a".into());
        st.dormant_panes.insert("%3".into(), 0);
        st.toggle_focus_mode();
        let rows = st.agent_rows();
        assert_eq!(rows.iter().map(|r| r.pane_id.as_str()).collect::<Vec<_>>(), ["%2", "%3", "%4"]);
        assert!(rows.iter().all(|r| !r.dormant));
    }

    #[test]
    fn pinned_working_agent_survives_hide_working() {
        let mut st = mixed();
        pin(&mut st, "%1");
        st.toggle_agent_hide_working();
        assert_eq!(row_ids(&st)[0], "%1");
        st.toggle_agent_pin();
        assert!(!row_ids(&st).contains(&"%1".to_string()));
    }

    #[test]
    fn pinned_old_agent_is_not_stale() {
        let mut st = stale_state(vec![since("%1", AgentState::Done, 1)]);
        pin(&mut st, "%1");
        assert!(!st.agent_rows()[0].stale);
    }

    #[test]
    fn entering_the_view_starts_on_the_first_unpinned_agent() {
        let mut st = mixed();
        pin(&mut st, "%4");
        pin(&mut st, "%1");
        st.enter_agents();
        assert_eq!(st.agent_cursor(), 2);
        assert!(!st.agent_rows()[2].pinned);
    }

    #[test]
    fn entering_the_view_with_only_pinned_agents_starts_on_the_first() {
        let mut st = two_sessions(vec![pane("%1", AgentState::Done)], vec![pane("%2", AgentState::Done)]);
        pin(&mut st, "%1");
        pin(&mut st, "%2");
        st.enter_agents();
        assert_eq!(st.agent_cursor(), 0);
    }

    #[test]
    fn second_d_on_a_pinned_agent_unpins_and_parks_it() {
        let mut st = mixed();
        pin(&mut st, "%2");
        st.toggle_agent_dormant();
        assert!(st.dormant_panes.is_empty() && st.is_pane_pinned("%2"), "the first press only arms");
        assert_eq!(st.pending_park_warning(), Some("d again to unpin and park · Esc cancels"));
        st.toggle_agent_dormant();
        assert!(st.is_pane_dormant("%2") && !st.is_pane_pinned("%2"));
        assert_eq!(st.pending_park_warning(), None);
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%2");
    }

    #[test]
    fn pinning_a_parked_agent_unparks_it_for_good() {
        let mut st = mixed();
        select(&mut st, "%2");
        st.toggle_agent_dormant();
        st.toggle_agent_pin();
        assert!(st.is_pane_pinned("%2") && !st.is_pane_dormant("%2"));
        st.toggle_agent_pin();
        assert!(st.agent_rows().iter().all(|r| !r.dormant), "unpinning does not bring the parking back");
    }

    #[test]
    fn clearing_the_park_confirm_makes_the_next_d_arm_again() {
        let mut st = mixed();
        pin(&mut st, "%2");
        st.toggle_agent_dormant();
        st.clear_pending_park();
        st.toggle_agent_dormant();
        assert!(st.dormant_panes.is_empty() && st.is_pane_pinned("%2"));
    }

    #[test]
    fn park_confirm_does_not_carry_over_to_another_agent() {
        let mut st = mixed();
        pin(&mut st, "%2");
        pin(&mut st, "%3");
        select(&mut st, "%2");
        st.toggle_agent_dormant();
        select(&mut st, "%3");
        st.toggle_agent_dormant();
        assert!(st.is_pane_pinned("%3") && st.dormant_panes.is_empty());
    }

    #[test]
    fn pins_survive_state_change() {
        let mut st = two_sessions(vec![at_since(100)("%1", AgentState::Waiting)], vec![]);
        pin(&mut st, "%1");
        st.refresh_agents([("@1".to_string(), vec![at_since(200)("%1", AgentState::Done)])].into_iter().collect());
        assert!(st.is_pane_pinned("%1"));
    }

    #[test]
    fn pinned_hidden_blocked_not_counted() {
        let mut st = mixed();
        st.dormant.insert("a".into());
        st.toggle_focus_mode();
        assert_eq!(st.hidden_blocked_count(), 1);
        st.pinned_panes.push("%2".into());
        assert_eq!(st.hidden_blocked_count(), 0);
    }

    #[test]
    fn pinned_panes_round_trip_through_config() {
        let mut st = two_sessions(vec![pane("%1", AgentState::Done)], vec![pane("%2", AgentState::Done)]);
        pin(&mut st, "%2");
        pin(&mut st, "%1");
        let mut cfg = Config::default();
        st.apply_to_config(&mut cfg);
        assert_eq!(cfg.pinned_panes.iter().map(|p| (p.session.as_str(), p.window, p.id.as_str())).collect::<Vec<_>>(), [("b", 0, "%2"), ("a", 3, "%1")]);
        let again = PickerState::build(st.all.clone(), &cfg);
        assert!(again.is_pane_pinned("%1") && again.is_pane_pinned("%2"));
        let mut offline = PickerState::build(st.all.clone(), &cfg);
        offline.set_agents(Default::default());
        assert!(offline.window_agents(&offline.all[0].windows[0]).is_empty());
        let mut cfg2 = cfg.clone();
        offline.apply_to_config(&mut cfg2);
        assert_eq!(cfg2.pinned_panes, cfg.pinned_panes);
    }

    #[test]
    fn dormant_beats_stale() {
        let mut st = stale_state(vec![since("%1", AgentState::Done, 1), since("%2", AgentState::Done, 2)]);
        st.dormant_panes.insert("%1".into(), 1);
        let rows = st.agent_rows();
        assert_eq!(rows.iter().map(|r| (r.pane_id.as_str(), r.stale, r.dormant)).collect::<Vec<_>>(), [("%2", true, false), ("%1", false, true)]);
    }

    #[test]
    fn rows_sort_by_urgency_with_visual_order_ties() {
        let ids: Vec<String> = mixed().agent_rows().into_iter().map(|r| r.pane_id).collect();
        assert_eq!(ids, ["%2", "%3", "%4", "%1"]);
    }

    #[test]
    fn row_carries_window_and_path() {
        let r = &mixed().agent_rows()[0];
        assert_eq!((r.session.as_str(), r.window_index, r.window_name.as_str(), r.path.as_str()), ("a", 3, "wa", "/p/%2"));
    }

    #[test]
    fn focus_mode_hides_dormant_sessions_agents() {
        let mut st = mixed();
        st.dormant.insert("b".into());
        assert_eq!(st.agent_rows().len(), 4, "dormant alone only dims");
        st.focus_mode = true;
        let ids: Vec<String> = st.agent_rows().into_iter().map(|r| r.pane_id).collect();
        assert_eq!(ids, ["%2", "%1"]);
    }

    #[test]
    fn rows_flag_dormant_sessions_and_windows() {
        let mut st = mixed();
        st.dormant_windows.insert(("a".into(), 3));
        st.dormant.insert("b".into());
        assert!(st.agent_rows().iter().all(|r| r.dormant));
    }

    #[test]
    fn focus_toggle_clamps_the_agent_cursor() {
        let mut st = mixed();
        st.enter_agents();
        st.agent_move(3);
        st.dormant.insert("b".into());
        st.toggle_focus_mode();
        assert_eq!(st.agent_cursor(), 1);
    }

    #[test]
    fn focus_toggle_keeps_the_selected_agent_when_it_stays_visible() {
        let mut st = mixed();
        st.enter_agents();
        st.dormant.insert("a".into());
        st.toggle_focus_mode();
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%3");
    }

    #[test]
    fn pane_dormant_marks_only_that_agent() {
        let mut st = mixed();
        st.dormant_panes.insert("%2".into(), 0);
        let rows = st.agent_rows();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.dormant == (r.pane_id == "%2")));
    }

    #[test]
    fn focus_mode_hides_pane_dormant_agent() {
        let mut st = mixed();
        st.dormant_panes.insert("%2".into(), 0);
        st.toggle_focus_mode();
        let ids: Vec<String> = st.agent_rows().into_iter().map(|r| r.pane_id).collect();
        assert_eq!(ids.len(), 3);
        assert!(!ids.contains(&"%2".to_string()));
    }

    #[test]
    fn attention_layout_interleaves_blocked_and_done_by_time() {
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        let mut st = two_sessions(vec![at("%1", AgentState::Done, 300), at("%2", AgentState::Waiting, 200), at("%3", AgentState::Working, 900)], vec![]);
        st.agents_layout = AgentLayout::Attention;
        let ids: Vec<String> = st.agent_rows().into_iter().map(|r| r.pane_id).collect();
        assert_eq!(ids, ["%1", "%2", "%3"]);
    }

    #[test]
    fn dormant_rows_sort_last_in_every_layout() {
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups] {
            let mut st = two_sessions(vec![at("%1", AgentState::Waiting, 900), at("%2", AgentState::Working, 100)], vec![]);
            st.agents_layout = layout;
            st.dormant_panes.insert("%1".into(), 0);
            let ids: Vec<String> = st.agent_rows().into_iter().map(|r| r.pane_id).collect();
            assert_eq!(ids, ["%2", "%1"], "{layout:?}");
        }
    }

    #[test]
    fn toggle_agent_dormant_keeps_selection() {
        let mut st = mixed();
        st.agent_cursor = 1;
        let id = st.agent_rows()[1].pane_id.clone();
        st.toggle_agent_dormant();
        assert!(st.is_pane_dormant(&id));
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, id);
        st.toggle_agent_dormant();
        assert!(!st.is_pane_dormant(&id));
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, id);
    }

    fn at_since(since: i64) -> impl Fn(&str, AgentState) -> AgentPane {
        move |id, state| AgentPane { since, ..pane(id, state) }
    }

    #[test]
    fn park_ends_when_agent_state_changes() {
        let mut st = two_sessions(vec![at_since(100)("%1", AgentState::Waiting)], vec![]);
        st.agent_cursor = 0;
        st.toggle_agent_dormant();
        assert!(st.is_pane_dormant("%1"));
        st.refresh_agents([("@1".to_string(), vec![at_since(200)("%1", AgentState::Done)])].into_iter().collect());
        assert!(!st.is_pane_dormant("%1"));
        let mut out = Config::default();
        st.apply_to_config(&mut out);
        assert!(out.dormant_panes.is_empty());
    }

    #[test]
    fn park_survives_refresh_with_same_since() {
        let mut st = two_sessions(vec![at_since(100)("%1", AgentState::Waiting)], vec![]);
        st.toggle_agent_dormant();
        st.refresh_agents([("@1".to_string(), vec![at_since(100)("%1", AgentState::Waiting)])].into_iter().collect());
        assert!(st.is_pane_dormant("%1"));
        let mut out = Config::default();
        st.apply_to_config(&mut out);
        assert_eq!(out.dormant_panes.len(), 1);
        assert_eq!(out.dormant_panes[0].since, 100);
    }

    #[test]
    fn park_kept_while_agent_not_reporting() {
        let mut st = two_sessions(vec![at_since(100)("%1", AgentState::Waiting)], vec![]);
        st.toggle_agent_dormant();
        st.refresh_agents(Default::default());
        assert!(st.is_pane_dormant("%1"));
        st.refresh_agents([("@1".to_string(), vec![at_since(100)("%1", AgentState::Waiting)])].into_iter().collect());
        assert!(st.is_pane_dormant("%1"));
    }

    #[test]
    fn second_d_wakes_whatever_keeps_the_agent_parked() {
        for (session, window, warning) in [
            (true, false, "d again to wake session 'a' and unpark · Esc cancels"),
            (false, true, "d again to wake window a:3 and unpark · Esc cancels"),
            (true, true, "d again to wake session 'a' and window a:3 and unpark · Esc cancels"),
        ] {
            let mut st = mixed();
            st.dormant_panes.insert("%2".into(), 0);
            if session {
                st.dormant.insert("a".into());
            }
            if window {
                st.dormant_windows.insert(("a".into(), 3));
            }
            select(&mut st, "%2");
            st.toggle_agent_dormant();
            assert_eq!(st.pending_park_warning(), Some(warning));
            assert!(st.is_pane_dormant("%2") && !st.dirty, "the first press only arms");
            st.toggle_agent_dormant();
            assert!(st.agent_rows().iter().all(|r| !r.dormant), "{warning}");
            assert!(st.dirty);
            assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%2");
        }
    }

    #[test]
    fn hidden_agent_count_covers_every_way_focus_mode_hides_an_agent() {
        let mut st = mixed();
        st.dormant.insert("a".into());
        st.dormant_panes.insert("%3".into(), 0);
        assert_eq!(st.hidden_agent_count(), 0, "nothing is hidden outside focus mode");
        st.toggle_focus_mode();
        assert_eq!(st.hidden_agent_count(), 3);
        st.pinned_panes.push("%1".into());
        assert_eq!(st.hidden_agent_count(), 2, "pinned agents stay listed");
        st.dormant.clear();
        st.dormant_windows.insert(("b".into(), 0));
        assert_eq!(st.hidden_agent_count(), 2, "an agent hidden twice counts once");
        st.toggle_agent_hide_working();
        assert_eq!(st.hidden_agent_count(), 2, "hiding working agents is not focus mode");
    }

    #[test]
    fn focus_mode_hides_dormant_windows_agents() {
        let mut st = mixed();
        st.dormant_windows.insert(("b".into(), 0));
        st.focus_mode = true;
        assert_eq!(st.agent_rows().len(), 2);
    }

    #[test]
    fn newest_in_state_sorts_first_by_default_and_unknown_start_goes_last() {
        let at = |id, since| AgentPane { since, ..pane(id, AgentState::Waiting) };
        let mut st = two_sessions(vec![at("%1", 0), at("%2", 200)], vec![at("%3", 100)]);
        let ids = |st: &PickerState| st.agent_rows().into_iter().map(|r| r.pane_id).collect::<Vec<_>>();
        assert_eq!(ids(&st), ["%2", "%3", "%1"]);
        st.toggle_agent_sort();
        assert_eq!(ids(&st), ["%3", "%2", "%1"]);
    }

    #[test]
    fn flat_layout_ignores_state_and_sorts_by_time() {
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        let mut st = two_sessions(vec![at("%1", AgentState::Working, 300), at("%2", AgentState::Waiting, 100)], vec![at("%3", AgentState::Done, 200)]);
        let ids = |st: &PickerState| st.agent_rows().into_iter().map(|r| r.pane_id).collect::<Vec<_>>();
        assert_eq!(ids(&st), ["%2", "%3", "%1"]);
        st.agents_layout = AgentLayout::Flat;
        assert_eq!(ids(&st), ["%1", "%3", "%2"]);
    }

    #[test]
    fn toggles_keep_the_selected_agent_selected_and_mark_dirty() {
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        let mut st = two_sessions(vec![at("%1", AgentState::Working, 300), at("%2", AgentState::Waiting, 100)], vec![at("%3", AgentState::Done, 200)]);
        st.enter_agents();
        st.agent_move(2);
        st.toggle_agent_layout();
        st.toggle_agent_layout();
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%1");
        st.toggle_agent_sort();
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%1");
        assert!(st.dirty);
    }

    #[test]
    fn toggling_the_layout_cycles_states_attention_flat_groups() {
        let mut st = mixed();
        let seen: Vec<_> = (0..4).map(|_| { st.toggle_agent_layout(); st.agents_layout }).collect();
        assert_eq!(seen, [AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups, AgentLayout::States]);
    }

    #[test]
    fn groups_layout_sorts_by_group_order_then_time() {
        let sessions = ["a", "b", "c"].iter().enumerate().map(|(i, name)| {
            let mut sess = s(name, 1, i as i64);
            sess.windows = vec![crate::model::Window { id: format!("@{name}"), index: 0, name: "w".into(), active: false }];
            sess
        }).collect();
        let group = |name: &str, member: &str| Group { name: name.into(), members: vec![member.into()], ..Default::default() };
        let cfg = Config {
            groups: vec![group("G1", "b"), group("G2", "a"), Group { name: "IN".into(), inbox: true, ..Default::default() }],
            ..Default::default()
        };
        let mut st = PickerState::build(sessions, &cfg);
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        st.set_agents([
            ("@a".to_string(), vec![at("%a1", AgentState::Waiting, 500), at("%a2", AgentState::Working, 800)]),
            ("@b".to_string(), vec![at("%b1", AgentState::Working, 100), at("%b2", AgentState::Done, 50), at("%b3", AgentState::Waiting, 70)]),
            ("@c".to_string(), vec![at("%c1", AgentState::Waiting, 900)]),
        ].into_iter().collect());
        st.agents_layout = AgentLayout::Groups;
        assert_eq!(row_ids(&st), ["%b1", "%b3", "%b2", "%a2", "%a1", "%c1"]);
    }

    #[test]
    fn sort_layout_and_hide_working_persist_through_config() {
        let mut st = mixed();
        st.toggle_agent_sort();
        st.agents_layout = AgentLayout::Flat;
        st.toggle_agent_hide_working();
        let mut cfg = Config::default();
        st.apply_to_config(&mut cfg);
        let reloaded = PickerState::build(vec![s("a", 1, 1)], &cfg);
        assert!(reloaded.agents_oldest_first && reloaded.agents_layout == AgentLayout::Flat && reloaded.agents_hide_working);
    }

    #[test]
    fn refresh_resorts_and_keeps_the_selected_agent_without_marking_dirty() {
        let mut st = mixed();
        st.enter_agents();
        st.agent_move(3);
        assert_eq!(st.agent_rows()[st.agent_cursor()].pane_id, "%1");
        st.dirty = false;
        st.refresh_agents(
            [("@1".to_string(), vec![pane("%1", AgentState::Waiting), pane("%2", AgentState::Working)]), ("@2".to_string(), vec![pane("%3", AgentState::Waiting)])]
                .into_iter()
                .collect(),
        );
        let ids: Vec<String> = st.agent_rows().into_iter().map(|r| r.pane_id).collect();
        assert_eq!(ids, ["%1", "%3", "%2"]);
        assert_eq!(st.agent_cursor(), 0);
        assert!(!st.dirty, "a refresh changes no config");
    }

    #[test]
    fn hide_working_drops_working_rows_and_keeps_the_cursor_in_range() {
        let at = |id, state, since| AgentPane { since, ..pane(id, state) };
        let mut st = two_sessions(vec![at("%1", AgentState::Working, 300), at("%2", AgentState::Waiting, 100)], vec![at("%3", AgentState::Done, 200)]);
        let ids = |st: &PickerState| st.agent_rows().into_iter().map(|r| r.pane_id).collect::<Vec<_>>();
        st.enter_agents();
        st.agent_move(2);
        st.toggle_agent_hide_working();
        assert_eq!(ids(&st), ["%2", "%3"]);
        assert_eq!(st.agent_cursor(), 1);
        st.toggle_agent_hide_working();
        assert_eq!(ids(&st), ["%2", "%3", "%1"]);
    }

    #[test]
    fn move_wraps_at_edges() {
        let mut st = mixed();
        st.enter_agents();
        st.agent_move(-1);
        assert_eq!(st.agent_cursor(), 3);
        st.agent_move(1);
        assert_eq!(st.agent_cursor(), 0);
    }

    #[test]
    fn enter_and_exit_switch_mode() {
        let mut st = mixed();
        st.enter_agents();
        assert_eq!(st.mode, Mode::Agents);
        st.exit_agents();
        assert_eq!(st.mode, Mode::Picker);
    }

    #[test]
    fn selected_and_numbered_actions_switch_pane() {
        let mut st = mixed();
        st.enter_agents();
        st.agent_move(1);
        assert_eq!(st.agent_selected_action(), Some(Action::SwitchPane("b".into(), 0, "%3".into())));
        assert_eq!(st.action_for_agent_number(1), Some(Action::SwitchPane("a".into(), 3, "%2".into())));
        assert_eq!(st.action_for_agent_number(4), Some(Action::SwitchPane("a".into(), 3, "%1".into())));
        assert_eq!(st.action_for_agent_number(5), None);
    }

    #[test]
    fn number_zero_and_past_twenty_are_none() {
        let st = mixed();
        assert_eq!(st.action_for_agent_number(0), None);
        assert_eq!(st.action_for_agent_number(21), None);
    }

    #[test]
    fn empty_state_has_no_rows_or_actions() {
        let mut st = two_sessions(vec![], vec![]);
        assert!(st.agent_rows().is_empty());
        st.agent_move(1);
        assert_eq!(st.agent_selected_action(), None);
        assert_eq!(st.action_for_agent_number(1), None);
    }

    fn titled(id: &str, title: &str) -> AgentPane {
        AgentPane { title: title.into(), ..pane(id, AgentState::Waiting) }
    }

    fn search(st: &mut PickerState, query: &str) {
        st.enter_agents();
        st.enter_agent_search();
        query.chars().for_each(|c| st.search_push(c));
    }

    fn selected(st: &PickerState) -> String {
        st.agent_rows()[st.agent_cursor].pane_id.clone()
    }

    #[test]
    fn agent_search_matches_titles_and_session_names() {
        let mut st = two_sessions(vec![titled("%1", "fix-login")], vec![titled("%2", "docs"), titled("%3", "tests")]);
        search(&mut st, "login");
        assert_eq!(row_ids(&st), ["%1"]);
        st.search_clear();
        st.search_push('b');
        assert_eq!(row_ids(&st), ["%2", "%3"]);
    }

    #[test]
    fn agent_search_ranks_by_score_over_state_and_pin() {
        let scattered = AgentPane { title: "a-pretty-big-input".into(), ..pane("%1", AgentState::Waiting) };
        let prefix = AgentPane { title: "api-gateway".into(), ..pane("%2", AgentState::Working) };
        let mut st = two_sessions(vec![scattered, prefix], vec![]);
        pin(&mut st, "%1");
        assert_eq!(row_ids(&st), ["%1", "%2"]);
        search(&mut st, "api");
        assert_eq!(row_ids(&st), ["%2", "%1"]);
    }

    #[test]
    fn agent_search_ignores_paths() {
        let mut st = two_sessions(vec![AgentPane { path: "/zzz".into(), ..titled("%1", "docs") }], vec![]);
        search(&mut st, "zzz");
        assert!(st.agent_rows().is_empty());
    }

    #[test]
    fn agent_search_skips_agents_the_view_hides() {
        let mut st = two_sessions(vec![AgentPane { title: "busy".into(), ..pane("%1", AgentState::Working) }], vec![titled("%2", "parked")]);
        st.toggle_agent_hide_working();
        search(&mut st, "busy");
        assert!(st.agent_rows().is_empty());
        st.dormant.insert("b".into());
        st.toggle_focus_mode();
        search(&mut st, "parked");
        assert!(st.agent_rows().is_empty());
    }

    #[test]
    fn agent_search_edit_selects_the_top_hit() {
        let mut st = two_sessions(vec![titled("%1", "alpha")], vec![titled("%2", "beta")]);
        st.enter_agents();
        st.agent_move(1);
        st.enter_agent_search();
        assert_eq!(selected(&st), "%2", "entering keeps the selection");
        st.search_push('a');
        assert_eq!(st.agent_cursor, 0);
        st.search_clear();
        st.agent_move(1);
        st.search_push('b');
        assert_eq!(st.agent_cursor, 0);
        assert_eq!(st.agent_selected_action(), Some(Action::SwitchPane("b".into(), 0, "%2".into())));
        st.search_push('z');
        assert_eq!(st.agent_selected_action(), None);
    }

    #[test]
    fn agent_search_exit_keeps_the_hit_selected() {
        let mut st = two_sessions(vec![titled("%1", "alpha")], vec![titled("%2", "beta")]);
        search(&mut st, "beta");
        st.exit_agent_search();
        assert!(st.mode == Mode::Agents && !st.agent_searching() && st.query.is_empty());
        assert_eq!(row_ids(&st), ["%1", "%2"]);
        assert_eq!(selected(&st), "%2");
    }

    #[test]
    fn agent_search_exit_after_no_hits_lands_on_a_row() {
        let mut st = mixed();
        search(&mut st, "zzz");
        st.exit_agent_search();
        assert!(st.agent_cursor < st.agent_rows().len());
    }

    #[test]
    fn agent_search_left_untyped_keeps_the_selection() {
        let mut st = mixed();
        st.enter_agents();
        st.agent_move(2);
        let before = selected(&st);
        st.enter_agent_search();
        st.exit_agent_search();
        assert_eq!(selected(&st), before);
    }

    #[test]
    fn agent_search_refresh_follows_the_selected_pane_or_clamps() {
        let mut st = two_sessions(vec![titled("%1", "a-pretty-big-input")], vec![]);
        search(&mut st, "api");
        let agents = vec![titled("%1", "a-pretty-big-input"), titled("%2", "api-gateway")];
        st.refresh_agents([("@1".to_string(), agents)].into_iter().collect());
        assert_eq!(row_ids(&st), ["%2", "%1"]);
        assert_eq!(selected(&st), "%1");
        st.refresh_agents([("@1".to_string(), vec![titled("%2", "api-gateway")])].into_iter().collect());
        assert_eq!(selected(&st), "%2");
    }

    #[test]
    fn agent_search_never_marks_dirty() {
        let mut st = mixed();
        search(&mut st, "wa");
        st.search_backspace();
        st.search_delete_word();
        st.agent_move(1);
        st.exit_agent_search();
        assert!(!st.dirty);
    }

    #[test]
    fn agent_search_query_does_not_leak_into_session_search() {
        let mut st = mixed();
        search(&mut st, "wa");
        st.exit_agent_search();
        st.exit_agents();
        st.enter_search();
        assert!(st.query.is_empty() && !st.agent_searching());
    }
}
