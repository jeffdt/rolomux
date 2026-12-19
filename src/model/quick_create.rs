//! `⇧N` quick-create: naming a brand-new group at session altitude,
//! positioned directly below the group the cursor's session currently
//! belongs to. Holds the in-flight buffer edit (`self.quick_create_edit`)
//! and, on commit, creates the group empty and offers to name its first
//! session. `b` on a session reuses the same prompt to break that session
//! out into the new group instead. Mirrors
//! `rename.rs`'s buffer-editing shape; unlike a rename, there is no
//! existing name to seed the buffer with, so `start_quick_create` always
//! begins it empty.

use super::PickerState;

impl PickerState {
    /// Whether a `⇧N` quick-create is currently in progress.
    pub fn quick_creating(&self) -> bool {
        self.quick_create_edit.is_some()
    }

    /// The in-flight quick-create buffer, if one is in progress.
    pub fn quick_create_buffer(&self) -> Option<&str> {
        self.quick_create_edit.as_deref()
    }

    /// Begin naming a new empty group positioned below the group of whatever row the
    /// cursor is on (a window row acts on its parent session). A no-op if
    /// the cursor addresses no row.
    pub fn start_quick_create(&mut self) {
        if self.cursor_session_name().is_some() {
            self.quick_create_edit = Some(String::new());
        }
    }

    /// Push a character onto the in-flight quick-create buffer.
    pub fn quick_create_push(&mut self, c: char) {
        if let Some(buf) = self.quick_create_edit.as_mut() { buf.push(c); }
    }

    /// Remove the last character from the in-flight quick-create buffer.
    pub fn quick_create_backspace(&mut self) {
        if let Some(buf) = self.quick_create_edit.as_mut() { buf.pop(); }
    }

    /// Delete the trailing word from the in-flight quick-create buffer (Ctrl-W convention).
    pub fn quick_create_delete_word(&mut self) {
        if let Some(buf) = self.quick_create_edit.as_mut() {
            let trimmed = buf.trim_end_matches(char::is_whitespace);
            let cut = trimmed.trim_end_matches(|c: char| !c.is_whitespace());
            buf.truncate(cut.len());
        }
    }

    /// Clear the entire in-flight quick-create buffer (Ctrl-U convention).
    pub fn quick_create_clear(&mut self) {
        if let Some(buf) = self.quick_create_edit.as_mut() { buf.clear(); }
    }

    /// `b` on a session row: begin naming a new group, placed where `⇧N`
    /// would put one, that the session will move into. A no-op off a
    /// session row.
    pub fn start_group_break_out(&mut self) {
        if matches!(self.visible_rows().get(self.cursor), Some(super::Row::Session(_))) {
            self.start_quick_create();
            self.quick_create_carries_session = true;
        }
    }

    /// The session an in-flight `b` group break-out will move, if any.
    pub fn group_break_out_session(&self) -> Option<String> {
        if self.quick_creating() && self.quick_create_carries_session { self.cursor_session_name() } else { None }
    }

    /// Cancel the in-flight quick-create, discarding the buffer.
    pub fn cancel_quick_create(&mut self) {
        self.quick_create_edit = None;
        self.quick_create_carries_session = false;
    }

    /// Consume the in-flight quick-create buffer and, if it names a real
    /// group (non-empty after trimming), create an empty group named from
    /// it immediately below the cursor's session's current group, colored
    /// per the current `new_group_color_policy` (same policy `group_new`
    /// applies, via the shared `new_group_color` helper). A `⇧N` group
    /// starts empty and opens the session-create prompt for its optional
    /// first session; a `b` break-out moves the cursor's session into it
    /// instead. Returns `true` iff a group was created.
    /// A trimmed-empty buffer is a cancel: returns `false`, nothing
    /// created, matching `group_commit_rename`'s empty-name guard (and,
    /// like it, no duplicate-name guard either -- duplicates are allowed).
    pub fn commit_quick_create(&mut self) -> bool {
        let buf = match self.quick_create_edit.take() { Some(b) => b, None => return false };
        let carries = std::mem::take(&mut self.quick_create_carries_session);
        let name = buf.trim().to_string();
        if name.is_empty() {
            return false;
        }
        let Some(session_name) = self.cursor_session_name() else { return false };
        let Some(old_gi) = self.group_index_of(&session_name) else { return false };
        let color = self.new_group_color();
        let index = self.insert_group_below(old_gi);
        self.groups[index].name = name;
        self.groups[index].color = color;
        if carries {
            for g in &mut self.groups {
                g.members.retain(|m| m != &session_name);
            }
            self.groups[index].members = vec![session_name.clone()];
        }
        super::ensure_inbox_last(&mut self.groups);
        self.focus_session(&session_name);
        self.dirty = true;
        if !carries {
            self.start_create_in_group(index);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::model::*;
    use crate::model::test_support::*;
    use crate::store::Config;

    #[test]
    fn quick_create_push_backspace_and_clear() {
        let sessions = vec![s("alpha", 1, 1)];
        let cfg = Config::default();
        let mut st = PickerState::build(sessions, &cfg);
        st.start_quick_create();
        assert!(st.quick_creating());
        assert_eq!(st.quick_create_buffer(), Some(""));
        for c in "beta".chars() { st.quick_create_push(c); }
        assert_eq!(st.quick_create_buffer(), Some("beta"));
        st.quick_create_backspace();
        assert_eq!(st.quick_create_buffer(), Some("bet"));
        st.quick_create_clear();
        assert_eq!(st.quick_create_buffer(), Some(""));
    }

    #[test]
    fn quick_create_delete_word_removes_trailing_word() {
        let sessions = vec![s("alpha", 1, 1)];
        let cfg = Config::default();
        let mut st = PickerState::build(sessions, &cfg);
        st.start_quick_create();
        for c in "foo bar".chars() { st.quick_create_push(c); }
        st.quick_create_delete_word();
        assert_eq!(st.quick_create_buffer(), Some("foo "));
    }

    #[test]
    fn cancel_quick_create_discards_buffer_without_changing_anything() {
        let sessions = vec![s("alpha", 1, 1)];
        let cfg = Config::default();
        let mut st = PickerState::build(sessions, &cfg);
        st.start_quick_create();
        st.quick_create_push('x');
        st.cancel_quick_create();
        assert!(!st.quick_creating());
        assert_eq!(st.quick_create_buffer(), None);
    }

    #[test]
    fn start_quick_create_is_a_noop_with_no_row_under_the_cursor() {
        let cfg = Config::default();
        let mut st = PickerState::build(Vec::new(), &cfg);
        st.start_quick_create();
        assert!(!st.quick_creating(), "no row under the cursor, nothing to name a group below");
    }

    #[test]
    fn commit_creates_empty_group_below_the_cursor_sessions_group() {
        // grouped_state: G1=[a], G2=[b], INBOX=[c] (synthesized last)
        let mut st = grouped_state();
        st.focus_session("b"); // explicit member of G2
        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        assert_eq!(
            st.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec!["G1", "G2", "NEW", "INBOX"],
            "NEW lands directly below G2, b's group"
        );
        assert_eq!(st.groups[2].members, Vec::<String>::new(), "NEW starts empty, nothing moved into it");
        assert_eq!(st.groups[1].members, vec!["b".to_string()], "b stays put in its original group");
        assert!(st.dirty);
        assert_eq!(st.cursor_session_name().as_deref(), Some("b"), "cursor stays on the untouched session");
    }

    #[test]
    fn commit_leaves_all_members_of_the_old_group_untouched() {
        // state_with_two_groups: G1=[a, b], G2=[c]; d, e fall back to the inbox.
        let mut st = state_with_two_groups();
        st.focus_session("a"); // explicit member of G1, alongside sibling "b"
        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        assert_eq!(
            st.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec!["G1", "NEW", "G2", "INBOX"],
            "NEW lands directly below G1, a's group"
        );
        assert_eq!(st.groups[1].members, Vec::<String>::new(), "NEW starts empty");
        assert_eq!(
            st.groups[0].members,
            vec!["a".to_string(), "b".to_string()],
            "both a and its sibling b stay in G1, neither dropped nor moved"
        );
    }

    #[test]
    fn commit_from_window_row_acts_on_parent_session() {
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c]
        st.focus_session("b");
        st.expand();
        st.move_cursor(1); // onto b's window row
        assert!(matches!(st.visible_rows()[st.cursor], Row::Window(_, _)), "precondition: cursor is on a window row");

        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        assert_eq!(st.groups[2].name, "NEW", "acted on b, the window's parent session");
        assert_eq!(st.groups[2].members, Vec::<String>::new(), "NEW starts empty");
        assert_eq!(st.groups[1].members, vec!["b".to_string()], "b stays in its original group");
    }

    #[test]
    fn empty_commit_is_a_cancel() {
        let mut st = grouped_state();
        st.focus_session("a");
        let groups_before = st.groups.clone();

        st.start_quick_create();
        assert!(!st.commit_quick_create(), "empty buffer cancels");
        assert!(!st.quick_creating());
        assert_eq!(st.groups, groups_before, "nothing created");
        assert!(!st.dirty);

        st.start_quick_create();
        st.quick_create_push(' '); // whitespace-only also trims to empty
        assert!(!st.commit_quick_create(), "whitespace-only buffer also cancels");
        assert_eq!(st.groups, groups_before);
        assert!(!st.dirty);
    }

    #[test]
    fn commit_applies_static_color_policy_like_group_new() {
        use crate::model::ColorPolicy;
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c]
        st.new_group_color_policy = ColorPolicy::Static;
        st.static_color = "Magenta".to_string();
        st.focus_session("b");
        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        let new_group = st.groups.iter().find(|g| g.name == "NEW").unwrap();
        assert_eq!(
            new_group.color, "Magenta",
            "quick-create should honor the Static new-group-color policy, same as group_new"
        );
    }

    #[test]
    fn commit_offers_the_new_groups_first_session() {
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c]
        st.focus_session("b");
        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());
        assert_eq!(st.create_stage(), Some(crate::model::CreateStage::SessionName));
        assert_eq!(st.create_end_group(), Some(2), "the session would join NEW");
        st.create_cancel();
        assert_eq!(st.groups[2].name, "NEW", "skipping it keeps the empty group");
    }

    #[test]
    fn b_on_a_session_breaks_it_out_into_a_new_group_below_its_old_one() {
        let mut st = state_with_two_groups(); // G1=[a, b], G2=[c]; d, e in the inbox
        st.focus_session("a");
        st.start_break_out();
        assert_eq!(st.group_break_out_session().as_deref(), Some("a"));
        for c in "SOLO".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        assert_eq!(st.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), vec!["G1", "SOLO", "G2", "INBOX"]);
        assert_eq!(st.groups[1].members, vec!["a".to_string()]);
        assert_eq!(st.groups[0].members, vec!["b".to_string()], "a left its old group");
        assert!(!st.creating(), "it already has its session, so no first-session prompt");
        assert_eq!(st.cursor_session_name().as_deref(), Some("a"));
        assert!(st.group_break_out_session().is_none());
    }

    #[test]
    fn b_on_an_inbox_session_lands_the_new_group_just_above_the_inbox() {
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c] (c is fallback)
        st.focus_session("c");
        st.start_break_out();
        for c in "SOLO".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());
        assert_eq!(st.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), vec!["G1", "G2", "SOLO", "INBOX"]);
        assert_eq!(st.group_index_of("c"), Some(2));
    }

    #[test]
    fn cancelled_b_leaves_the_session_and_a_later_shift_n_starts_empty() {
        let mut st = grouped_state();
        st.focus_session("b");
        st.start_break_out();
        st.cancel_quick_create();
        assert_eq!(st.group_index_of("b"), Some(1));

        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());
        assert!(st.groups[2].members.is_empty(), "plain ⇧N never carries the session");
        assert_eq!(st.group_index_of("b"), Some(1));
    }

    #[test]
    fn commit_from_inbox_session_lands_group_just_above_inbox() {
        let mut st = grouped_state(); // G1=[a], G2=[b], INBOX=[c] (c is fallback, not explicit)
        st.focus_session("c");
        let inbox_idx_before = st.inbox_index().unwrap();
        assert_eq!(st.group_index_of("c"), Some(inbox_idx_before), "precondition: c falls back to the inbox");

        st.start_quick_create();
        for c in "NEW".chars() { st.quick_create_push(c); }
        assert!(st.commit_quick_create());

        assert_eq!(st.groups[inbox_idx_before].name, "NEW", "new group sits where the inbox used to be");
        assert!(st.groups[inbox_idx_before + 1].inbox, "inbox shifted one slot down, still last");
        assert_eq!(st.groups[inbox_idx_before].members, Vec::<String>::new(), "NEW starts empty");
        assert_eq!(
            st.group_index_of("c"), Some(inbox_idx_before + 1),
            "c stays a fallback member of the (shifted) inbox"
        );
    }
}
