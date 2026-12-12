//! Move mode: `m` locks a window (or session) and lets the cursor pick a
//! destination session (or group) without moving the locked item.

use super::*;

/// A window locked by `m`, identified by its stable tmux index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovingWindow {
    pub session: String,
    pub index: u32,
    pub name: String,
}

impl PickerState {
    /// `m`: on a window row, lock it and lift the cursor to its session row;
    /// on a session row, lock the session and raise to group altitude.
    pub fn start_move(&mut self) {
        let Some((name, window)) = self.cursor_target() else { return };
        match window {
            Some(index) => {
                let win_name = {
                    let ordered = self.ordered();
                    let sess = ordered.iter().find(|s| s.name == name);
                    sess.and_then(|s| s.windows.iter().find(|w| w.index == index))
                        .map(|w| w.name.clone())
                        .unwrap_or_default()
                };
                self.moving_window = Some(MovingWindow { session: name.clone(), index, name: win_name });
                self.focus_session(&name);
            }
            None => {
                self.moving_session = Some(name);
                self.enter_groups();
            }
        }
    }

    /// The window currently locked for moving, if any.
    pub fn moving_window(&self) -> Option<&MovingWindow> {
        self.moving_window.as_ref()
    }

    /// The session currently locked for moving, if any.
    pub fn moving_session(&self) -> Option<&str> {
        self.moving_session.as_deref()
    }

    /// Abandon move mode, returning the cursor to the locked window, or
    /// descending from group altitude for a locked session.
    pub fn cancel_move(&mut self) {
        if let Some(w) = self.moving_window.take() {
            self.focus_window(&w.session, w.index);
        } else if self.moving_session.take().is_some() {
            self.exit_groups();
        }
    }

    /// Move the cursor to the previous/next session row, skipping window
    /// rows and wrapping at the ends.
    pub fn move_pick_cursor(&mut self, delta: i32) {
        let rows = self.visible_rows();
        let sessions: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Session(_)))
            .map(|(i, _)| i)
            .collect();
        if sessions.is_empty() {
            return;
        }
        let len = sessions.len() as i32;
        let pos = sessions.iter().position(|&i| i >= self.cursor).unwrap_or(0) as i32;
        let next = if sessions[pos as usize] == self.cursor { pos + delta } else if delta < 0 { pos - 1 } else { pos };
        self.cursor = sessions[next.rem_euclid(len) as usize];
    }

    /// The cross-session move that drops the locked window at the end of
    /// `dst`. `None` when nothing is locked, `dst` is the window's own
    /// session, or either session is unknown.
    pub fn plan_window_drop(&self, dst: &str) -> Option<WindowMove> {
        let w = self.moving_window.as_ref()?;
        if w.session == dst {
            return None;
        }
        let ordered = self.ordered();
        let src = ordered.iter().find(|s| s.name == w.session)?;
        let dest = ordered.iter().find(|s| s.name == dst)?;
        Some(WindowMove::CrossSession {
            src_session: src.name.clone(),
            window_index: w.index,
            dst_session: dest.name.clone(),
            dst_anchor_index: dest.windows.last()?.index,
            before: false,
            kills_source: src.windows.len() == 1,
            src_attached: src.attached,
        })
    }

    /// The session under the cursor, the drop target in window move mode.
    pub fn move_target_session(&self) -> Option<String> {
        self.cursor_session_name()
    }

    /// Leave search and snap the cursor to a session row, since move-pick
    /// only lands on sessions.
    pub fn exit_search_to_move_pick(&mut self) {
        self.clear_pending_window_move();
        let name = self.search_cursor_name();
        self.exit_search();
        if let Some(name) = name {
            self.focus_session(&name);
        }
    }

    /// Drop the locked session at the end of the group under the group
    /// cursor and return to session altitude on it. Dropping into its own
    /// group cancels instead.
    pub fn drop_session_into_group(&mut self) {
        let Some(name) = self.moving_session.clone() else { return };
        let Some(src_gi) = self.group_index_of(&name) else {
            self.cancel_move();
            return;
        };
        if src_gi == self.group_cursor {
            self.cancel_move();
            return;
        }
        self.cross_into_group(src_gi, self.group_cursor, &name, true);
        self.moving_session = None;
        self.altitude_origin = None;
        self.mode = Mode::Picker;
        self.focus_session(&name);
    }
}

#[cfg(test)]
mod tests {
    use crate::model::test_support::*;
    use crate::model::*;
    use crate::store::Config;

    fn two_sessions() -> PickerState {
        let sessions = vec![
            session_with_windows("work", 1, vec![win(0, "a"), win(1, "b")]),
            session_with_windows("solo", 2, vec![win(4, "only")]),
        ];
        let cfg = Config {
            groups: vec![Group {
                name: "ONLY".into(),
                members: vec!["work".into(), "solo".into()],
                inbox: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        PickerState::build(sessions, &cfg)
    }

    fn on_window(st: &mut PickerState, session: &str, index: u32) {
        st.focus_session(session);
        st.expand_session(session);
        st.focus_window(session, index);
    }

    #[test]
    fn start_move_on_window_locks_it_and_lifts_cursor_to_its_session() {
        let mut st = two_sessions();
        on_window(&mut st, "work", 1);
        st.start_move();
        assert_eq!(
            st.moving_window(),
            Some(&MovingWindow { session: "work".into(), index: 1, name: "b".into() })
        );
        assert!(matches!(st.visible_rows()[st.cursor], Row::Session(_)));
        assert_eq!(st.cursor_session_name().as_deref(), Some("work"));
    }

    #[test]
    fn start_move_on_session_raises_to_group_altitude() {
        let mut st = two_sessions();
        st.focus_session("work");
        st.start_move();
        assert_eq!(st.mode, Mode::Groups);
        assert_eq!(st.moving_session(), Some("work"));
    }

    #[test]
    fn start_move_on_empty_picker_is_a_noop() {
        let mut st = PickerState::build(vec![], &Config::default());
        st.start_move();
        assert!(st.moving_window().is_none());
        assert!(st.moving_session().is_none());
        assert_eq!(st.mode, Mode::Picker);
    }

    #[test]
    fn move_pick_cursor_skips_window_rows_and_wraps() {
        let mut st = two_sessions();
        st.focus_session("work");
        st.expand_session("work");
        let mut seen = vec![];
        for _ in 0..3 {
            st.move_pick_cursor(1);
            assert!(matches!(st.visible_rows()[st.cursor], Row::Session(_)));
            seen.push(st.cursor_session_name().unwrap());
        }
        assert_eq!(seen, vec!["solo", "work", "solo"]);
        st.move_pick_cursor(-1);
        assert_eq!(st.cursor_session_name().as_deref(), Some("work"));
    }

    #[test]
    fn plan_window_drop_lands_after_the_targets_last_window() {
        let mut st = two_sessions();
        on_window(&mut st, "work", 0);
        st.start_move();
        assert_eq!(
            st.plan_window_drop("solo"),
            Some(WindowMove::CrossSession {
                src_session: "work".into(),
                window_index: 0,
                dst_session: "solo".into(),
                dst_anchor_index: 4,
                before: false,
                kills_source: false,
                src_attached: false,
            })
        );
    }

    #[test]
    fn plan_window_drop_onto_own_session_is_none() {
        let mut st = two_sessions();
        on_window(&mut st, "work", 0);
        st.start_move();
        assert_eq!(st.plan_window_drop("work"), None);
    }

    #[test]
    fn plan_window_drop_flags_kills_source_for_a_single_window_session() {
        let mut st = two_sessions();
        on_window(&mut st, "solo", 4);
        st.start_move();
        assert!(matches!(
            st.plan_window_drop("work"),
            Some(WindowMove::CrossSession { kills_source: true, dst_anchor_index: 1, .. })
        ));
    }

    #[test]
    fn session_name_for_number_skips_hidden_dormant_sessions() {
        let sessions = vec![s("a", 1, 1), s("b", 1, 2), s("c", 1, 3)];
        let cfg = Config {
            dormant: vec!["a".into()],
            focus_mode: true,
            groups: vec![Group {
                name: "ONLY".into(),
                members: vec!["a".into(), "b".into(), "c".into()],
                inbox: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let st = PickerState::build(sessions, &cfg);
        assert_eq!(st.session_name_for_number(2).as_deref(), Some("c"));
        assert_eq!(st.session_name_for_number(1).as_deref(), Some("b"));
        assert_eq!(st.session_name_for_number(0), None);
    }

    #[test]
    fn move_target_session_is_the_session_under_the_cursor() {
        let mut st = two_sessions();
        st.focus_session("solo");
        assert_eq!(st.move_target_session().as_deref(), Some("solo"));
    }

    #[test]
    fn cancel_move_returns_cursor_to_the_locked_window() {
        let mut st = two_sessions();
        on_window(&mut st, "work", 1);
        st.start_move();
        st.cancel_move();
        assert!(st.moving_window().is_none());
        assert!(matches!(st.visible_rows()[st.cursor], Row::Window(_, _)));
        assert_eq!(st.selected_action(), Some(Action::SwitchWindow("work".into(), 1)));
    }

    #[test]
    fn exit_search_to_move_pick_lands_on_a_session_row() {
        let mut st = two_sessions();
        st.enter_search();
        st.search_expand();
        st.search_move(1);
        assert!(matches!(st.search_selected_action(), Some(Action::SwitchWindow(_, _))));
        st.exit_search_to_move_pick();
        assert_eq!(st.mode, Mode::Picker);
        assert!(matches!(st.visible_rows()[st.cursor], Row::Session(_)));
    }

    #[test]
    fn drop_session_into_group_appends_and_returns_to_session_altitude() {
        let mut st = state_with_two_groups();
        st.focus_session("a");
        st.start_move();
        st.group_move_cursor(1);
        st.drop_session_into_group();
        assert_eq!(st.groups[1].members, vec!["c".to_string(), "a".to_string()]);
        assert_eq!(st.groups[0].members, vec!["b".to_string()]);
        assert_eq!(st.mode, Mode::Picker);
        assert_eq!(st.cursor_session_name().as_deref(), Some("a"));
        assert!(st.moving_session().is_none());
        assert!(st.dirty);
    }

    #[test]
    fn drop_session_into_its_own_group_cancels() {
        let mut st = state_with_two_groups();
        st.focus_session("a");
        st.start_move();
        st.drop_session_into_group();
        assert_eq!(st.mode, Mode::Picker);
        assert!(st.moving_session().is_none());
        assert_eq!(st.groups[0].members, vec!["a".to_string(), "b".to_string()]);
        assert!(!st.dirty);
    }
}
