//! Agent-view rendering: every agent pane under the headers of the chosen layout.
//! Shared helpers and palette constants come from the parent `ui` module.

use super::*;
use crate::model::note::{condense, wrap_note};
use crate::model::AgentRow;
use crate::store::AgentLayout;

const MAX_WINDOW_WIDTH: usize = 24;
const MAX_SESSION_WIDTH: usize = 24;
const DETAIL_INDENT: usize = 7;
/// Wide enough that the path reads as its own column, apart from the dim session name.
const PATH_GAP: &str = "   ";


/// A section of the agent list, as its header names it.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Pinned,
    State(AgentState),
    NeedsAttention,
    /// Working and watching agents together: they carry on without you.
    InFlight,
    Stale,
    Dormant,
    /// A picker group, by index into `PickerState::groups`.
    Group(usize),
}

impl Section {
    fn of(row: &AgentRow, state: &PickerState) -> Option<Self> {
        match state.agents_layout {
            _ if row.pinned => Some(Self::Pinned),
            _ if row.dormant => (state.agents_layout != AgentLayout::Flat).then_some(Self::Dormant),
            _ if row.stale => Some(Self::Stale),
            AgentLayout::States => Some(Self::State(row.state)),
            AgentLayout::Attention if matches!(row.state, AgentState::Working | AgentState::Watching) => Some(Self::InFlight),
            AgentLayout::Attention => Some(Self::NeedsAttention),
            AgentLayout::Flat => None,
            AgentLayout::Groups => state.group_index_of(&row.session).map(Self::Group),
        }
    }

    fn title(self, state: &PickerState) -> String {
        let title = match self {
            Self::Group(i) => return group_label(&state.groups[i], true, &state.inbox_icon),
            Self::Pinned => "PINNED",
            Self::State(AgentState::Waiting) => "BLOCKED",
            Self::State(AgentState::Done) => "DONE",
            Self::State(AgentState::Watching) => "WATCHING",
            Self::State(AgentState::Working) => "WORKING",
            Self::NeedsAttention => "NEEDS ATTENTION",
            Self::InFlight => "IN FLIGHT",
            Self::Stale => "STALE",
            Self::Dormant => "DORMANT",
        };
        title.to_string()
    }

    fn color(self, state: &PickerState) -> Color {
        match self {
            Self::Group(i) => group_color(&state.groups[i], i, &state.active_palette),
            Self::Pinned => Color::Cyan,
            Self::State(state) => agent_color(state),
            // Neither blocked red nor done yellow, since it holds both.
            Self::NeedsAttention => Color::Magenta,
            Self::InFlight => agent_color(AgentState::Working),
            Self::Stale | Self::Dormant => Color::DarkGray,
        }
    }
}

/// A section header styled like the tree's group headers: the bold title
/// flush left, then a rule in the section color running to the edge.
fn section_header(section: Section, width: usize, state: &PickerState) -> ListItem<'static> {
    let title = section.title(state);
    let color = section.color(state);
    let rule_len = width.saturating_sub(title.chars().count() + 2);
    ListItem::new(Line::from(vec![
        Span::styled(title, Style::default().fg(color).add_modifier(Modifier::BOLD)),
        Span::raw(" "),
        Span::styled("─".repeat(rule_len), Style::default().fg(color)),
    ]))
}

/// Replaces a leading `home` directory in `path` with `~`.
fn tilde_home(path: &str, home: Option<&str>) -> String {
    match home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
        Some(h) => match path.strip_prefix(h) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
            _ => path.to_string(),
        },
        None => path.to_string(),
    }
}

/// Cuts `text` to at most `max` chars, ending in `…` when it was shortened.
fn truncate_end(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// Time `row` has spent in its state, or empty when the agent never said.
fn state_age(row: &AgentRow) -> String {
    if row.since > 0 { activity_age(row.since) } else { String::new() }
}

/// Which optional leading columns every row reserves.
#[derive(Clone, Copy)]
struct LeadColumns {
    /// The `●` slot marking the window the popup was opened from.
    here: bool,
    /// A spacer after the jump number, so a two-character `⌥N` label is not
    /// jammed against the glyph once rows run past 10.
    wide_numbers: bool,
}

/// The row's session and window names, each capped at its own max width.
fn label_parts(row: &AgentRow) -> (String, String) {
    (truncate_end(&row.session, MAX_SESSION_WIDTH), truncate_end(&row.window_name, MAX_WINDOW_WIDTH))
}

/// Width of the joined `session › window` label, so later columns can align past it.
fn label_len(row: &AgentRow) -> usize {
    let (name, window) = label_parts(row);
    name.chars().count() + 3 + window.chars().count()
}

#[allow(clippy::too_many_arguments)]
/// One agent row: jump number (no cell for it when `number` is `None`), state glyph, the `●` for the
/// window you came from (whose session brightens and whose window name takes
/// the state color), the session dimmed, the agent's window name, path, and the time in state right-aligned at the end.
fn agent_item(row: &AgentRow, number: Option<usize>, selected: bool, lead: LeadColumns, working: &'static str, watching: &'static str, label_width: usize, badge_width: usize, badge_glyph: &str, age_width: usize, width: usize, home: Option<&str>, zero_based: bool) -> ListItem<'static> {
    // Gray like the tree's badge for a dormant agent.
    let color = if row.dormant { Color::DarkGray } else { agent_color(row.state) };
    let label = number.map_or_else(String::new, |n| {
        let label = if n <= 20 { jump_label(n, zero_based) } else { "  ".to_string() };
        if lead.wide_numbers { format!("{label} ") } else { label }
    });
    let (name, window) = label_parts(row);
    let window = format!("{window}{}", " ".repeat(label_width.saturating_sub(label_len(row))));
    let badge_cell = if badge_width == 0 {
        String::new()
    } else if row.background > 0 {
        format!(" {:<badge_width$}", format!("{badge_glyph}{}", row.background))
    } else {
        " ".repeat(badge_width + 1)
    };
    let lead_width = 2 * (1 + lead.here as usize);
    let prefix_width = 1 + label.chars().count() + lead_width + label_width + badge_cell.chars().count() + PATH_GAP.len();
    let age_cell = if age_width == 0 { 0 } else { age_width + 2 };
    let path_room = width.saturating_sub(prefix_width + age_cell);
    let path = truncate_end(&tilde_home(&row.path, home), path_room);
    let (path, age) = if age_cell == 0 { (path, String::new()) } else { (format!("{path:<path_room$}"), format!("  {:>age_width$}", state_age(row))) };
    let dim = secondary(selected);
    let session_style = if row.dormant || row.stale { dormant_session(selected) } else if row.here { Style::default().fg(color).add_modifier(Modifier::BOLD) } else { Style::default() };
    let window_style = session_style;
    let mut spans = vec![Span::styled("│", Style::default().fg(color)), Span::styled(label, dim)];
    let glyph = if row.state == AgentState::Watching && !row.dormant { watching } else { agent_glyph(row.state, working) };
    spans.push(Span::styled(glyph, Style::default().fg(color)));
    spans.push(Span::raw(" "));
    if lead.here {
        spans.push(Span::styled(if row.here { "● " } else { "  " }, Style::default().fg(color)));
    }
    spans.extend([
        Span::styled(name, session_style),
        Span::styled(" › ", dim),
        Span::styled(window, window_style),
        Span::styled(badge_cell, Style::default().fg(color)),
        Span::raw(PATH_GAP),
        Span::styled(path, dim.add_modifier(Modifier::ITALIC)),
        Span::styled(age, dim),
    ]);
    ListItem::new(Line::from(spans))
}

/// The two-line detail block for the selected row: its condensed note under a
/// label in the state color. Blank lines when there is nothing to show.
fn detail_lines(row: Option<&AgentRow>, width: usize) -> Vec<Line<'static>> {
    let Some(row) = row else { return vec![Line::from(""), Line::from("")] };
    let wrapped = wrap_note(&condense(&row.note), width.saturating_sub(DETAIL_INDENT), 2);
    let label = match row.state {
        AgentState::Waiting => "asks",
        AgentState::Done => "said",
        AgentState::Watching => "said",
        AgentState::Working => "you",
    };
    let mut lines = wrapped.into_iter();
    let first = match lines.next() {
        Some(text) => Line::from(vec![Span::styled(format!("{label:<5}  "), Style::default().fg(agent_color(row.state))), Span::raw(text)]),
        None => Line::from(""),
    };
    let second = lines.next().map_or_else(|| Line::from(""), |text| Line::from(format!("{}{text}", " ".repeat(DETAIL_INDENT))));
    vec![first, second]
}

/// The footer hint. Toggle keys name what pressing them does: `f` reads `show`
/// while focus mode hides agents (as in the tree), `s` the other sort order,
/// `g` the layout after this one, `w` whether working agents are hidden or shown, `p` whether
/// the selected agent is pinned. `r` and `q` are left off to fit the card; `r` reloads and `q` quits like `Esc`.
fn agents_footer_hint(state: &PickerState) -> String {
    let focus = if state.focus_mode() { "show" } else { "focus" };
    let sort = if state.agents_oldest_first { "new" } else { "old" };
    let layout = match state.agents_layout {
        AgentLayout::States => "attention",
        AgentLayout::Attention => "flat",
        AgentLayout::Flat => "groups",
        AgentLayout::Groups => "states",
    };
    let working = if state.agents_hide_working { "show" } else { "hide" };
    let pin = match state.agent_rows().get(state.agent_cursor()) {
        Some(row) if row.pinned => "unpin",
        _ => "pin",
    };
    format!("f {focus} · s {sort} · g {layout} · d park · p {pin} · w {working} · a tree")
}

/// Draws the agent view: rows under the layout's headers (or one flat list), plus the footer.
/// While searching, a prompt sits above a flat list without jump numbers.
pub(super) fn draw_agents(frame: &mut Frame, state: &PickerState, inner: Rect) {
    draw_agents_with_home(frame, state, inner, std::env::var("HOME").ok().as_deref());
}

fn draw_agents_with_home(frame: &mut Frame, state: &PickerState, inner: Rect, home: Option<&str>) {
    let searching = state.agent_searching();
    // The blank chunks[2] keeps a full list (working rows sit on its bottom edge) off the detail.
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(searching as u16), Constraint::Min(0), Constraint::Length(1), Constraint::Length(2), Constraint::Length(2)])
        .split(inner);
    let (prompt_area, list_area, detail_area, footer_area) = (chunks[0], chunks[1], chunks[3], chunks[4]);
    if searching {
        frame.render_widget(Paragraph::new(search_prompt_line(state, "search agents: ".to_string())), prompt_area);
    }

    let rows = state.agent_rows();
    let mut items: Vec<ListItem> = Vec::new();
    let mut selected_line: Option<usize> = None;
    if rows.is_empty() && searching {
        items.push(ListItem::new(Line::from(Span::styled("  no matches", Style::default().fg(DIM)))));
    } else if rows.is_empty() {
        let empty: &[&str] = if state.agents_hide_working {
            &[" no blocked or done agents", " working agents are hidden"]
        } else {
            &[" no agents reporting state", " agents appear once their hooks set @rolomux_agent_state (see README)"]
        };
        for &text in empty {
            items.push(ListItem::new(Line::from(Span::styled(text, Style::default().fg(DIM)))));
        }
    } else {
        let label_width = rows.iter().map(label_len).max().unwrap_or(0);
        let badge_width = rows
            .iter()
            .filter(|r| r.background > 0)
            .map(|r| state.background_badge.chars().count() + r.background.to_string().len())
            .max()
            .unwrap_or(0);
        let age_width = rows.iter().map(|r| state_age(r).chars().count()).max().unwrap_or(0);
        let lead = LeadColumns { here: rows.iter().any(|r| r.here), wide_numbers: rows.len() > 10 };
        let mut current: Option<Section> = None;
        let mut working_start: Option<usize> = None;
        for (i, row) in rows.iter().enumerate() {
            let section = if searching { None } else { Section::of(row, state) };
            if section.is_none() && current.take().is_some() {
                items.push(ListItem::new(Line::from("")));
            }
            if let Some(section) = section.filter(|s| current != Some(*s)) {
                if matches!(section, Section::State(AgentState::Working | AgentState::Watching) | Section::InFlight) {
                    working_start.get_or_insert(items.len());
                }
                if current.is_some() {
                    items.push(ListItem::new(Line::from("")));
                }
                current = Some(section);
                items.push(section_header(section, list_area.width as usize, state));
            }
            let selected = i == state.agent_cursor();
            if selected {
                selected_line = Some(items.len());
            }
            let working = if row.dormant { state.working_animation.still } else { state.spinner_frame() };
            items.push(agent_item(row, (!searching).then_some(i + 1), selected, lead, working, state.watching_frame(), label_width, badge_width, &state.background_badge, age_width, list_area.width as usize, home, state.zero_based_jumps));
        }
        // Working agents (and anything parked below them) sit against the bottom edge, leaving the
        // top for agents that need you.
        let gap = (list_area.height as usize).saturating_sub(items.len());
        if let Some(at) = working_start.filter(|_| gap > 0) {
            items.splice(at..at, (0..gap).map(|_| ListItem::new(Line::from(""))));
            selected_line = selected_line.map(|line| if line >= at { line + gap } else { line });
        }
    }
    let list = List::new(items).highlight_style(Style::default().bg(SEL_BG).add_modifier(Modifier::BOLD));
    let mut list_state = ListState::default();
    list_state.select(selected_line);
    frame.render_stateful_widget(list, list_area, &mut list_state);

    frame.render_widget(Paragraph::new(detail_lines(rows.get(state.agent_cursor()), detail_area.width as usize)), detail_area);

    let footer = Paragraph::new(vec![
        footer_rule_line(footer_area.width, state),
        match state.pending_park_warning() {
            Some(warning) => Line::from(Span::styled(warning, Style::default().fg(WARNING).add_modifier(Modifier::BOLD))),
            None if searching => shortcut_hint_line(state, &search_footer_hint(state)),
            None => styled_hint(&agents_footer_hint(state), color_from_name(&state.shortcut_color)),
        },
    ]);
    frame.render_widget(footer, footer_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentPane, Window};
    use crate::store::Config;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::Terminal;

    fn pane(id: &str, state: AgentState, path: &str) -> AgentPane {
        AgentPane { pane_id: id.into(), state, reported_state: state, path: path.into(), background: 0, since: 0, note: String::new(), title: String::new(), pane_index: 0, cron: 0 }
    }

    fn state_with(agents: Vec<(&str, Vec<AgentPane>)>) -> PickerState {
        state_with_active(agents, false)
    }

    /// Like `state_with`; `active` sets whether each session's one window is its active window.
    fn state_with_active(agents: Vec<(&str, Vec<AgentPane>)>, active: bool) -> PickerState {
        let sessions = agents
            .iter()
            .enumerate()
            .map(|(i, (name, _))| Session {
                id: format!("${i}"),
                name: (*name).into(),
                activity: 30,
                created: 1,
                attached: false,
                windows: vec![Window { id: format!("@{i}"), index: 0, name: format!("win-{name}"), active }],
            })
            .collect();
        let mut st = PickerState::build(sessions, &Config { groups: vec![], ..Default::default() });
        st.set_agents(agents.into_iter().enumerate().map(|(i, (_, p))| (format!("@{i}"), p)).collect());
        st.enter_agents();
        st
    }

    fn render(st: &PickerState, home: Option<&str>) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|f| {
                let area = inset(f.area(), POPUP_MARGIN);
                draw_agents_with_home(f, st, area, home);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn text_of(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    /// `line` with every spinner frame shown as `·`, so assertions hold whatever frame rendered.
    fn still(line: &str) -> String {
        line.chars().map(|c| if "✢✳✶✻✽".contains(c) { '·' } else { c }).collect()
    }

    fn row_with(buf: &Buffer, needle: &str) -> u16 {
        text_of(buf).iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("no row with {needle:?}")) as u16
    }

    fn mixed() -> PickerState {
        state_with(vec![
            ("alpha", vec![pane("%1", AgentState::Working, "/w/alpha")]),
            ("beta", vec![pane("%2", AgentState::Waiting, "/home/me/code/beta")]),
            ("gamma", vec![pane("%3", AgentState::Done, "/g")]),
        ])
    }

    /// `mixed`, opened from gamma's window.
    fn mixed_from_gamma() -> PickerState {
        let mut st = state_with_active(vec![
            ("alpha", vec![pane("%1", AgentState::Working, "/w/alpha")]),
            ("beta", vec![pane("%2", AgentState::Waiting, "/home/me/code/beta")]),
            ("gamma", vec![pane("%3", AgentState::Done, "/g")]),
        ], true);
        st.current_session = Some("gamma".into());
        st
    }

    #[test]
    fn headers_appear_in_urgency_order_and_empty_sections_are_hidden() {
        let buf = render(&mixed(), None);
        let (n, d, w) = (row_with(&buf, "BLOCKED"), row_with(&buf, "DONE"), row_with(&buf, "WORKING"));
        assert!(n < d && d < w);
        let st = state_with(vec![("alpha", vec![pane("%1", AgentState::Done, "/a")])]);
        let text = text_of(&render(&st, None)).join("\n");
        assert!(text.contains("DONE") && !text.contains("BLOCKED") && !text.contains("WORKING"));
    }

    #[test]
    fn rows_are_numbered_in_display_order_and_overflow_is_blank() {
        let buf = render(&mixed(), None);
        assert!(text_of(&buf)[row_with(&buf, "beta") as usize].contains("│1 ? beta"));
        assert!(text_of(&buf)[row_with(&buf, "gamma") as usize].contains("│2 ✓ gamma"));
        assert!(still(&text_of(&buf)[row_with(&buf, "alpha") as usize]).contains("│3 · alpha"), "working rows spin");
        let many = state_with((0..21).map(|i| (Box::leak(format!("s{i:02}").into_boxed_str()) as &str, vec![pane("%1", AgentState::Working, "/p")])).collect());
        let buf = render_sized(&many, 40);
        assert!(still(&text_of(&buf)[row_with(&buf, "s08") as usize]).contains("│9  · s08"));
        assert!(still(&text_of(&buf)[row_with(&buf, "s09") as usize]).contains("│0  · s09"));
        assert!(still(&text_of(&buf)[row_with(&buf, "s10") as usize]).contains("│⌥1 · s10"));
        assert!(still(&text_of(&buf)[row_with(&buf, "s19") as usize]).contains("│⌥0 · s19"));
        assert!(still(&text_of(&buf)[row_with(&buf, "s20") as usize]).contains("│   · s20"));
    }

    fn render_sized(st: &PickerState, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
        terminal.draw(|f| draw_agents_with_home(f, st, f.area(), None)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn header_gutter_and_glyph_use_the_state_color() {
        let buf = render(&mixed(), None);
        for (needle, color) in [("BLOCKED", Color::Red), ("DONE", Color::Yellow), ("WORKING", Color::Blue)] {
            let y = row_with(&buf, needle);
            let x = text_of(&buf)[y as usize].chars().position(|c| c == needle.chars().next().unwrap()).unwrap() as u16;
            assert_eq!(buf[(x, y)].fg, color, "{needle} header");
            assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
        }
        let y = row_with(&buf, "gamma");
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "│").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Yellow);
    }

    #[test]
    fn state_glyph_shows_in_every_layout() {
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups] {
            let buf = render(&with_layout(layout), None);
            let y = row_with(&buf, "gamma");
            assert!(text_of(&buf)[y as usize].contains("✓ gamma"), "{layout:?}");
            let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "✓").unwrap();
            assert_eq!(buf[(x, y)].fg, Color::Yellow, "{layout:?}");
        }
    }

    #[test]
    fn window_you_came_from_gets_a_dot_and_its_session_and_window_names_in_its_state_color() {
        let mut st = mixed_from_gamma();
        let buf = render(&st, None);
        let y = row_with(&buf, "gamma");
        let line = &text_of(&buf)[y as usize];
        assert!(line.contains("● gamma › win-gamma"));
        let dot = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "●").unwrap();
        assert_eq!(buf[(dot, y)].fg, Color::Yellow, "the row's state color, not the attached color");
        let at = |needle: &str| line[..line.find(needle).unwrap()].chars().count() as u16;
        assert!(buf[(at("win-gamma"), y)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(at("win-gamma"), y)].fg, Color::Yellow);
        assert_eq!(buf[(at("gamma"), y)].fg, Color::Yellow);
        assert!(buf[(at("gamma"), y)].modifier.contains(Modifier::BOLD));
        let beta_y = row_with(&buf, "beta");
        let beta_line = &text_of(&buf)[beta_y as usize];
        let beta_x = beta_line[..beta_line.find("beta").unwrap()].chars().count() as u16;
        assert_eq!(buf[(beta_x, beta_y)].fg, Color::Reset, "other sessions are white like their windows");
        assert!(text_of(&buf)[row_with(&buf, "beta") as usize].contains("│1 ?   beta"), "other rows reserve the dot slot");
        st.agents_layout = AgentLayout::Flat;
        let buf = render(&st, None);
        assert!(text_of(&buf)[row_with(&buf, "gamma") as usize].contains("✓ ● gamma"));
    }

    #[test]
    fn no_dot_slot_when_the_popup_was_opened_elsewhere() {
        let mut st = mixed_from_gamma();
        st.current_session = Some("elsewhere".into());
        let buf = render(&st, None);
        assert!(text_of(&buf)[row_with(&buf, "beta") as usize].contains("│1 ? beta"));
    }

    #[test]
    fn header_is_flush_left_with_a_rule_in_the_state_color() {
        let buf = render(&mixed(), None);
        let y = row_with(&buf, "DONE");
        let header_x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "D").unwrap();
        let gutter_x = (0..buf.area.width).find(|x| buf[(*x, y + 1)].symbol() == "│" && buf[(*x, y + 1)].fg == Color::Yellow).unwrap();
        assert_eq!(header_x, gutter_x, "header starts in the gutter column");
        assert!(text_of(&buf)[y as usize].contains("DONE ───"));
        assert_eq!(buf[(header_x + 5, y)].fg, Color::Yellow);
    }

    #[test]
    fn session_and_window_join_without_a_gap_while_paths_stay_aligned() {
        let st = state_with(vec![("a", vec![pane("%1", AgentState::Done, "/pa")]), ("longer", vec![pane("%2", AgentState::Done, "/pb")])]);
        let buf = render(&st, None);
        let lines = text_of(&buf);
        let short = &lines[row_with(&buf, "win-a") as usize];
        let long = &lines[row_with(&buf, "win-longer") as usize];
        assert!(short.contains("a › win-a "));
        assert_eq!(short.find("/pa"), long.find("/pb"));
    }

    #[test]
    fn path_is_italic_but_the_age_is_not() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let st = state_with(vec![("alpha", vec![AgentPane { since: 10_000 - 720, ..pane("%1", AgentState::Done, "/pa") }])]);
        let buf = render(&st, None);
        let y = row_with(&buf, "alpha");
        let line = &text_of(&buf)[y as usize];
        let at = |needle: &str| line[..line.find(needle).unwrap()].chars().count() as u16;
        assert!(buf[(at("/pa"), y)].modifier.contains(Modifier::ITALIC));
        assert!(!buf[(at("12m"), y)].modifier.contains(Modifier::ITALIC));
        assert!(!buf[(at("alpha"), y)].modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn path_replaces_home_with_tilde() {
        let buf = render(&mixed(), Some("/home/me"));
        assert!(text_of(&buf)[row_with(&buf, "beta") as usize].contains("~/code/beta"));
        assert_eq!(tilde_home("/home/mex/a", Some("/home/me")), "/home/mex/a");
        assert_eq!(tilde_home("/home/me/x", Some("/home/me/")), "~/x");
    }

    #[test]
    fn paths_align_across_different_window_name_lengths() {
        let st = state_with(vec![
            ("alpha", vec![pane("%1", AgentState::Done, "/pa")]),
            ("beta", vec![pane("%2", AgentState::Done, "/pb")]),
        ]);
        let buf = render(&st, None);
        let text = text_of(&buf);
        let col = |needle: &str| text[row_with(&buf, needle) as usize].find(needle).unwrap();
        assert_eq!(col("/pa"), col("/pb"));
    }

    #[test]
    fn long_path_is_truncated_to_fit() {
        let st = state_with(vec![("alpha", vec![pane("%1", AgentState::Done, &"/x".repeat(60))])]);
        let buf = render(&st, None);
        let line = &text_of(&buf)[row_with(&buf, "alpha") as usize];
        assert!(line.contains('…'));
        assert!(line.trim_end().chars().count() <= 80 - POPUP_MARGIN as usize);
    }

    #[test]
    fn empty_state_shows_two_dim_lines() {
        let st = state_with(vec![("alpha", vec![])]);
        let buf = render(&st, None);
        let y = row_with(&buf, "no agents reporting state");
        assert!(text_of(&buf)[y as usize + 1].contains("agents appear once their hooks set @rolomux_agent_state (see README)"));
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "n").unwrap();
        assert_eq!(buf[(x, y)].fg, DIM);
    }

    #[test]
    fn selected_row_is_highlighted_and_follows_the_cursor() {
        let mut st = mixed();
        let buf = render(&st, None);
        let y = row_with(&buf, "beta");
        assert_eq!(buf[(POPUP_MARGIN + 3, y)].bg, SEL_BG);
        assert_ne!(buf[(POPUP_MARGIN + 3, row_with(&buf, "gamma"))].bg, SEL_BG);
        st.agent_move(1);
        let buf = render(&st, None);
        assert_eq!(buf[(POPUP_MARGIN + 3, row_with(&buf, "gamma"))].bg, SEL_BG);
    }

    #[test]
    fn dormant_agents_dim_and_focus_mode_hides_them_with_footer_status() {
        let mut st = state_with(vec![("alpha", vec![pane("%1", AgentState::Done, "/a")]), ("beta", vec![pane("%2", AgentState::Done, "/b")])]);
        st.focus_session("beta");
        st.toggle_dormant();
        let buf = render(&st, None);
        let y = row_with(&buf, "beta");
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "b").unwrap();
        assert_eq!(buf[(x, y)].fg, DIM);
        st.toggle_focus_mode();
        let text = text_of(&render(&st, None)).join("\n");
        assert!(!text.contains("beta") && text.contains("Focused: 1 agent hidden") && text.contains("f show"));
        assert!(!text.contains("blocked"), "a hidden done agent is not called out");
    }

    #[test]
    fn footer_calls_out_blocked_agents_hidden_by_focus_mode_in_red() {
        let mut st = state_with(vec![("alpha", vec![pane("%1", AgentState::Done, "/a")]), ("beta", vec![pane("%2", AgentState::Waiting, "/b")])]);
        st.focus_session("beta");
        st.toggle_dormant();
        st.toggle_focus_mode();
        let buf = render(&st, None);
        let y = row_with(&buf, "1 blocked");
        assert!(text_of(&buf)[y as usize].contains("Focused: 1 agent hidden · 1 blocked ─"));
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "b" && buf[(*x + 1, y)].symbol() == "l").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Red);
        st.toggle_peek();
        let peeked = text_of(&render(&st, None)).join("\n");
        assert!(!peeked.contains("blocked"), "peeking shows the agent, so no callout");
        assert!(!peeked.contains("Focused"));
    }

    #[test]
    fn blocked_callout_stands_alone_in_the_tree_when_nothing_else_counts_as_hidden() {
        let mut st = state_with(vec![("alpha", vec![pane("%1", AgentState::Waiting, "/a")])]);
        st.expand_session("alpha");
        st.focus_session("alpha");
        st.move_cursor(1);
        st.toggle_dormant();
        st.collapse_session("alpha");
        st.toggle_focus_mode();
        let text = text_of(&render(&st, None)).join("\n");
        assert!(text.contains("─ Focused: 1 agent hidden · 1 blocked ─"));
        st.exit_agents();
        let tree = footer_rule_line(60, &st).to_string();
        assert!(tree.starts_with("─ Focused: 1 blocked ─"), "{tree}");
    }

    #[test]
    fn footer_lists_agent_view_keys() {
        assert_eq!(agents_footer_hint(&mixed()), "f focus · s old · g attention · d park · p pin · w hide · a tree");
    }

    #[test]
    fn footer_names_the_other_sort_layout_and_working_visibility() {
        let mut st = mixed();
        st.toggle_agent_sort();
        st.agents_layout = AgentLayout::Flat;
        st.toggle_agent_hide_working();
        let text = text_of(&render(&st, None)).join("\n");
        assert!(text.contains("s new · g groups · d park · p pin · w show"));
    }

    #[test]
    fn empty_state_says_working_agents_are_hidden() {
        let mut st = state_with(vec![("alpha", vec![pane("%1", AgentState::Working, "/a")])]);
        st.toggle_agent_hide_working();
        let text = text_of(&render(&st, None)).join("\n");
        assert!(text.contains("no blocked or done agents") && text.contains("working agents are hidden"));
    }

    fn with_layout(layout: AgentLayout) -> PickerState {
        let mut st = mixed();
        st.agents_layout = layout;
        st
    }

    fn park_selected(st: &mut PickerState) {
        st.toggle_agent_dormant();
    }

    #[test]
    fn working_section_sits_at_the_bottom_of_the_list() {
        for (layout, title) in [(AgentLayout::States, "WORKING"), (AgentLayout::Attention, "IN FLIGHT")] {
            let mut st = with_layout(layout);
            let buf = render_sized(&st, 20);
            let last_list_row = 20 - 6;
            assert_eq!(row_with(&buf, "alpha"), last_list_row, "{layout:?}");
            assert_eq!(row_with(&buf, title), last_list_row - 1, "{layout:?}");
            st.agent_move(2);
            let buf = render_sized(&st, 20);
            let x = (0..buf.area.width).find(|x| buf[(*x, last_list_row)].symbol() == "a").unwrap();
            assert_eq!(buf[(x, last_list_row)].bg, SEL_BG, "selection follows the row past the gap");
            st.agent_move(-2);
            park_selected(&mut st);
            let buf = render_sized(&st, 20);
            assert!(row_with(&buf, title) < row_with(&buf, "DORMANT"), "{layout:?}");
            assert_eq!(row_with(&buf, "beta"), last_list_row, "parked rows stay below working at the bottom");
        }
    }

    #[test]
    fn flat_layout_stays_top_aligned() {
        let buf = render_sized(&with_layout(AgentLayout::Flat), 20);
        assert!(row_with(&buf, "alpha") < 5);
    }

    #[test]
    fn attention_layout_headers() {
        let text = text_of(&render(&with_layout(AgentLayout::Attention), None)).join("\n");
        assert!(text.contains("NEEDS ATTENTION") && text.contains("IN FLIGHT"));
        assert!(!text.contains("WORKING") && !text.contains("BLOCKED") && !text.contains("DONE"));
        assert!(row_with(&render(&with_layout(AgentLayout::Attention), None), "NEEDS ATTENTION") < row_with(&render(&with_layout(AgentLayout::Attention), None), "IN FLIGHT"));
        let buf = render(&with_layout(AgentLayout::Attention), None);
        let y = row_with(&buf, "NEEDS ATTENTION");
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "N").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Magenta);
    }

    #[test]
    fn dormant_section_header_after_live_sections() {
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Groups] {
            let mut st = with_layout(layout);
            while st.agent_rows()[st.agent_cursor()].pane_id != "%2" {
                st.agent_move(1);
            }
            park_selected(&mut st);
            let buf = render(&st, None);
            let dormant = row_with(&buf, "DORMANT");
            assert!(dormant > row_with(&buf, "alpha"), "{layout:?}");
            let x = (0..buf.area.width).find(|x| buf[(*x, dormant)].symbol() == "D").unwrap();
            assert_eq!(buf[(x, dormant)].fg, Color::DarkGray);
        }
    }

    #[test]
    fn pinned_section_renders_first_with_number_one() {
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups] {
            let mut st = with_layout(layout);
            while st.agent_rows()[st.agent_cursor()].pane_id != "%1" {
                st.agent_move(1);
            }
            st.toggle_agent_pin();
            let buf = render(&st, None);
            let lines = text_of(&buf);
            let header = row_with(&buf, "PINNED");
            assert!(header < lines.iter().position(|l| l.contains("beta")).unwrap() as u16, "{layout:?}");
            let pinned_row = header as usize + 1;
            assert!(lines[pinned_row].contains("alpha") && lines[pinned_row].contains('1'), "{layout:?}");
            let glyph_x = (0..buf.area.width).find(|x| "·✢✳✶✻✽".contains(buf[(*x, pinned_row as u16)].symbol())).unwrap_or_else(|| panic!("no glyph {layout:?}"));
            assert_eq!(buf[(glyph_x, pinned_row as u16)].fg, agent_color(AgentState::Working), "{layout:?}");
        }
    }

    #[test]
    fn flat_layout_separates_pinned_block_from_unpinned_rows() {
        let mut st = with_layout(AgentLayout::Flat);
        st.toggle_agent_pin();
        let lines = text_of(&render(&st, None));
        let pinned = lines.iter().position(|l| l.contains("PINNED")).unwrap();
        assert!(lines[pinned + 1].contains("alpha") || lines[pinned + 1].contains("beta") || lines[pinned + 1].contains("gamma"));
        assert!(lines[pinned + 2].trim_matches(|c: char| !c.is_alphanumeric()).is_empty(), "{lines:?}");
    }

    #[test]
    fn parking_a_pinned_agent_warns_in_the_footer_until_the_next_key() {
        let mut st = mixed();
        st.toggle_agent_pin();
        st.toggle_agent_dormant();
        assert!(text_of(&render(&st, None)).join("\n").contains("d again to unpin and park · Esc cancels"));
        st.clear_pending_park();
        assert!(!text_of(&render(&st, None)).join("\n").contains("d again"));
        st.toggle_agent_pin();
        st.toggle_agent_dormant();
        assert!(st.pending_park_warning().is_none(), "unpinned agents park without a warning");
    }

    #[test]
    fn footer_offers_unpin_on_a_pinned_row() {
        let mut st = mixed();
        assert!(agents_footer_hint(&st).contains("p pin"));
        st.toggle_agent_pin();
        assert!(agents_footer_hint(&st).contains("p unpin"));
    }

    #[test]
    fn flat_layout_has_no_dormant_header() {
        let mut st = with_layout(AgentLayout::Flat);
        park_selected(&mut st);
        assert!(!text_of(&render(&st, None)).join("\n").contains("DORMANT"));
    }

    #[test]
    fn dormant_rows_draw_gutter_and_glyph_in_gray() {
        let mut st = with_layout(AgentLayout::States);
        park_selected(&mut st);
        let buf = render(&st, None);
        let y = row_with(&buf, "DORMANT") + 1;
        for symbol in ["│", "?"] {
            let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == symbol).unwrap();
            assert_eq!(buf[(x, y)].fg, Color::DarkGray, "{symbol}");
        }
    }

    fn with_stale(layout: AgentLayout) -> PickerState {
        let mut st = state_with(vec![
            ("alpha", vec![pane("%1", AgentState::Waiting, "/a")]),
            ("beta", vec![AgentPane { since: 10_000 - 7_200, ..pane("%2", AgentState::Done, "/b") }]),
        ]);
        st.agents_layout = layout;
        st.stale_after_hours = 1;
        st.now = 10_000;
        st
    }

    #[test]
    fn stale_section_header_appears_in_every_layout() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups] {
            let buf = render(&with_stale(layout), None);
            assert!(row_with(&buf, "STALE") > row_with(&buf, "alpha"), "{layout:?}");
        }
    }

    #[test]
    fn stale_row_glyph_keeps_its_state_color() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let buf = render(&with_stale(AgentLayout::States), None);
        let y = row_with(&buf, "STALE") + 1;
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "✓").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Yellow);
    }

    fn with_watching(layout: AgentLayout) -> PickerState {
        let mut st = state_with(vec![
            ("alpha", vec![pane("%1", AgentState::Working, "/a")]),
            ("beta", vec![pane("%2", AgentState::Waiting, "/b")]),
            ("gamma", vec![pane("%3", AgentState::Done, "/g")]),
            ("delta", vec![AgentPane { since: 1, ..pane("%4", AgentState::Watching, "/d") }]),
        ]);
        st.agents_layout = layout;
        st.stale_after_hours = 1;
        st.now = 10_000;
        st
    }

    #[test]
    fn watching_row_shows_blue_hollow_glyph_under_its_own_header_in_states_layout() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let buf = render(&with_watching(AgentLayout::States), None);
        let (b, d, w, wk) = (row_with(&buf, "BLOCKED"), row_with(&buf, "DONE"), row_with(&buf, "WATCHING"), row_with(&buf, "WORKING"));
        assert!(b < d && d < w && w < wk);
        assert_eq!(wk, w + 3, "header, one row, blank, then WORKING");
        let y = row_with(&buf, "delta");
        assert_eq!(y, w + 1);
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "◌").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Blue);
        assert!(!text_of(&buf).join("\n").contains("STALE"));
    }

    #[test]
    fn watching_section_header_is_blue_and_working_stays_pinned_to_the_bottom() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let buf = render(&with_watching(AgentLayout::States), None);
        let y = row_with(&buf, "WATCHING");
        let x = text_of(&buf)[y as usize].chars().position(|c| c == 'W').unwrap() as u16;
        assert_eq!(buf[(x, y)].fg, Color::Blue);
        assert!(row_with(&buf, "BLOCKED") + 4 < y, "watching is pushed down with working");
    }

    #[test]
    fn watching_rows_sit_with_working_rows_in_attention_layout() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let buf = render(&with_watching(AgentLayout::Attention), None);
        let text = text_of(&buf).join("\n");
        assert!(!text.contains("WATCHING") && !text.contains("WORKING"));
        let (w, d) = (row_with(&buf, "IN FLIGHT"), row_with(&buf, "delta"));
        assert!(row_with(&buf, "gamma") < w && w < d);
        let x = (0..buf.area.width).find(|x| buf[(*x, d)].symbol() == "◌").unwrap();
        assert_eq!(buf[(x, d)].fg, Color::Blue);
    }

    #[test]
    fn watching_rows_pulse_between_rings_and_never_spin() {
        let mut st = with_watching(AgentLayout::States);
        let mut seen = Vec::new();
        for _ in 0..20 {
            st.backdate_blink(std::time::Duration::from_millis(120));
            let buf = render(&st, None);
            let line = &text_of(&buf)[row_with(&buf, "delta") as usize];
            assert!(!line.contains(|c| "·✢✳✶✻✽".contains(c)), "{line}");
            seen.push(["◌ delta", "○ delta"].iter().position(|g| line.contains(g)).unwrap_or_else(|| panic!("{line}")));
        }
        assert!(seen.contains(&0) && seen.contains(&1), "{seen:?}");
    }

    #[test]
    fn hide_working_toggle_hides_watching_rows() {
        let mut st = with_watching(AgentLayout::States);
        st.toggle_agent_hide_working();
        let text = text_of(&render(&st, None)).join("\n");
        assert!(!text.contains("delta") && !text.contains("WATCHING") && text.contains("gamma"));
    }

    #[test]
    fn watching_note_label_is_said() {
        let st = state_with(vec![("alpha", vec![noted("%1", AgentState::Watching, "/a", 0, "Waiting on CI.")])]);
        assert_eq!(detail_lines(&render(&st, None)).0, "said   Waiting on CI.");
    }

    #[test]
    fn footer_fits_card_width() {
        for layout in [AgentLayout::States, AgentLayout::Attention, AgentLayout::Flat, AgentLayout::Groups] {
            let mut st = with_layout(layout);
            st.toggle_agent_sort();
            st.toggle_agent_hide_working();
            let hint = agents_footer_hint(&st);
            assert!(hint.chars().count() <= 78, "{layout:?}: {hint}");
        }
    }

    #[test]
    fn footer_names_next_layout() {
        for (layout, label) in [(AgentLayout::States, "g attention"), (AgentLayout::Attention, "g flat"), (AgentLayout::Flat, "g groups"), (AgentLayout::Groups, "g states")] {
            let hint = agents_footer_hint(&with_layout(layout));
            assert!(hint.contains(label) && hint.contains("d park"), "{hint}");
        }
    }

    #[test]
    fn flat_layout_drops_section_headers() {
        let mut st = mixed();
        st.agents_layout = AgentLayout::Flat;
        let text = text_of(&render(&st, None)).join("\n");
        assert!(!text.contains("BLOCKED") && !text.contains("WORKING") && text.contains("1 "));
    }

    /// `mixed` in the groups layout, with `groups` as its picker groups.
    fn grouped(groups: Vec<Group>) -> PickerState {
        let mut st = with_layout(AgentLayout::Groups);
        st.groups = groups;
        st
    }

    fn group(name: &str, members: &[&str], color: &str) -> Group {
        Group { name: name.into(), members: members.iter().map(|m| m.to_string()).collect(), color: color.into(), ..Default::default() }
    }

    #[test]
    fn groups_layout_shows_group_headers_in_their_colors() {
        let st = grouped(vec![
            group("first", &["gamma"], "red"),
            group("empty", &[], ""),
            group("second", &["beta"], ""),
            Group { inbox: true, ..group("rest", &[], "") },
        ]);
        let buf = render(&st, None);
        let text = text_of(&buf).join("\n");
        for absent in ["EMPTY", "BLOCKED", "DONE", "WORKING"] {
            assert!(!text.contains(absent), "{absent}");
        }
        let inbox = format!("{} REST ─", st.inbox_icon);
        let rows = ["FIRST", "gamma", "SECOND", "beta", &inbox, "alpha"].map(|n| row_with(&buf, n));
        assert!(rows[0] < 5 && rows.windows(2).all(|w| w[0] < w[1]), "{rows:?}");
        for (needle, index) in [("FIRST", 0), ("SECOND", 2), ("REST", 3)] {
            let y = row_with(&buf, needle);
            let x = text_of(&buf)[y as usize].chars().position(|c| c == needle.chars().next().unwrap()).unwrap() as u16;
            assert_eq!(buf[(x, y)].fg, group_color(&st.groups[index], index, &st.active_palette), "{needle}");
            assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
        }
        assert_eq!(group_color(&st.groups[0], 0, &st.active_palette), Color::Red);
    }

    #[test]
    fn same_named_groups_stay_separate_sections() {
        let st = grouped(vec![group("twin", &["alpha"], ""), group("twin", &["beta"], ""), Group { inbox: true, ..group("rest", &[], "") }]);
        let text = text_of(&render(&st, None)).join("\n");
        assert_eq!(text.matches("TWIN").count(), 2);
    }

    fn noted(id: &str, state: AgentState, path: &str, background: u32, note: &str) -> AgentPane {
        AgentPane { background, note: note.into(), ..pane(id, state, path) }
    }

    fn detail_lines(buf: &Buffer) -> (String, String) {
        let t = text_of(buf);
        let hint = row_with(buf, "f focus") as usize;
        (t[hint - 3].trim().to_string(), t[hint - 2].trim().to_string())
    }

    #[test]
    fn detail_shows_selected_note_with_state_label_and_color() {
        let mut st = state_with(vec![
            ("alpha", vec![noted("%1", AgentState::Waiting, "/a", 0, "Should I proceed? Other text.")]),
            ("beta", vec![noted("%2", AgentState::Done, "/b", 0, "All finished. More.")]),
        ]);
        let buf = render(&st, None);
        assert_eq!(detail_lines(&buf).0, "asks   Should I proceed?");
        let y = row_with(&buf, "asks");
        let x = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == "a").unwrap();
        assert_eq!(buf[(x, y)].fg, Color::Red);
        st.agent_move(1);
        assert_eq!(detail_lines(&render(&st, None)).0, "said   All finished.");
    }

    #[test]
    fn working_label_is_you_and_watching_label_is_said() {
        let st = state_with(vec![("alpha", vec![noted("%1", AgentState::Working, "/a", 0, "Do it.")])]);
        assert_eq!(detail_lines(&render(&st, None)).0, "you    Do it.");
        let st = state_with(vec![("alpha", vec![noted("%1", AgentState::Working, "/a", 2, "Do it.")])]);
        assert_eq!(detail_lines(&render(&st, None)).0, "you    Do it.");
        let st = state_with(vec![("alpha", vec![noted("%1", AgentState::Watching, "/a", 2, "Do it.")])]);
        assert_eq!(detail_lines(&render(&st, None)).0, "said   Do it.");
    }

    #[test]
    fn empty_note_keeps_detail_block_blank_and_footer_in_place() {
        let blank = render(&mixed(), None);
        let noted_st = state_with(vec![("alpha", vec![noted("%1", AgentState::Done, "/a", 0, "Hi.")])]);
        let with_note = render(&noted_st, None);
        assert_eq!(detail_lines(&blank), (String::new(), String::new()));
        assert_eq!(row_with(&blank, "f focus"), row_with(&with_note, "f focus"));
    }

    #[test]
    fn long_note_wraps_to_two_lines_ending_in_ellipsis() {
        let note = "word ".repeat(40);
        let st = state_with(vec![("alpha", vec![noted("%1", AgentState::Done, "/a", 0, &note)])]);
        let (a, b) = detail_lines(&render(&st, None));
        assert!(a.starts_with("said"));
        assert!(b.ends_with('…'));
    }

    #[test]
    fn background_badge_shows_in_row_color_and_paths_stay_aligned() {
        let st = state_with(vec![
            ("alpha", vec![noted("%1", AgentState::Working, "/pa", 2, "")]),
            ("beta", vec![noted("%2", AgentState::Done, "/pb", 0, "")]),
        ]);
        let buf = render(&st, None);
        let text = text_of(&buf);
        let ya = row_with(&buf, "alpha") as usize;
        assert!(text[ya].contains("↻2"));
        let x = (0..buf.area.width).find(|x| buf[(*x, ya as u16)].symbol() == "↻").unwrap();
        assert_eq!(buf[(x, ya as u16)].fg, Color::Blue);
        assert_eq!(text[ya].find("/pa").map(|i| text[ya][..i].chars().count()), text[row_with(&buf, "beta") as usize].find("/pb").map(|i| text[row_with(&buf, "beta") as usize][..i].chars().count()));
    }

    #[test]
    fn time_in_state_right_aligns_and_is_blank_when_unknown() {
        let _clock = crate::ui::tests::freeze_clock(10_000);
        let st = state_with(vec![
            ("alpha", vec![AgentPane { since: 10_000 - 720, ..pane("%1", AgentState::Waiting, "/pa") }]),
            ("beta", vec![AgentPane { since: 10_000 - 5, ..pane("%2", AgentState::Waiting, "/pb") }]),
            ("gamma", vec![pane("%3", AgentState::Waiting, "/pc")]),
        ]);
        let buf = render(&st, None);
        let text = text_of(&buf);
        let line = |name| text[row_with(&buf, name) as usize].trim_end_matches(['│', ' ']).to_string();
        assert!(line("alpha").ends_with(" 12m"));
        assert!(line("beta").ends_with("  5s"));
        assert!(line("gamma").ends_with("/pc"));
        assert_eq!(line("alpha").chars().count(), line("beta").chars().count(), "ages end in one column");
    }

    #[test]
    fn long_session_name_is_capped_so_paths_keep_room() {
        let long = "s".repeat(60);
        let st = state_with(vec![(long.as_str(), vec![pane("%1", AgentState::Done, "/the/path")])]);
        let text = text_of(&render(&st, None)).join("\n");
        assert!(text.contains(&format!("{}… ›", "s".repeat(MAX_SESSION_WIDTH - 1))));
        assert!(text.contains("/the/path"));
    }

    #[test]
    fn background_badge_uses_the_configured_glyph() {
        let mut st = state_with(vec![("alpha", vec![noted("%1", AgentState::Working, "/pa", 2, "")])]);
        st.background_badge = "◔".to_string();
        let buf = render(&st, None);
        let line = &text_of(&buf)[row_with(&buf, "alpha") as usize];
        assert!(line.contains("◔2") && !line.contains('↻'));
    }

    #[test]
    fn no_badge_column_when_no_row_has_background_work() {
        let buf = render(&mixed(), None);
        assert!(text_of(&buf)[row_with(&buf, "alpha") as usize].contains("alpha › win-alpha   /w/alpha"));
    }

    fn searching(query: &str) -> PickerState {
        let mut st = state_with(vec![
            ("alpha", vec![pane("%1", AgentState::Working, "/w/alpha")]),
            ("beta", vec![AgentPane { note: "may I push?".into(), ..pane("%2", AgentState::Waiting, "/b") }]),
        ]);
        st.enter_agent_search();
        query.chars().for_each(|c| st.search_push(c));
        st
    }

    #[test]
    fn search_shows_a_prompt_over_a_flat_unnumbered_list() {
        let text = text_of(&render(&searching(""), None)).join("\n");
        assert!(text.contains("search agents: "));
        assert!(!text.contains("BLOCKED") && !text.contains("WORKING"));
        assert!(text.contains("│? beta") && still(&text).contains("│· alpha"), "{text}");
        assert!(text.contains("may I push?"));
        assert!(text.contains("↑↓ move · ⌃w word · ⌃u clear · ⌃f focus · Esc back"));
    }

    #[test]
    fn search_shows_the_query_and_only_its_hits() {
        let text = text_of(&render(&searching("bet"), None)).join("\n");
        assert!(text.contains("search agents: bet") && text.contains("beta") && !text.contains("alpha"));
    }

    #[test]
    fn search_with_no_hits_says_so() {
        let mut st = searching("zzz");
        assert!(text_of(&render(&st, None)).join("\n").contains("no matches"));
        st.toggle_focus_mode();
        assert!(text_of(&render(&st, None)).join("\n").contains("⌃f show"));
    }
}
