//! Two-stage session-create prompt: session name, then optional window
//! name. Holds the in-flight buffers (`self.create_prompt`) and, on final
//! commit, turns them into a `PendingCreate` describing what `main.rs`
//! should ask tmux to create and where the session should land in the
//! group model.

use super::{PickerState, Row};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateStage {
    SessionName,
    WindowName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatePlacement {
    /// `n` at session altitude: joins `group` at `member_index` of its
    /// effective order, immediately below the selected session.
    BelowSelected { group: usize, member_index: usize },
    /// Empty-picker fallback: appended to the end of `group`'s block.
    EndOfGroup { group: usize },
    /// `n` on a window row: a new window in the prompt's session, inserted
    /// directly below window `index`, the way a new session lands below
    /// the selected one. Touches no group membership.
    BelowWindow { index: u32 },
}

/// The existing window a `b` break-out moves into the new session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakOutSource {
    pub session: String,
    pub index: u32,
    pub window_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCreate {
    pub session_name: String,
    pub window_name: Option<String>,
    pub placement: CreatePlacement,
    /// `Some` for a `b` break-out: the new session is built from this
    /// window instead of a fresh one, and `window_name` is unused.
    pub source: Option<BreakOutSource>,
}

/// In-flight two-stage create buffer. `session_buffer` survives stepping
/// back out of the window-name stage (`create_back`), matching the spec's
/// "Esc steps back... buffer preserved".
pub(super) struct CreatePrompt {
    stage: CreateStage,
    session_buffer: String,
    window_buffer: String,
    placement: CreatePlacement,
    source: Option<BreakOutSource>,
}

impl PickerState {
    /// Whether an in-flight create prompt (either stage) is open.
    pub fn creating(&self) -> bool {
        self.create_prompt.is_some()
    }

    /// The current stage of the in-flight create prompt, if any.
    pub fn create_stage(&self) -> Option<CreateStage> {
        self.create_prompt.as_ref().map(|p| p.stage.clone())
    }

    /// The in-flight buffer for whichever stage is currently active.
    pub fn create_buffer(&self) -> Option<&str> {
        self.create_prompt.as_ref().map(|p| match p.stage {
            CreateStage::SessionName => p.session_buffer.as_str(),
            CreateStage::WindowName => p.window_buffer.as_str(),
        })
    }

    /// The session name already committed by advancing past the
    /// session-name stage, trimmed exactly as it will be created. `None`
    /// while the session name is still being typed (or no prompt is open).
    pub fn create_committed_session(&self) -> Option<&str> {
        self.create_prompt
            .as_ref()
            .filter(|p| p.stage == CreateStage::WindowName)
            .map(|p| p.session_buffer.trim())
    }

    /// `n` at session altitude: begin naming a session placed immediately
    /// below the row under the cursor (a window row acts on its parent
    /// session), joining that session's group. With no row at all (an empty
    /// picker), falls back to the end of the inbox.
    pub fn start_create_here(&mut self) {
        let placement = match self.cursor_session_name() {
            Some(name) => {
                let group = self.group_index_of(&name).unwrap_or(0);
                let order = self.effective_order(group);
                let member_index = order.iter().position(|n| n == &name).map_or(order.len(), |i| i + 1);
                CreatePlacement::BelowSelected { group, member_index }
            }
            None => CreatePlacement::EndOfGroup { group: self.inbox_index().unwrap_or(0) },
        };
        self.create_prompt = Some(CreatePrompt {
            stage: CreateStage::SessionName,
            session_buffer: String::new(),
            window_buffer: String::new(),
            placement,
            source: None,
        });
    }

    /// Begin naming a session appended to `group`'s block: the optional
    /// first session offered right after a new group is named.
    pub(super) fn start_create_in_group(&mut self, group: usize) {
        self.create_prompt = Some(CreatePrompt {
            stage: CreateStage::SessionName,
            session_buffer: String::new(),
            window_buffer: String::new(),
            placement: CreatePlacement::EndOfGroup { group },
            source: None,
        });
    }

    /// The group an in-flight session create will be appended to, when it
    /// targets a group's end rather than a spot below a session.
    pub fn create_end_group(&self) -> Option<usize> {
        match self.create_prompt.as_ref()?.placement {
            CreatePlacement::EndOfGroup { group } => Some(group),
            _ => None,
        }
    }

    /// `b` on a window row: begin naming a new session that will be built
    /// from that window, placed exactly where `n` would place a fresh one
    /// (directly below the window's parent session, in its group). On a session
    /// row it breaks out into a new group instead (see
    /// `start_group_break_out`). If the window is its session's only window, moving
    /// it would destroy that session, so instead of opening the prompt this
    /// arms a one-shot footer warning.
    pub fn start_break_out(&mut self) {
        let Some(Row::Window(si, wi)) = self.visible_rows().get(self.cursor).cloned() else {
            self.start_group_break_out();
            return;
        };
        let ordered = self.ordered();
        let sess = ordered[si];
        if sess.windows.len() < 2 {
            self.break_out_blocked = true;
            return;
        }
        let win = &sess.windows[wi];
        let source = BreakOutSource { session: sess.name.clone(), index: win.index, window_name: win.name.clone() };
        self.start_create_here();
        if let Some(p) = self.create_prompt.as_mut() {
            p.source = Some(source);
        }
    }

    /// The window an in-flight `b` break-out prompt will move, if any.
    pub fn break_out_source(&self) -> Option<&BreakOutSource> {
        self.create_prompt.as_ref()?.source.as_ref()
    }

    /// The footer warning after `b` on a session's only window, or `None`.
    pub fn break_out_blocked_warning(&self) -> Option<&'static str> {
        self.break_out_blocked.then_some("Only window in its session \u{b7} r to rename instead")
    }

    /// Drop the one-shot blocked-break-out warning (any other key).
    pub fn clear_break_out_warning(&mut self) {
        self.break_out_blocked = false;
    }

    /// `n` at session altitude: creates at the cursor's own altitude, a
    /// window on a window row and a session on a session row.
    pub fn start_new(&mut self) {
        if self.cursor_on_window() { self.start_create_window() } else { self.start_create_here() }
    }

    /// `⇧N` at session altitude: creates one altitude above `n`, a session
    /// on a window row and a group on a session row.
    pub fn start_new_parent(&mut self) {
        if self.cursor_on_window() { self.start_create_here() } else { self.start_quick_create() }
    }

    fn cursor_on_window(&self) -> bool {
        matches!(self.visible_rows().get(self.cursor), Some(Row::Window(..)))
    }

    /// `n` on a window row: begin naming a new window for that window's
    /// session, landing directly below it. Starts straight in the window-name
    /// stage with the session already committed. A no-op on a session row.
    pub fn start_create_window(&mut self) {
        let Some(Row::Window(si, wi)) = self.visible_rows().get(self.cursor).cloned() else {
            return;
        };
        let sess = self.ordered()[si];
        let (session_buffer, index) = (sess.name.clone(), sess.windows[wi].index);
        self.create_prompt = Some(CreatePrompt {
            stage: CreateStage::WindowName,
            session_buffer,
            window_buffer: String::new(),
            placement: CreatePlacement::BelowWindow { index },
            source: None,
        });
    }

    /// The window an in-flight new-window prompt will land below, as
    /// `(session, index)`, if that's what the open prompt is creating.
    pub fn create_window_target(&self) -> Option<(&str, u32)> {
        let p = self.create_prompt.as_ref()?;
        match p.placement {
            CreatePlacement::BelowWindow { index } => Some((p.session_buffer.as_str(), index)),
            _ => None,
        }
    }

    /// Push a character onto whichever stage's buffer is currently active.
    pub fn create_push(&mut self, c: char) {
        if let Some(p) = self.create_prompt.as_mut() {
            match p.stage {
                CreateStage::SessionName => p.session_buffer.push(c),
                CreateStage::WindowName => p.window_buffer.push(c),
            }
        }
    }

    /// Remove the last character from the active stage's buffer.
    pub fn create_backspace(&mut self) {
        if let Some(p) = self.create_prompt.as_mut() {
            match p.stage {
                CreateStage::SessionName => { p.session_buffer.pop(); }
                CreateStage::WindowName => { p.window_buffer.pop(); }
            }
        }
    }

    /// Delete the trailing word from the active stage's buffer (Ctrl-W convention).
    pub fn create_delete_word(&mut self) {
        if let Some(p) = self.create_prompt.as_mut() {
            let buf = match p.stage {
                CreateStage::SessionName => &mut p.session_buffer,
                CreateStage::WindowName => &mut p.window_buffer,
            };
            let trimmed = buf.trim_end_matches(char::is_whitespace);
            let cut = trimmed.trim_end_matches(|c: char| !c.is_whitespace());
            buf.truncate(cut.len());
        }
    }

    /// Clear the active stage's buffer entirely (Ctrl-U convention).
    pub fn create_clear(&mut self) {
        if let Some(p) = self.create_prompt.as_mut() {
            match p.stage {
                CreateStage::SessionName => p.session_buffer.clear(),
                CreateStage::WindowName => p.window_buffer.clear(),
            }
        }
    }

    /// `Esc` in the session-name stage: abort the whole prompt, discarding
    /// both buffers.
    pub fn create_cancel(&mut self) {
        self.create_prompt = None;
    }

    /// `Esc` in the window-name stage: step back to the session-name stage,
    /// discarding only the partial window-name buffer. A no-op in the
    /// session-name stage. A new-window prompt has no earlier stage, so it
    /// cancels outright.
    pub fn create_back(&mut self) {
        if self.create_window_target().is_some() {
            self.create_prompt = None;
            return;
        }
        if let Some(p) = self.create_prompt.as_mut() {
            if p.stage == CreateStage::WindowName {
                p.stage = CreateStage::SessionName;
                p.window_buffer.clear();
            }
        }
    }

    /// Commit whatever's in the active stage's buffer. In the session-name
    /// stage: an empty (or whitespace-only) name aborts the whole prompt
    /// (returns `None`, mirroring `take_rename_commit`'s empty-name guard);
    /// otherwise advances to the window-name stage (still returns `None`,
    /// prompt stays open). In the window-name stage: always returns
    /// `Some(PendingCreate)` and closes the prompt; an empty buffer yields
    /// `window_name: None` (tmux's own default naming takes over).
    pub fn create_commit(&mut self) -> Option<PendingCreate> {
        let stage = self.create_prompt.as_ref()?.stage.clone();
        match stage {
            CreateStage::SessionName => {
                let p = self.create_prompt.as_mut()?;
                if p.session_buffer.trim().is_empty() {
                    self.create_prompt = None;
                    return None;
                }
                // A break-out's window already has a name, so there is no
                // second stage: the session name alone finishes the prompt.
                if p.source.is_some() {
                    let p = self.create_prompt.take()?;
                    return Some(PendingCreate {
                        session_name: p.session_buffer.trim().to_string(),
                        window_name: None,
                        placement: p.placement,
                        source: p.source,
                    });
                }
                p.stage = CreateStage::WindowName;
                None
            }
            CreateStage::WindowName => {
                let p = self.create_prompt.take()?;
                let session_name = p.session_buffer.trim().to_string();
                let window_name = {
                    let trimmed = p.window_buffer.trim();
                    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
                };
                Some(PendingCreate { session_name, window_name, placement: p.placement, source: None })
            }
        }
    }

    /// Write `done`'s membership into the group model per its placement
    /// (the actual `tmux new-session` call happens before this, in
    /// `main.rs`) and mark state dirty for persistence. Mirrors
    /// `reorder::cross_into_group`'s pattern of freezing a group's full
    /// effective order (persisted members plus any never-touched inbox
    /// fallback) before writing back to `members`, so an insertion next to an
    /// implicit inbox member lands in the right visual spot rather than
    /// ahead of untouched fallback sessions.
    pub fn apply_create(&mut self, done: &PendingCreate) {
        match done.placement {
            CreatePlacement::BelowSelected { group, member_index } => {
                let mut order = self.effective_order(group);
                let idx = member_index.min(order.len());
                order.insert(idx, done.session_name.clone());
                self.groups[group].members = order;
            }
            CreatePlacement::EndOfGroup { group } => {
                let mut order = self.effective_order(group);
                order.push(done.session_name.clone());
                self.groups[group].members = order;
            }
            CreatePlacement::BelowWindow { .. } => return,
        }
        self.dirty = true;
        self.focus_session(&done.session_name);
    }
}

#[cfg(test)]
mod tests {
    use super::{BreakOutSource, CreatePlacement};
    use crate::model::*;
    use crate::model::test_support::*;
    use crate::store::Config;

    /// G1=[a, b]; `a` has windows editor/logs/tests, `b` only one window.
    fn break_out_state() -> PickerState {
        let sessions = vec![
            session_with_windows("a", 1, vec![win_active(0, "editor"), win(1, "logs"), win(2, "tests")]),
            s("b", 1, 2),
        ];
        let cfg = Config {
            groups: vec![Group { name: "G1".into(), members: vec!["a".into(), "b".into()], ..Default::default() }],
            ..Default::default()
        };
        let mut st = PickerState::build(sessions, &cfg);
        st.expand_session("a");
        st.focus_window("a", 1);
        st
    }

    #[test]
    fn b_on_a_window_finishes_in_one_stage_with_the_window_as_source() {
        let mut st = break_out_state();
        st.start_break_out();
        assert!(st.creating());
        assert_eq!(st.break_out_source().map(|s| s.window_name.as_str()), Some("logs"));
        for c in " split ".chars() { st.create_push(c); }
        let pending = st.create_commit().expect("session name alone finishes a break-out");
        assert_eq!(pending.session_name, "split");
        assert_eq!(pending.source, Some(BreakOutSource { session: "a".into(), index: 1, window_name: "logs".into() }));
        assert_eq!(pending.placement, CreatePlacement::BelowSelected { group: 0, member_index: 1 }, "below the source session, in its group");
        assert!(!st.creating());
    }

    #[test]
    fn b_does_nothing_on_a_session_row_and_is_blocked_on_a_sessions_only_window() {
        let mut st = break_out_state();
        st.focus_session("a");
        st.start_break_out();
        assert!(!st.creating());
        assert!(st.break_out_blocked_warning().is_none(), "session rows are a silent no-op");

        st.focus_session("b");
        st.expand();
        st.move_cursor(1);
        assert!(matches!(st.visible_rows()[st.cursor], Row::Window(_, _)), "precondition: on b's only window");
        st.start_break_out();
        assert!(!st.creating(), "no prompt opens");
        assert!(st.break_out_blocked_warning().is_some());
    }

    #[test]
    fn session_name_commit_advances_to_window_stage() {
        let mut st = grouped_state();
        st.focus_session("a");
        st.start_create_here();
        assert!(st.creating());
        assert_eq!(st.create_stage(), Some(CreateStage::SessionName));
        for c in "newsess".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None, "advances, doesn't finish yet");
        assert_eq!(st.create_stage(), Some(CreateStage::WindowName));
        assert_eq!(st.create_buffer(), Some(""));
        assert!(st.creating(), "prompt stays open across the stage advance");
    }

    #[test]
    fn committed_session_name_is_exposed_only_in_window_stage() {
        let mut st = grouped_state();
        st.focus_session("a");
        st.start_create_here();
        for c in " newsess ".chars() { st.create_push(c); }
        assert_eq!(st.create_committed_session(), None, "nothing committed while still naming the session");
        st.create_commit();
        assert_eq!(st.create_committed_session(), Some("newsess"), "trimmed, matching what gets created");
        st.create_back();
        assert_eq!(st.create_committed_session(), None, "stepping back un-commits the session name");
    }

    #[test]
    fn empty_session_name_aborts() {
        let mut st = grouped_state();
        st.focus_session("a");
        st.start_create_here();
        assert_eq!(st.create_commit(), None);
        assert!(!st.creating(), "empty name aborts the whole prompt");

        st.start_create_here();
        st.create_push(' '); // whitespace-only also aborts
        assert_eq!(st.create_commit(), None);
        assert!(!st.creating());
    }

    #[test]
    fn esc_in_window_stage_steps_back_preserving_session_name() {
        let mut st = grouped_state();
        st.focus_session("a");
        st.start_create_here();
        for c in "newsess".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None, "advances to WindowName");
        for c in "logs".chars() { st.create_push(c); }
        st.create_back();
        assert_eq!(st.create_stage(), Some(CreateStage::SessionName));
        assert_eq!(st.create_buffer(), Some("newsess"), "session name buffer preserved");
        assert!(st.creating(), "steps back, doesn't abort");
    }

    #[test]
    fn window_stage_empty_commit_yields_no_window_name() {
        let mut st = grouped_state();
        st.focus_session("a");
        st.start_create_here();
        for c in "newsess".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None);
        let pending = st.create_commit().expect("empty window name still commits");
        assert_eq!(pending.session_name, "newsess");
        assert_eq!(pending.window_name, None);
        assert!(!st.creating());
    }

    #[test]
    fn n_places_below_selected_in_its_group() {
        let mut st = state_with_two_groups(); // G1=[a,b], G2=[c]; residual d,e
        st.focus_session("b");
        st.start_create_here();
        for c in "x".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None);
        let pending = st.create_commit().unwrap();
        assert_eq!(
            pending.placement,
            CreatePlacement::BelowSelected { group: 0, member_index: 2 },
            "lands below b, which sits at index 1 of G1's effective order"
        );
    }

    #[test]
    fn n_from_window_row_uses_parent_session() {
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c]
        st.focus_session("b");
        st.expand();
        st.move_cursor(1); // onto b's window row
        assert!(matches!(st.visible_rows()[st.cursor], Row::Window(_, _)), "precondition: cursor is on a window row");

        st.start_create_here();
        assert!(st.break_out_source().is_none(), "n stays a blank create even on a window row");
        for c in "x".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None);
        let pending = st.create_commit().unwrap();
        assert_eq!(
            pending.placement,
            CreatePlacement::BelowSelected { group: 1, member_index: 1 },
            "acted on b, the window's parent session, in G2"
        );
    }

    #[test]
    fn n_on_empty_picker_falls_back_to_inbox_end() {
        let cfg = Config::default();
        let mut st = PickerState::build(Vec::new(), &cfg);
        let inbox = st.inbox_index().unwrap();

        st.start_create_here();
        for c in "x".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None);
        let pending = st.create_commit().unwrap();
        assert_eq!(pending.placement, CreatePlacement::EndOfGroup { group: inbox });
    }

    #[test]
    fn n_on_a_window_row_names_a_window_below_it_in_one_stage() {
        let mut st = break_out_state(); // cursor on a's window 1 ("logs")
        st.start_create_window();
        assert_eq!(st.create_stage(), Some(CreateStage::WindowName), "skips the session-name stage");
        assert_eq!(st.create_window_target(), Some(("a", 1)));
        for c in "build".chars() { st.create_push(c); }
        let pending = st.create_commit().unwrap();
        assert_eq!(pending.session_name, "a");
        assert_eq!(pending.window_name.as_deref(), Some("build"));
        assert_eq!(pending.placement, CreatePlacement::BelowWindow { index: 1 });
        assert!(!st.creating());

        let groups_before = st.groups.clone();
        st.apply_create(&pending);
        assert_eq!(st.groups, groups_before, "a new window touches no group membership");
        assert!(!st.dirty);
    }

    #[test]
    fn new_window_prompt_is_a_no_op_on_a_session_row_and_esc_cancels_it() {
        let mut st = break_out_state();
        st.focus_session("a");
        st.start_create_window();
        assert!(!st.creating(), "only a window row opens it");

        st.move_cursor(1);
        st.start_create_window();
        st.create_back();
        assert!(!st.creating(), "there is no session stage to step back to");
    }

    #[test]
    fn n_places_below_unlisted_fallback_member_in_the_inbox() {
        // state_with_two_groups: G1=[a,b], G2=[c]; d (created 4) and e
        // (created 5) are never listed in any group's `members` -- they
        // fall back to the auto-appended inbox purely via
        // group_index_of's fallback, oldest-created-first.
        let mut st = state_with_two_groups();
        let inbox = st.inbox_index().unwrap();
        assert_eq!(
            st.group_index_of("d"), Some(inbox),
            "precondition: d is an unlisted inbox fallback member, not an explicit member of any group"
        );

        st.focus_session("d");
        st.start_create_here();
        for c in "newsess".chars() { st.create_push(c); }
        assert_eq!(st.create_commit(), None);
        let pending = st.create_commit().unwrap();
        assert_eq!(
            pending.placement,
            CreatePlacement::BelowSelected { group: inbox, member_index: 1 },
            "d sits at index 0 of the inbox's effective order (d, e)"
        );

        st.apply_create(&pending);
        assert_eq!(
            st.groups[inbox].members,
            vec!["d".to_string(), "newsess".to_string(), "e".to_string()],
            "inserted between the previously-unlisted fallback members d and e, freezing both into members"
        );
    }

    #[test]
    fn end_of_group_appends_after_existing_inbox_overflow() {
        // Same fixture: d, e fall back to the inbox, unfrozen. Appending to
        // the inbox must land the new session after that overflow.
        let mut st = state_with_two_groups();
        let inbox = st.inbox_index().unwrap();
        let pending = PendingCreate {
            session_name: "newsess".into(),
            window_name: None,
            placement: CreatePlacement::EndOfGroup { group: inbox },
            source: None,
        };

        st.apply_create(&pending);
        assert_eq!(
            st.groups[inbox].members,
            vec!["d".to_string(), "e".to_string(), "newsess".to_string()],
            "new session appended after the now-frozen fallback overflow, not before it"
        );
    }

    #[test]
    fn apply_create_inserts_member_at_placement() {
        let mut st = state_with_two_groups(); // G1=[a,b], G2=[c]; residual d,e
        let pending = PendingCreate {
            session_name: "newsess".into(),
            window_name: None,
            placement: CreatePlacement::BelowSelected { group: 0, member_index: 1 },
            source: None,
        };
        st.apply_create(&pending);
        assert_eq!(
            st.groups[0].members,
            vec!["a".to_string(), "newsess".to_string(), "b".to_string()],
            "inserted at member_index 1, between a and b"
        );
        assert!(st.dirty);

        let mut st2 = grouped_state(); // G1=[a], G2=[b], INBOX=[c]
        let pending2 = PendingCreate {
            session_name: "second".into(),
            window_name: Some("logs".into()),
            placement: CreatePlacement::EndOfGroup { group: 1 },
            source: None,
        };
        st2.apply_create(&pending2);
        assert_eq!(st2.groups[1].members, vec!["b".to_string(), "second".to_string()]);
        assert!(st2.dirty);
    }
}
