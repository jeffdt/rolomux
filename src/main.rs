mod claude_session;
mod debug;
mod input;
mod model;
mod search;
mod store;
mod tmux;
mod ui;

use crossterm::event::{self, Event};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::execute;
use model::{Action, KillTarget, Mode, PendingCreate, PendingRename, PickerState, RenameTarget, Row, WindowMove};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, stdout};
use std::time::{Duration, Instant};
use tmux::{apply_action, publish_target, RealTmux, Tmux};
use input::{is_help_dismiss_key, map_agents_key, map_altitude_key, map_key, map_search_key, map_settings_key, shift_jump_digit, AgentsInput, AltitudeInput, Input, SearchInput, SettingsInput};
use ui::draw;

const HELP: &str = "\
rolomux - a fast tmux session picker

Usage:
  rolomux            Launch the picker (intended via `tmux popup -E`)
  rolomux --picker   Launch the picker in Picker mode
  rolomux --search   Launch the picker straight into fuzzy search
  rolomux --next     Switch to the next visible non-dormant session, no UI
  rolomux --prev     Switch to the previous visible non-dormant session, no UI
  rolomux --next --target-only, --prev --target-only
                     Write the target to the @rolomux_target tmux option
                     instead of switching (for repeatable `bind -r` keys)
  rolomux --agents   Open straight into the agent view
  rolomux sleep <session>[:<window>]
                     Mark a session or window dormant, no UI
  rolomux wake <session>[:<window>]
                     Clear a session's or window's dormant flag, no UI
                     (a window is given by index or name)
  rolomux --version  Print version and exit
  rolomux --help     Print this help and exit

Bind it in ~/.tmux.conf, e.g.:
  bind S display-popup -E -B -w 84 -h 60% \"exec rolomux\"";

/// Poll interval used only while a swap-flash indicator is in flight (see
/// `event_loop`), so the bright-to-dim fade redraws without a keypress.
const SWAP_INDICATOR_TICK: Duration = Duration::from_millis(50);

/// Poll interval used only while an empty create/rename buffer is showing a
/// blinking placeholder (see `event_loop`), so the on/off toggle redraws
/// without a keypress. Coarser than `SWAP_INDICATOR_TICK` since the blink
/// itself is much slower (`model::blink::BLINK_PERIOD`); this just needs to
/// be well under that to catch the boundary promptly.
const BLINK_TICK: Duration = Duration::from_millis(100);

/// How often the agent view re-gathers agent state, so rows re-sort as
/// agents change state without a keypress.
const AGENT_REFRESH: Duration = Duration::from_millis(500);

/// How long after a keypress an automatic agent refresh waits, so rows and
/// jump numbers don't shift while the user is navigating.
const AGENT_REFRESH_HOLD: Duration = Duration::from_secs(3);

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some((target, dormant)) = dormant_command(&args) {
        return set_dormant_from_cli(target, dormant);
    }
    let mut cycle: Option<i32> = None;
    let mut launch_mode: Option<Mode> = None;
    let target_only = std::env::args().nth(2).as_deref() == Some("--target-only");
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--next" => cycle = Some(1),
            "--prev" => cycle = Some(-1),
            "--picker" => launch_mode = Some(Mode::Picker),
            "--search" => launch_mode = Some(Mode::Search),
            "--agents" => launch_mode = Some(Mode::Agents),
            "-V" | "--version" => {
                println!("rolomux {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            other => {
                eprintln!("rolomux: unknown argument '{other}'\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    debug::log(|| {
        format!(
            "start: version={} TMUX={:?} XDG_CONFIG_HOME={:?}",
            env!("CARGO_PKG_VERSION"),
            std::env::var("TMUX").ok(),
            std::env::var("XDG_CONFIG_HOME").ok(),
        )
    });

    let tmux = RealTmux::new();
    let gathered = tmux.gather();
    let live: Vec<String> = gathered.sessions.iter().map(|s| s.name.clone()).collect();

    let path = store::config_path();
    let mut config = store::Config::load_from(&path);
    if config.reconcile(
        &gathered.session_ids(),
        &gathered.window_ids(),
        &gathered.pane_ids(),
        gathered.server_start,
    ) {
        let _ = config.save_to(&path);
    }

    let mut state = PickerState::build(gathered.sessions, &config);
    state.set_agents(gathered.agents);
    state.current_session = gathered.current.clone();
    state.refocus_current(gathered.current.as_deref());
    match launch_mode {
        Some(Mode::Agents) => state.enter_agents(),
        Some(mode) => state.mode = mode,
        None => {}
    }
    if live.is_empty() {
        debug::log(|| "exit: no live sessions -> returning immediately".into());
        return Ok(()); // nothing to pick
    }

    let action = match cycle {
        Some(delta) => state.cycle_action(gathered.current.as_deref(), delta),
        None => run_ui(&mut state, &tmux, &mut config, &path)?,
    };

    if state.dirty {
        state.apply_to_config(&mut config);
        let _ = config.save_to(&path);
    }

    let action = match (target_only, action, gathered.current) {
        (true, None, Some(current)) => Some(Action::SwitchSession(current)),
        (_, action, _) => action,
    };
    if let Some(action) = action {
        let _ = match (target_only, &action) {
            (true, Action::SwitchSession(name)) => publish_target(&tmux, name),
            _ => apply_action(&tmux, &action),
        };
    }
    Ok(())
}

/// Parses `rolomux sleep|wake <target>` into the target and whether it
/// should become dormant; any other argument list is not this command.
fn dormant_command(args: &[String]) -> Option<(&str, bool)> {
    match args {
        [_, cmd, target] if cmd == "sleep" || cmd == "wake" => Some((target, cmd == "sleep")),
        _ => None,
    }
}

/// `rolomux sleep|wake <target>`: flip one dormant flag in the saved
/// config against live tmux state, then exit without drawing anything.
fn set_dormant_from_cli(target: &str, dormant: bool) -> io::Result<()> {
    let gathered = RealTmux::new().gather();
    let path = store::config_path();
    let mut config = store::Config::load_from(&path);
    let reconcile = |config: &mut store::Config| {
        config.reconcile(&gathered.session_ids(), &gathered.window_ids(), &gathered.pane_ids(), gathered.server_start)
    };
    // Before: carry flags across an outside rename so `wake <new name>` finds them.
    // After: record the id of a session that was just put to sleep.
    reconcile(&mut config);
    if let Err(msg) = config.set_dormant(&gathered.sessions, target, dormant) {
        eprintln!("rolomux: {msg}");
        std::process::exit(1);
    }
    reconcile(&mut config);
    config.save_to(&path)
}

fn run_ui(
    state: &mut PickerState,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
) -> io::Result<Option<model::Action>> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(out))?;

    let result = event_loop(&mut terminal, state, tmux, config, path);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

/// Apply a committed session/window rename: flush any already-pending in-run
/// config changes first (so they aren't lost when `state` gets rebuilt below),
/// call the real tmux rename, re-gather from tmux, let the existing
/// `Config::reconcile` carry group/dormant membership across the id-matched
/// rename, rebuild the picker state with the (possibly old-name-to-new-name
/// remapped) expand set preserved, and refocus the cursor on the renamed row.
fn commit_rename(
    pending: PendingRename,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
    state: &mut PickerState,
) {
    let mut expanded_snapshot = state.expanded_list();
    if let RenameTarget::Session(old_name) = &pending.target {
        if let Some(pos) = expanded_snapshot.iter().position(|n| n == old_name) {
            expanded_snapshot[pos] = pending.new_name.clone();
        }
    }

    if state.dirty {
        state.apply_to_config(config);
        let _ = config.save_to(path);
    }

    match &pending.target {
        RenameTarget::Session(old_name) => {
            let _ = tmux.rename_session(old_name, &pending.new_name);
        }
        RenameTarget::Window(session, index) => {
            let _ = tmux.rename_window(session, *index, &pending.new_name);
        }
    }

    let gathered = tmux.gather();
    if config.reconcile(
        &gathered.session_ids(),
        &gathered.window_ids(),
        &gathered.pane_ids(),
        gathered.server_start,
    ) {
        let _ = config.save_to(path);
    }

    *state = PickerState::build_with_expanded(gathered.sessions, config, expanded_snapshot);
    state.set_agents(gathered.agents);
    state.current_session = gathered.current.clone();
    match &pending.target {
        RenameTarget::Session(_) => state.focus_session(&pending.new_name),
        RenameTarget::Window(session, index) => state.focus_window(session, *index),
    }
}

enum LastWindowRisk {
    Safe,
    Ejects,
}

fn last_window_risk(tmux: &dyn Tmux, session: &str, attached: bool) -> LastWindowRisk {
    if !attached || tmux.detach_on_destroy_off(session) {
        LastWindowRisk::Safe
    } else {
        LastWindowRisk::Ejects
    }
}

/// Dispatch a `⇧J`/`⇧K` press. On a session row, unchanged session-level
/// reorder. On a window row, plans and (immediately, or after a one-press
/// confirm for the destructive last-window case) commits a `WindowMove`.
fn handle_move(
    delta: i32,
    state: &mut PickerState,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
) {
    if let Some(mv) = state.take_confirmed_window_move(delta) {
        commit_window_move(mv, false, delta, tmux, config, path, state);
        return;
    }

    let rows = state.visible_rows();
    match rows.get(state.cursor) {
        Some(Row::Session(_)) => state.move_row(delta),
        Some(Row::Window(_, _)) => {
            if let Some(mv) = state.plan_window_move(delta) {
                match &mv {
                    WindowMove::CrossSession { kills_source: true, src_session, src_attached, .. } => {
                        match last_window_risk(tmux, src_session, *src_attached) {
                            LastWindowRisk::Safe => state.arm_window_move(mv, delta),
                            LastWindowRisk::Ejects => commit_window_move(mv, true, delta, tmux, config, path, state),
                        }
                    }
                    _ => commit_window_move(mv, false, delta, tmux, config, path, state),
                }
            }
        }
        None => {}
    }
}

/// Drop the window locked by move mode at the end of `dst`. A second drop
/// on the same session confirms an armed last-window move; any other
/// target discards the arm and re-plans.
fn handle_drop(
    dst: &str,
    state: &mut PickerState,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
) {
    if let Some(mv) = state.take_confirmed_window_move(0) {
        if matches!(&mv, WindowMove::CrossSession { dst_session, .. } if dst_session == dst) {
            commit_window_move(mv, false, 1, tmux, config, path, state);
            return;
        }
    }
    state.clear_pending_window_move();
    let Some(mv) = state.plan_window_drop(dst) else { return };
    match &mv {
        WindowMove::CrossSession { kills_source: true, src_session, src_attached, .. } => {
            match last_window_risk(tmux, src_session, *src_attached) {
                LastWindowRisk::Safe => state.arm_window_move(mv, 0),
                LastWindowRisk::Ejects => commit_window_move(mv, true, 1, tmux, config, path, state),
            }
        }
        _ => commit_window_move(mv, false, 1, tmux, config, path, state),
    }
}

/// Apply a planned window move: flush pending config changes, issue the
/// tmux mutation(s) (a placeholder window first when `with_placeholder` is
/// true), re-gather, reconcile, rebuild state, and refocus -- the same
/// shape as `commit_rename`. `delta` is the triggering `⇧J`/`⇧K` press,
/// needed only to flash the swap indicator in the right direction after the
/// state rebuild below (see `PickerState::set_window_swap`).
fn commit_window_move(
    mv: WindowMove,
    with_placeholder: bool,
    delta: i32,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
    state: &mut PickerState,
) {
    let expanded_snapshot = state.expanded_list();
    let passed_through = std::mem::take(&mut state.passed_through);
    let attached = tmux.attached_window();

    if state.dirty {
        state.apply_to_config(config);
        let _ = config.save_to(path);
    }

    match &mv {
        WindowMove::SwapWithin { session, a_index, b_index } => {
            let _ = tmux.swap_window(session, *a_index, *b_index);
        }
        WindowMove::CrossSession { src_session, window_index, dst_session, dst_anchor_index, before, .. } => {
            if with_placeholder {
                let _ = tmux.new_placeholder_window(src_session);
            }
            let _ = tmux.move_window(src_session, *window_index, dst_session, *dst_anchor_index, *before);
        }
    }

    // Neither swap-window nor move-window reliably leave the invoking
    // client's actual view alone -- swap-window's -s operand becomes the
    // session's current window regardless of -d, and this class of side
    // effect isn't worth chasing flag-by-flag (verified empirically: a
    // completely uninvolved third window can lose "current" status just
    // from two *other* windows being swapped). So instead of preventing
    // it, unconditionally restore whatever window the client was actually
    // on before this mutation, located by its stable id. This covers both
    // "an uninvolved window lost focus" (relocates to the same spot) and
    // "the client's own window was the one that moved" (relocates to its
    // new session, so the client follows it there).
    if let Some((_, window_id)) = &attached {
        if let Some((session, index)) = tmux.locate_window(window_id) {
            let _ = tmux.select_window(&session, index);
            let _ = tmux.switch_session(&session);
        }
    }

    let gathered = tmux.gather();
    if config.reconcile(
        &gathered.session_ids(),
        &gathered.window_ids(),
        &gathered.pane_ids(),
        gathered.server_start,
    ) {
        let _ = config.save_to(path);
    }

    *state = PickerState::build_with_expanded(gathered.sessions, config, expanded_snapshot);
    state.set_agents(gathered.agents);
    state.current_session = gathered.current.clone();
    state.passed_through = passed_through;

    match &mv {
        // swap-window exchanges the two indices, so the window that was
        // under the cursor (originally at a_index) now lives at b_index.
        WindowMove::SwapWithin { session, a_index: _, b_index } => {
            state.focus_window(session, *b_index);
            state.set_window_swap(session, *b_index, delta);
        }
        // move-window -b/-a place the incoming window at the anchor's own
        // index (before) or one past it (after); it never keeps its
        // original source index.
        WindowMove::CrossSession { src_session, dst_session, dst_anchor_index, before, .. } => {
            let new_index = if *before { *dst_anchor_index } else { dst_anchor_index + 1 };
            state.window_crossed(src_session, dst_session);
            state.focus_window(dst_session, new_index);
            state.set_window_cross(dst_session, new_index, delta);
        }
    }
}

/// Dispatch an `x` press. First press classifies the risk (reusing
/// `last_window_risk`, the same helper the `⇧J`/`⇧K` last-window-move path
/// uses) and arms a confirm; a second press commits it.
fn handle_kill(
    state: &mut PickerState,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
) {
    if let Some(target) = state.take_confirmed_kill() {
        commit_kill(target, tmux, config, path, state);
        return;
    }

    let Some(target) = state.plan_kill() else { return };
    let risky = match &target {
        KillTarget::Session(name) => {
            let attached = state.ordered().iter().find(|s| s.name == *name).map(|s| s.attached).unwrap_or(false);
            matches!(last_window_risk(tmux, name, attached), LastWindowRisk::Ejects)
        }
        KillTarget::Window { session, index } => {
            let sess = state.ordered().into_iter().find(|s| s.name == *session);
            let is_only_window = sess.map(|s| s.windows.len() == 1 && s.windows[0].index == *index).unwrap_or(false);
            if is_only_window {
                let attached = sess.map(|s| s.attached).unwrap_or(false);
                matches!(last_window_risk(tmux, session, attached), LastWindowRisk::Ejects)
            } else {
                false
            }
        }
    };
    state.arm_kill(target, risky);
}

/// Apply a confirmed kill: flush pending config changes, issue the tmux
/// kill, re-gather, reconcile (this is what drops the dead session out of
/// every group's members, `dormant`, and `expanded`), rebuild state. No
/// explicit refocus afterward -- unlike rename/move there's no "where did
/// it go" target, so the rebuilt state's default cursor placement is correct
/// as-is.
fn commit_kill(
    target: KillTarget,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
    state: &mut PickerState,
) {
    let expanded_snapshot = state.expanded_list();

    if state.dirty {
        state.apply_to_config(config);
        let _ = config.save_to(path);
    }

    match &target {
        KillTarget::Session(name) => {
            let _ = tmux.kill_session(name);
        }
        KillTarget::Window { session, index } => {
            let _ = tmux.kill_window(session, *index);
        }
    }

    let gathered = tmux.gather();
    if config.reconcile(
        &gathered.session_ids(),
        &gathered.window_ids(),
        &gathered.pane_ids(),
        gathered.server_start,
    ) {
        let _ = config.save_to(path);
    }

    *state = PickerState::build_with_expanded(gathered.sessions, config, expanded_snapshot);
    state.set_agents(gathered.agents);
    state.current_session = gathered.current.clone();
}

/// Attempt to create `pending`'s session via tmux. On success, writes its
/// membership into config, persists, and returns the `SwitchSession` action
/// for the event loop to exit with. On tmux failure (e.g. duplicate name),
/// writes nothing and returns `None` -- the caller keeps the picker open with
/// the create prompt already closed by `create_commit`.
fn commit_create(
    pending: &PendingCreate,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
    state: &mut PickerState,
) -> Option<Action> {
    if let model::CreatePlacement::BelowWindow { index } = pending.placement {
        tmux.new_window(&pending.session_name, index, pending.window_name.as_deref()).ok()?;
        return Some(Action::SwitchSession(pending.session_name.clone()));
    }
    match &pending.source {
        Some(src) => tmux.break_out_window(&src.session, src.index, &pending.session_name).ok()?,
        None => tmux.new_session(&pending.session_name, pending.window_name.as_deref()).ok()?,
    }
    state.apply_create(pending);
    if state.dirty {
        state.apply_to_config(config);
        let _ = config.save_to(path);
    }
    Some(Action::SwitchSession(pending.session_name.clone()))
}

/// Whether the event loop should poll-with-timeout (rather than block
/// indefinitely on the next keypress) so a blinking caret keeps animating.
/// True while an empty create/rename buffer shows the blinking placeholder,
/// and -- when `caret_blink` is on -- while any inline text edit that
/// renders an actual caret glyph is in flight (session/window rename,
/// session or agent search, or a non-empty create/quick-create/group-edit buffer).
fn should_poll_for_blink(state: &PickerState) -> bool {
    let caret_blinking = state.caret_blink
        && (state.creating()
            || state.quick_creating()
            || state.group_editing()
            || state.renaming()
            || state.mode == Mode::Search
            || state.agent_searching());
    caret_blinking
        || (state.creating() && state.create_buffer() == Some(""))
        || (state.quick_creating() && state.quick_create_buffer() == Some(""))
        || (state.group_editing() && state.group_edit_buffer() == Some(""))
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut PickerState,
    tmux: &dyn Tmux,
    config: &mut store::Config,
    path: &std::path::Path,
) -> io::Result<Option<model::Action>> {
    let mut agents_gathered_at = Instant::now();
    let mut last_key_at = Instant::now();
    loop {
        let auto_refreshing = state.mode == Mode::Agents && state.agent_auto_refresh;
        let refresh_wait = AGENT_REFRESH
            .saturating_sub(agents_gathered_at.elapsed())
            .max(AGENT_REFRESH_HOLD.saturating_sub(last_key_at.elapsed()));
        if auto_refreshing && refresh_wait.is_zero() {
            state.refresh_agents(tmux.gather().agents);
            agents_gathered_at = Instant::now();
            continue;
        }
        terminal.draw(|f| draw(f, state))?;

        // While a swap-flash indicator is in flight, wake up on a short
        // tick instead of blocking forever on the next keypress, so the
        // bright-to-dim fade (and eventual disappearance) redraws on its
        // own. Once it clears, this reverts to a plain blocking read --
        // zero idle CPU cost outside the ~1s window after a ⇧J/⇧K press.
        // The same idea covers the blinking create/rename placeholder and,
        // when `caret_blink` is on, any other in-flight caret: see
        // `should_poll_for_blink`. Working and watching agents in the agent view, and
        // the highlighted Working animation setting, animate
        // the same way, for as long as one is on screen.
        let blink_showing = should_poll_for_blink(state);
        let event = if state.swap_indicator_active() {
            if event::poll(SWAP_INDICATOR_TICK)? { Some(event::read()?) } else { None }
        } else if blink_showing {
            if event::poll(BLINK_TICK)? { Some(event::read()?) } else { None }
        } else if state.spinner_moving() {
            if event::poll(state.working_animation.period)? { Some(event::read()?) } else { None }
        } else if auto_refreshing {
            if event::poll(refresh_wait)? { Some(event::read()?) } else { None }
        } else {
            Some(event::read()?)
        };
        state.tick_swap_indicator();
        let Some(event) = event else { continue };

        if let Event::Key(key) = event {
            if key.kind != event::KeyEventKind::Press {
                continue;
            }
            last_key_at = Instant::now();
            if state.help_visible() {
                if is_help_dismiss_key(key) {
                    state.close_help();
                }
                continue;
            }
            match state.mode {
                Mode::Picker => {
                    if state.creating() {
                        match map_search_key(key) {
                            SearchInput::Char(c) => state.create_push(c),
                            SearchInput::Backspace => state.create_backspace(),
                            SearchInput::DeleteWord => state.create_delete_word(),
                            SearchInput::Clear => state.create_clear(),
                            SearchInput::Select => {
                                if let Some(pending) = state.create_commit() {
                                    if let Some(action) = commit_create(&pending, tmux, config, path, state) {
                                        return Ok(Some(action));
                                    }
                                }
                            }
                            SearchInput::Exit => match state.create_stage() {
                                Some(model::CreateStage::WindowName) => state.create_back(),
                                _ => state.create_cancel(),
                            },
                            SearchInput::Up | SearchInput::Down | SearchInput::Expand | SearchInput::Collapse | SearchInput::ToggleFocusMode | SearchInput::None => {}
                        }
                    } else if state.renaming() {
                        match map_search_key(key) {
                            SearchInput::Char(c) => state.rename_edit_push(c),
                            SearchInput::Backspace => state.rename_edit_backspace(),
                            SearchInput::DeleteWord => state.rename_edit_delete_word(),
                            SearchInput::Clear => state.rename_edit_clear(),
                            SearchInput::Select => {
                                if let Some(pending) = state.take_rename_commit() {
                                    commit_rename(pending, tmux, config, path, state);
                                }
                            }
                            SearchInput::Exit => state.cancel_rename(),
                            SearchInput::Up | SearchInput::Down | SearchInput::Expand | SearchInput::Collapse | SearchInput::ToggleFocusMode | SearchInput::None => {}
                        }
                    } else if state.quick_creating() {
                        match map_search_key(key) {
                            SearchInput::Char(c) => state.quick_create_push(c),
                            SearchInput::Backspace => state.quick_create_backspace(),
                            SearchInput::DeleteWord => state.quick_create_delete_word(),
                            SearchInput::Clear => state.quick_create_clear(),
                            SearchInput::Select => {
                                state.commit_quick_create();
                            }
                            SearchInput::Exit => state.cancel_quick_create(),
                            SearchInput::Up | SearchInput::Down | SearchInput::Expand | SearchInput::Collapse | SearchInput::ToggleFocusMode | SearchInput::None => {}
                        }
                    } else {
                        let input = map_key(shift_jump_digit(key, state.zero_based_jumps));
                        if state.moving_window().is_some() {
                            match input {
                                Input::Up | Input::Down => {
                                    state.clear_pending_window_move();
                                    state.move_pick_cursor(if input == Input::Up { -1 } else { 1 });
                                }
                                Input::Select => {
                                    if let Some(dst) = state.move_target_session() {
                                        handle_drop(&dst, state, tmux, config, path);
                                    }
                                }
                                Input::Switch(n) => {
                                    if let Some(dst) = state.session_name_for_number(n) {
                                        handle_drop(&dst, state, tmux, config, path);
                                    }
                                }
                                Input::EnterSearch => {
                                    state.clear_pending_window_move();
                                    state.enter_search();
                                }
                                Input::Quit => {
                                    if state.pending_window_move_warning().is_some() {
                                        state.clear_pending_window_move();
                                    } else {
                                        state.cancel_move();
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        let had_pending_window_move = state.pending_window_move_warning().is_some();
                        let had_pending_kill = state.pending_kill_warning().is_some();
                        if !matches!(input, Input::MoveUp | Input::MoveDown) {
                            state.clear_pending_window_move();
                        }
                        state.clear_break_out_warning();
                        if !matches!(input, Input::Kill) {
                            state.clear_pending_kill();
                        }
                        match input {
                            Input::Up => state.move_cursor(-1),
                            Input::Down => state.move_cursor(1),
                            Input::Expand => state.expand(),
                            Input::Collapse => state.collapse(),
                            Input::ToggleAll => state.toggle_all(),
                            Input::EnterGroups => state.enter_groups(),
                            Input::EnterSettings => state.enter_settings(),
                            Input::EnterAgents => state.enter_agents(),
                            Input::MoveUp => handle_move(-1, state, tmux, config, path),
                            Input::MoveDown => handle_move(1, state, tmux, config, path),
                            Input::EnterSearch => state.enter_search(),
                            Input::Move => state.start_move(),
                            Input::ToggleDormant => state.toggle_dormant(),
                            Input::UndormantSession => state.undormant_session(),
                            Input::UndormantAll => state.undormant_all(),
                            Input::ToggleFocusMode => state.toggle_focus_mode(),
                            Input::TogglePeek => state.toggle_peek(),
                            Input::OpenHelp => state.open_help(),
                            Input::Rename => state.start_rename(),
                            Input::NewParent => state.start_new_parent(),
                            Input::New => state.start_new(),
                            Input::BreakOut => state.start_break_out(),
                            Input::Kill => handle_kill(state, tmux, config, path),
                            Input::Select => return Ok(state.selected_action()),
                            Input::Switch(n) => {
                                if let Some(action) = state.action_for_session_number(n) {
                                    return Ok(Some(action));
                                }
                            }
                            // A pending window-move confirm absorbs Quit as
                            // a cancel-back-to-picker-mode instead of
                            // closing the picker -- matches the existing
                            // Esc/q "back out one level" convention already
                            // used by Search/Groups/Settings mode, rather
                            // than surprising the user by quitting the
                            // whole picker out from under them.
                            Input::Quit => {
                                if !had_pending_window_move && !had_pending_kill {
                                    return Ok(None);
                                }
                            }
                            Input::None => {}
                        }
                    }
                }
                Mode::Search => match map_search_key(key) {
                    SearchInput::Char(c) => state.search_push(c),
                    SearchInput::Backspace => state.search_backspace(),
                    SearchInput::DeleteWord => state.search_delete_word(),
                    SearchInput::Clear => state.search_clear(),
                    SearchInput::Expand => state.search_expand(),
                    SearchInput::Collapse => state.search_collapse(),
                    SearchInput::Up => {
                        state.clear_pending_window_move();
                        state.search_move(-1);
                    }
                    SearchInput::Down => {
                        state.clear_pending_window_move();
                        state.search_move(1);
                    }
                    SearchInput::Select if state.moving_window().is_some() => {
                        if let Some(dst) = state.search_cursor_name() {
                            handle_drop(&dst, state, tmux, config, path);
                        }
                    }
                    SearchInput::Select => {
                        if let Some(action) = state.search_selected_action() {
                            return Ok(Some(action));
                        }
                    }
                    SearchInput::Exit if state.moving_window().is_some() => state.exit_search_to_move_pick(),
                    SearchInput::Exit => state.exit_search(),
                    SearchInput::ToggleFocusMode if state.moving_window().is_some() => {}
                    SearchInput::ToggleFocusMode => state.toggle_focus_mode(),
                    SearchInput::None => {}
                },
                Mode::Groups => {
                    if state.creating() {
                        match map_search_key(key) {
                            SearchInput::Char(c) => state.create_push(c),
                            SearchInput::Backspace => state.create_backspace(),
                            SearchInput::DeleteWord => state.create_delete_word(),
                            SearchInput::Clear => state.create_clear(),
                            SearchInput::Select => {
                                if let Some(pending) = state.create_commit() {
                                    if let Some(action) = commit_create(&pending, tmux, config, path, state) {
                                        return Ok(Some(action));
                                    }
                                }
                            }
                            SearchInput::Exit => match state.create_stage() {
                                Some(model::CreateStage::WindowName) => state.create_back(),
                                _ => state.create_cancel(),
                            },
                            SearchInput::Up | SearchInput::Down | SearchInput::Expand | SearchInput::Collapse | SearchInput::ToggleFocusMode | SearchInput::None => {}
                        }
                    } else if state.group_editing() {
                        match map_search_key(key) {
                            SearchInput::Char(c) => state.group_edit_push(c),
                            SearchInput::Backspace => state.group_edit_backspace(),
                            SearchInput::DeleteWord => state.group_edit_delete_word(),
                            SearchInput::Clear => state.group_edit_clear(),
                            SearchInput::Select => state.group_commit_rename(),
                            SearchInput::Exit => state.group_cancel_rename(),
                            SearchInput::Up | SearchInput::Down | SearchInput::Expand | SearchInput::Collapse | SearchInput::ToggleFocusMode | SearchInput::None => {}
                        }
                    } else {
                        let input = map_altitude_key(shift_jump_digit(key, state.zero_based_jumps));
                        if state.moving_session().is_some() {
                            match input {
                                AltitudeInput::Up => state.group_move_cursor(-1),
                                AltitudeInput::Down => state.group_move_cursor(1),
                                AltitudeInput::DescendInto => state.drop_session_into_group(),
                                AltitudeInput::Descend | AltitudeInput::Quit => state.cancel_move(),
                                _ => {}
                            }
                            continue;
                        }
                        if !matches!(input, AltitudeInput::MoveUp | AltitudeInput::MoveDown) {
                            state.clear_group_reorder_warning();
                        }
                        let had_pending_group_delete = state.pending_group_delete_warning().is_some();
                        if !matches!(input, AltitudeInput::Delete) {
                            state.clear_pending_group_delete();
                        }
                        match input {
                            AltitudeInput::Up => state.group_move_cursor(-1),
                            AltitudeInput::Down => state.group_move_cursor(1),
                            AltitudeInput::MoveUp => state.group_reorder(-1),
                            AltitudeInput::MoveDown => state.group_reorder(1),
                            AltitudeInput::New => state.group_new(),
                            AltitudeInput::Rename => state.group_start_rename(),
                            AltitudeInput::CycleColor => state.group_cycle_color(),
                            AltitudeInput::Delete => {
                                if let Some(gi) = state.take_confirmed_group_delete() {
                                    state.group_cursor = gi;
                                    state.group_delete();
                                } else {
                                    state.arm_group_delete();
                                }
                            }
                            AltitudeInput::OpenHelp => state.open_help(),
                            // A pending delete confirm absorbs Descend
                            // (`g`/Esc) as just a cancel-the-arm instead of
                            // also dropping back to session altitude --
                            // matches Picker mode's had_pending_kill/Quit
                            // absorption above.
                            AltitudeInput::Descend => {
                                if !had_pending_group_delete {
                                    state.exit_groups();
                                }
                            }
                            AltitudeInput::DescendInto => state.descend_into(),
                            AltitudeInput::EnterSearch => {
                                state.exit_groups();
                                state.enter_search();
                            }
                            AltitudeInput::Switch(n) => {
                                if let Some(action) = state.action_for_session_number(n) {
                                    return Ok(Some(action));
                                }
                            }
                            AltitudeInput::Quit => return Ok(None),
                            AltitudeInput::None => {}
                        }
                    }
                }
                Mode::Settings => match map_settings_key(shift_jump_digit(key, state.zero_based_jumps)) {
                    // An armed reset-all swallows any other key as its cancel,
                    // so a stray keypress can't also act on the row.
                    input if state.settings_reset_all_armed() && input != SettingsInput::ResetAll => {
                        state.cancel_settings_reset_all();
                    }
                    SettingsInput::ResetRow => state.settings_reset_row(),
                    SettingsInput::ResetAll => state.settings_reset_all(),
                    SettingsInput::Up => state.settings_move_cursor(-1),
                    SettingsInput::Down => state.settings_move_cursor(1),
                    SettingsInput::Left => state.settings_step_left(),
                    SettingsInput::Right => state.settings_step_right(),
                    SettingsInput::Jump(n) => state.settings_jump(n),
                    SettingsInput::Activate => state.settings_activate(),
                    SettingsInput::CycleColor => state.settings_cycle_color(),
                    SettingsInput::OpenHelp => state.open_help(),
                    SettingsInput::Exit => state.exit_settings(),
                    SettingsInput::None => {}
                },
                Mode::Agents if state.agent_searching() => match map_search_key(key) {
                    SearchInput::Char(c) => state.search_push(c),
                    SearchInput::Backspace => state.search_backspace(),
                    SearchInput::DeleteWord => state.search_delete_word(),
                    SearchInput::Clear => state.search_clear(),
                    SearchInput::Up => state.agent_move(-1),
                    SearchInput::Down => state.agent_move(1),
                    SearchInput::Select => {
                        if let Some(action) = state.agent_selected_action() {
                            return Ok(Some(action));
                        }
                    }
                    SearchInput::Exit => state.exit_agent_search(),
                    SearchInput::ToggleFocusMode => state.toggle_focus_mode(),
                    SearchInput::Expand | SearchInput::Collapse | SearchInput::None => {}
                },
                Mode::Agents => {
                    let input = map_agents_key(shift_jump_digit(key, state.zero_based_jumps));
                    let had_pending_park = state.pending_park_warning().is_some();
                    if !matches!(input, AgentsInput::ToggleDormant) {
                        state.clear_pending_park();
                    }
                    match input {
                        AgentsInput::Up => state.agent_move(-1),
                        AgentsInput::Down => state.agent_move(1),
                        AgentsInput::Select => {
                            if let Some(action) = state.agent_selected_action() {
                                return Ok(Some(action));
                            }
                        }
                        AgentsInput::Jump(n) => {
                            if let Some(action) = state.action_for_agent_number(n) {
                                return Ok(Some(action));
                            }
                        }
                        AgentsInput::ToggleTree => state.exit_agents(),
                        AgentsInput::ToggleFocusMode => state.toggle_focus_mode(),
                        AgentsInput::TogglePeek => state.toggle_peek(),
                        AgentsInput::ToggleSort => state.toggle_agent_sort(),
                        AgentsInput::ToggleLayout => state.toggle_agent_layout(),
                        AgentsInput::ToggleHideWorking => state.toggle_agent_hide_working(),
                        AgentsInput::ToggleDormant => state.toggle_agent_dormant(),
                        AgentsInput::TogglePin => state.toggle_agent_pin(),
                        AgentsInput::Refresh => state.refresh_agents(tmux.gather().agents),
                        AgentsInput::Search => state.enter_agent_search(),
                        // A pending park confirm absorbs Quit as a cancel.
                        AgentsInput::Quit => {
                            if !had_pending_park {
                                return Ok(None);
                            }
                        }
                        AgentsInput::None => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Group, Session, Window};
    use crate::store::Config;
    use crate::tmux::{FakeTmux, Gathered};
    use std::collections::HashMap;

    fn sess(name: &str) -> Session {
        Session { id: String::new(),
            name: name.into(),
            activity: 1,
            created: 1,
            attached: false,
            windows: vec![Window { id: String::new(), index: 0, name: "w".into(), active: true }],
        }
    }

    fn sess_id(name: &str, id: &str) -> Session {
        Session { id: id.into(), ..sess(name) }
    }

    #[test]
    fn dormant_command_parses_sleep_and_wake_with_one_target() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(dormant_command(&args(&["rolomux", "sleep", "work:1"])), Some(("work:1", true)));
        assert_eq!(dormant_command(&args(&["rolomux", "wake", "work"])), Some(("work", false)));
        assert_eq!(dormant_command(&args(&["rolomux", "sleep"])), None);
        assert_eq!(dormant_command(&args(&["rolomux", "--next", "--target-only"])), None);
    }

    #[test]
    fn should_poll_for_blink_true_when_caret_blink_on_and_renaming_with_text() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = true;
        state.start_rename();
        state.rename_edit_clear();
        state.rename_edit_push('x');
        assert!(should_poll_for_blink(&state), "an in-flight rename with a visible caret must poll while caret_blink is on");
    }

    #[test]
    fn should_poll_for_blink_false_when_caret_blink_off_while_renaming() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = false;
        state.start_rename();
        state.rename_edit_clear();
        state.rename_edit_push('x');
        assert!(!should_poll_for_blink(&state), "no animation to redraw when caret_blink is off");
    }

    #[test]
    fn should_poll_for_blink_true_for_empty_create_buffer_regardless_of_caret_blink() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = false;
        state.start_create_here();
        assert!(should_poll_for_blink(&state), "the pre-existing empty-buffer placeholder blink must keep polling unchanged");
    }

    #[test]
    fn should_poll_for_blink_true_when_caret_blink_on_and_quick_creating() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = true;
        state.start_quick_create();
        state.quick_create_push('x');
        assert!(should_poll_for_blink(&state), "an in-flight quick-create with a visible caret must poll while caret_blink is on");
    }

    #[test]
    fn should_poll_for_blink_true_when_caret_blink_on_and_group_editing() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = true;
        state.group_start_rename();
        state.group_edit_push('x');
        assert!(should_poll_for_blink(&state), "an in-flight group rename with a visible caret must poll while caret_blink is on");
    }

    #[test]
    fn should_poll_for_blink_true_when_caret_blink_on_and_searching() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = true;
        state.enter_search();
        assert!(should_poll_for_blink(&state), "the search prompt's caret must poll while caret_blink is on");
    }

    #[test]
    fn should_poll_for_blink_true_when_caret_blink_on_and_searching_agents() {
        let mut state = PickerState::build(vec![sess("a")], &Config::default());
        state.caret_blink = true;
        state.enter_agents();
        state.enter_agent_search();
        assert!(should_poll_for_blink(&state), "the agent search prompt's caret must poll while caret_blink is on");
    }

    #[test]
    fn commit_rename_renames_via_tmux_and_preserves_group_membership() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-rename-{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut config = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["old-name".into()], ..Default::default() }],
            server_start: 100,
            session_ids: HashMap::from([("old-name".to_string(), "$3".to_string())]),
            ..Default::default()
        };

        let sessions = vec![sess("old-name")];
        let mut state = PickerState::build(sessions, &config);
        state.start_rename();
        state.rename_edit_clear();
        for c in "new-name".chars() { state.rename_edit_push(c); }
        let pending = state.take_rename_commit().expect("changed name commits");

        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![sess_id("new-name", "$3")],
            current: None,
            server_start: 100,
            ..Default::default()
        });

        commit_rename(pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["rename-session:old-name:new-name"]);
        assert_eq!(config.groups[0].members, vec!["new-name".to_string()]);
        assert_eq!(state.cursor_session_name(), Some("new-name".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_rename_flushes_pending_dirty_changes_before_rebuilding() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-rename-dirty-{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut config = Config {
            session_ids: HashMap::from([
                ("old-name".to_string(), "$3".to_string()),
                ("kept".to_string(), "$9".to_string()),
            ]),
            ..Default::default()
        };

        let sessions = vec![sess("old-name"), sess("kept")];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("kept");
        state.toggle_dormant(); // marks "kept" dormant; sets state.dirty, not yet flushed to config
        assert!(state.dirty, "toggle_dormant marks the state dirty");
        state.focus_session("old-name");
        state.start_rename();
        state.rename_edit_clear();
        for c in "new-name".chars() { state.rename_edit_push(c); }
        let pending = state.take_rename_commit().expect("changed name commits");

        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![sess_id("new-name", "$3"), sess_id("kept", "$9")],
            current: None,
            ..Default::default()
        });

        commit_rename(pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(config.dormant, vec!["kept".to_string()], "pending dormant toggle survived the rebuild");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_rename_window_focuses_the_renamed_window_row_not_the_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-rename-window-{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut config = Config {
            session_ids: HashMap::from([("host".to_string(), "$3".to_string())]),
            ..Default::default()
        };

        let windows_before = vec![
            Window { id: String::new(), index: 0, name: "editor".into(), active: true },
            Window { id: String::new(), index: 1, name: "old-window".into(), active: false },
        ];
        let sessions = vec![Session { id: String::new(), name: "host".into(), activity: 1, created: 1, attached: false, windows: windows_before }];
        let mut state = PickerState::build(sessions, &config);
        state.expand();
        state.move_cursor(2); // rows are [session, window 0 "editor", window 1 "old-window"]
        state.start_rename();
        state.rename_edit_clear();
        for c in "new-window".chars() { state.rename_edit_push(c); }
        let pending = state.take_rename_commit().expect("changed name commits");

        let windows_after = vec![
            Window { id: String::new(), index: 0, name: "editor".into(), active: true },
            Window { id: String::new(), index: 1, name: "new-window".into(), active: false },
        ];
        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![Session { id: String::new(), name: "host".into(), activity: 1, created: 1, attached: false, windows: windows_after }],
            current: None,
            ..Default::default()
        });

        commit_rename(pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["rename-window:host:1:new-window"]);
        assert_eq!(
            state.selected_action(),
            Some(crate::model::Action::SwitchWindow("host".to_string(), 1)),
            "cursor should land back on the renamed window row, not its session"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_move_swaps_windows_within_a_session_via_tmux() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-swap-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();

        let windows_before = vec![
            Window { id: String::new(), index: 0, name: "a".into(), active: true },
            Window { id: String::new(), index: 1, name: "b".into(), active: false },
        ];
        let sessions = vec![Session { id: String::new(), name: "work".into(), activity: 1, created: 1, attached: false, windows: windows_before }];
        let mut state = PickerState::build(sessions, &config);
        state.expand();
        state.move_cursor(2); // rows: [session, window 0 "a", window 1 "b"]; lands on "b"

        // swap-window exchanges the two indices -- "b" (was at 1) ends up
        // at 0, "a" (was at 0) ends up at 1 -- verified empirically.
        let windows_after = vec![
            Window { id: String::new(), index: 0, name: "b".into(), active: false },
            Window { id: String::new(), index: 1, name: "a".into(), active: true },
        ];
        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![Session { id: String::new(), name: "work".into(), activity: 1, created: 1, attached: false, windows: windows_after }],
            current: None,
            ..Default::default()
        });

        handle_move(-1, &mut state, &tmux, &mut config, &path);

        assert_eq!(*tmux.calls.borrow(), vec!["swap-window:work:1:0".to_string()]);
        assert_eq!(state.selected_action(), Some(crate::model::Action::SwitchWindow("work".into(), 0)));
        assert_eq!(
            state.window_swap_marker("work", 0),
            Some((crate::model::SwapDirection::Up, true)),
            "the moved window (now at 0) flashes up"
        );
        assert_eq!(
            state.window_swap_marker("work", 1),
            None,
            "the bumped neighbor gets no marker"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_window_move_restores_the_clients_actual_attached_window_after_an_unrelated_swap() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-restore-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();

        let windows_before = vec![
            Window { id: String::new(), index: 0, name: "a".into(), active: false },
            Window { id: String::new(), index: 1, name: "b".into(), active: false },
            Window { id: String::new(), index: 2, name: "c".into(), active: true }, // the client's real window, uninvolved
        ];
        let sessions = vec![Session { id: String::new(), name: "work".into(), activity: 1, created: 1, attached: true, windows: windows_before }];
        let mut state = PickerState::build(sessions, &config);
        state.expand();
        state.move_cursor(1); // lands on "a" (wi = 0)

        // swap-window's -s operand ("a") steals "current" regardless of -d
        // -- verified empirically -- so "c" shows as no longer active in
        // this post-move gather even though it was never touched.
        let windows_after = vec![
            Window { id: String::new(), index: 0, name: "b".into(), active: false },
            Window { id: String::new(), index: 1, name: "a".into(), active: false },
            Window { id: String::new(), index: 2, name: "c".into(), active: false },
        ];
        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![Session { id: String::new(), name: "work".into(), activity: 1, created: 1, attached: true, windows: windows_after }],
            current: None,
            ..Default::default()
        })
        .with_attached_window("work", "@9")
        .with_located_window("@9", "work", 2); // "c" is still at index 2, untouched by the swap

        handle_move(1, &mut state, &tmux, &mut config, &path); // move "a" down, swaps with "b"

        assert_eq!(
            *tmux.calls.borrow(),
            vec![
                "swap-window:work:0:1".to_string(),
                "select:work:2".to_string(),
                "switch:work".to_string(),
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_window_move_follows_the_client_when_it_was_on_the_window_that_moved() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-follow-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "ONLY".into(), members: vec!["alpha".into(), "beta".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };

        let sessions = vec![
            Session { id: String::new(),
                name: "alpha".into(), activity: 1, created: 1, attached: true,
                windows: vec![
                    Window { id: String::new(), index: 0, name: "a1".into(), active: true },
                    Window { id: String::new(), index: 1, name: "a2".into(), active: false },
                ],
            },
            Session { id: String::new(),
                name: "beta".into(), activity: 2, created: 2, attached: false,
                windows: vec![Window { id: String::new(), index: 0, name: "b1".into(), active: true }],
            },
        ];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");
        state.expand();
        state.move_cursor(2); // lands on "a2" (wi = 1, last window)

        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![
                Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: vec![Window { id: String::new(), index: 0, name: "a1".into(), active: true }] },
                Session { id: String::new(),
                    name: "beta".into(), activity: 2, created: 2, attached: true,
                    windows: vec![
                        Window { id: String::new(), index: 0, name: "a2".into(), active: true },
                        Window { id: String::new(), index: 1, name: "b1".into(), active: false },
                    ],
                },
            ],
            current: None,
            ..Default::default()
        })
        .with_attached_window("alpha", "@42") // the client was on "a2" before the move
        .with_located_window("@42", "beta", 0); // "a2" now lives in beta at index 0

        handle_move(1, &mut state, &tmux, &mut config, &path); // move "a2" down, crossing into beta

        assert_eq!(
            *tmux.calls.borrow(),
            vec![
                "move-window:alpha:1:beta:0:before".to_string(),
                "select:beta:0".to_string(),
                "switch:beta".to_string(),
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_move_crosses_into_the_adjacent_session_and_expands_it() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-cross-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "ONLY".into(), members: vec!["alpha".into(), "beta".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };

        let sessions = vec![
            Session { id: String::new(),
                name: "alpha".into(), activity: 1, created: 1, attached: false,
                windows: vec![
                    Window { id: String::new(), index: 0, name: "a1".into(), active: true },
                    Window { id: String::new(), index: 1, name: "a2".into(), active: false },
                ],
            },
            Session { id: String::new(),
                name: "beta".into(), activity: 2, created: 2, attached: false,
                windows: vec![Window { id: String::new(), index: 0, name: "b1".into(), active: true }],
            },
        ];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");
        state.expand();
        state.move_cursor(2); // rows: [alpha, a1, a2, beta]; lands on "a2" (last window)

        // move-window -b places the incoming window at the anchor's own
        // index (0) and shifts the anchor to 1 -- verified empirically.
        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![
                Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: vec![Window { id: String::new(), index: 0, name: "a1".into(), active: true }] },
                Session { id: String::new(),
                    name: "beta".into(), activity: 2, created: 2, attached: false,
                    windows: vec![
                        Window { id: String::new(), index: 0, name: "a2".into(), active: false },
                        Window { id: String::new(), index: 1, name: "b1".into(), active: true },
                    ],
                },
            ],
            current: None,
            ..Default::default()
        });

        handle_move(1, &mut state, &tmux, &mut config, &path);

        assert_eq!(*tmux.calls.borrow(), vec!["move-window:alpha:1:beta:0:before".to_string()]);
        assert!(state.is_expanded("beta"));
        assert_eq!(state.selected_action(), Some(crate::model::Action::SwitchWindow("beta".into(), 0)));
        assert_eq!(
            state.window_swap_marker("beta", 0),
            Some((crate::model::SwapDirection::Down, true)),
            "the window that crossed into beta flashes down"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_move_arms_then_commits_the_last_window_of_an_unattached_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-arm-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "ONLY".into(), members: vec!["alpha".into(), "beta".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };

        let sessions = vec![
            Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: vec![Window { id: String::new(), index: 0, name: "a1".into(), active: true }] },
            Session { id: String::new(), name: "beta".into(), activity: 2, created: 2, attached: false, windows: vec![Window { id: String::new(), index: 0, name: "b1".into(), active: true }] },
        ];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");
        state.expand();
        state.move_cursor(1); // the only window in alpha

        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![Session { id: String::new(),
                name: "beta".into(), activity: 2, created: 2, attached: false,
                windows: vec![
                    Window { id: String::new(), index: 0, name: "b1".into(), active: true },
                    Window { id: String::new(), index: 1, name: "a1".into(), active: false },
                ],
            }],
            current: None,
            ..Default::default()
        });

        handle_move(-1, &mut state, &tmux, &mut config, &path);
        assert!(tmux.calls.borrow().is_empty(), "first press only arms, no tmux call yet");
        assert!(state.pending_window_move_warning().is_some());

        handle_move(-1, &mut state, &tmux, &mut config, &path);
        assert_eq!(*tmux.calls.borrow(), vec!["move-window:alpha:0:beta:0:after".to_string()]);
        assert!(state.pending_window_move_warning().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_move_uses_a_placeholder_when_the_source_session_is_attached_and_would_eject() {
        let dir = std::env::temp_dir().join(format!("rolomux-window-move-placeholder-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "ONLY".into(), members: vec!["alpha".into(), "beta".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };

        let sessions = vec![
            Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: true, windows: vec![Window { id: String::new(), index: 0, name: "a1".into(), active: true }] },
            Session { id: String::new(), name: "beta".into(), activity: 2, created: 2, attached: false, windows: vec![Window { id: String::new(), index: 0, name: "b1".into(), active: true }] },
        ];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");
        state.expand();
        state.move_cursor(1); // the only window in alpha, which is attached

        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![
                Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: true, windows: vec![Window { id: String::new(), index: 0, name: "(empty)".into(), active: true }] },
                Session { id: String::new(),
                    name: "beta".into(), activity: 2, created: 2, attached: false,
                    windows: vec![
                        Window { id: String::new(), index: 0, name: "b1".into(), active: true },
                        Window { id: String::new(), index: 1, name: "a1".into(), active: false },
                    ],
                },
            ],
            current: None,
            ..Default::default()
        });
        // FakeTmux's detach_on_destroy_off defaults to false ("on" / risky).

        handle_move(-1, &mut state, &tmux, &mut config, &path);

        assert_eq!(
            *tmux.calls.borrow(),
            vec!["new-window:alpha".to_string(), "move-window:alpha:0:beta:0:after".to_string()]
        );
        assert!(state.pending_window_move_warning().is_none(), "no confirmation needed once a placeholder makes the move safe");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn drop_fixture(attached_alpha: bool, alpha_windows: usize) -> (PickerState, Config) {
        let config = Config {
            groups: vec![Group { name: "ONLY".into(), members: vec!["alpha".into(), "beta".into(), "gamma".into()], inbox: true, ..Default::default() }],
            ..Default::default()
        };
        let win = |i: u32, n: &str| Window { id: String::new(), index: i, name: n.into(), active: i == 0 };
        let sessions = vec![
            Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: attached_alpha, windows: (0..alpha_windows as u32).map(|i| win(i, "a")).collect() },
            Session { id: String::new(), name: "beta".into(), activity: 2, created: 2, attached: false, windows: vec![win(0, "b1"), win(3, "b2")] },
            Session { id: String::new(), name: "gamma".into(), activity: 3, created: 3, attached: false, windows: vec![win(0, "g1")] },
        ];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");
        state.expand();
        state.move_cursor(1);
        state.start_move();
        (state, config)
    }

    fn after_drop_tmux(alpha_windows: Vec<Window>) -> FakeTmux {
        let w = |i: u32, n: &str| Window { id: String::new(), index: i, name: n.into(), active: false };
        FakeTmux::with_gather(Gathered {
            sessions: vec![
                Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: alpha_windows },
                Session { id: String::new(), name: "beta".into(), activity: 2, created: 2, attached: false, windows: vec![w(0, "b1"), w(3, "b2"), w(4, "a")] },
                Session { id: String::new(), name: "gamma".into(), activity: 3, created: 3, attached: false, windows: vec![w(0, "g1"), w(1, "a")] },
            ],
            current: None,
            ..Default::default()
        })
    }

    #[test]
    fn handle_drop_moves_the_window_to_the_end_of_the_target_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-drop-{}", std::process::id()));
        let path = dir.join("config.toml");
        let (mut state, mut config) = drop_fixture(false, 2);
        let tmux = after_drop_tmux(vec![Window { id: String::new(), index: 1, name: "a".into(), active: true }]);

        handle_drop("beta", &mut state, &tmux, &mut config, &path);

        assert_eq!(*tmux.calls.borrow(), vec!["move-window:alpha:0:beta:3:after".to_string()]);
        assert!(state.moving_window().is_none());
        assert_eq!(state.selected_action(), Some(Action::SwitchWindow("beta".into(), 4)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_drop_arms_then_commits_the_last_window_of_an_unattached_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-drop-arm-{}", std::process::id()));
        let path = dir.join("config.toml");
        let (mut state, mut config) = drop_fixture(false, 1);
        let tmux = after_drop_tmux(vec![]);

        handle_drop("beta", &mut state, &tmux, &mut config, &path);
        assert!(tmux.calls.borrow().is_empty());
        assert_eq!(
            state.pending_window_move_warning(),
            Some("↵ again to move last window, closes session · Esc cancels")
        );

        handle_drop("beta", &mut state, &tmux, &mut config, &path);
        assert_eq!(*tmux.calls.borrow(), vec!["move-window:alpha:0:beta:3:after".to_string()]);
        assert!(state.pending_window_move_warning().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_drop_rearms_when_the_target_changes_after_arming() {
        let dir = std::env::temp_dir().join(format!("rolomux-drop-rearm-{}", std::process::id()));
        let path = dir.join("config.toml");
        let (mut state, mut config) = drop_fixture(false, 1);
        let tmux = after_drop_tmux(vec![]);

        handle_drop("beta", &mut state, &tmux, &mut config, &path);
        handle_drop("gamma", &mut state, &tmux, &mut config, &path);
        assert!(tmux.calls.borrow().is_empty(), "switching target must not commit the beta move");
        assert!(state.pending_window_move_warning().is_some());

        handle_drop("gamma", &mut state, &tmux, &mut config, &path);
        assert_eq!(*tmux.calls.borrow(), vec!["move-window:alpha:0:gamma:0:after".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_drop_uses_a_placeholder_when_the_source_session_is_attached_and_would_eject() {
        let dir = std::env::temp_dir().join(format!("rolomux-drop-placeholder-{}", std::process::id()));
        let path = dir.join("config.toml");
        let (mut state, mut config) = drop_fixture(true, 1);
        let tmux = after_drop_tmux(vec![Window { id: String::new(), index: 0, name: "(empty)".into(), active: true }]);

        handle_drop("beta", &mut state, &tmux, &mut config, &path);

        assert_eq!(
            *tmux.calls.borrow(),
            vec!["new-window:alpha".to_string(), "move-window:alpha:0:beta:3:after".to_string()]
        );
        assert!(state.pending_window_move_warning().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_kill_arms_then_confirms_a_session_kill() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-session-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["alpha".into(), "beta".into()], ..Default::default() }],
            ..Default::default()
        };
        let sessions = vec![sess("alpha"), sess("beta")];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("alpha");

        let tmux = FakeTmux::with_gather(Gathered { sessions: vec![sess("beta")], current: None, ..Default::default() });

        handle_kill(&mut state, &tmux, &mut config, &path);
        assert!(tmux.calls.borrow().is_empty(), "first press only arms, no tmux call yet");
        assert!(state.pending_kill_warning().is_some());

        handle_kill(&mut state, &tmux, &mut config, &path);
        assert_eq!(*tmux.calls.borrow(), vec!["kill-session:alpha".to_string()]);
        assert!(state.pending_kill_warning().is_none());
        assert_eq!(config.groups[0].members, vec!["beta".to_string()], "dead session scrubbed from group membership");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_kill_preserves_expand_state_of_an_unrelated_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-preserves-expand-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        let sessions = vec![sess("alpha"), sess("beta")];
        let mut state = PickerState::build(sessions, &config);
        state.focus_session("beta");
        state.expand();
        assert!(state.is_expanded("beta"), "sanity: beta starts expanded");
        state.focus_session("alpha");

        let tmux = FakeTmux::with_gather(Gathered { sessions: vec![sess("beta")], current: None, ..Default::default() });

        handle_kill(&mut state, &tmux, &mut config, &path); // arm
        handle_kill(&mut state, &tmux, &mut config, &path); // confirm

        assert_eq!(*tmux.calls.borrow(), vec!["kill-session:alpha".to_string()]);
        assert!(
            state.is_expanded("beta"),
            "killing alpha must not collapse beta, which was expanded transiently (remember_expanded_sessions is off by default, so this can only survive via a build_with_expanded snapshot, not config.expanded)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_kill_confirms_a_window_kill_on_a_non_last_window() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-window-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        let windows_before = vec![
            Window { id: String::new(), index: 0, name: "editor".into(), active: true },
            Window { id: String::new(), index: 1, name: "logs".into(), active: false },
        ];
        let sessions = vec![Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: windows_before }];
        let mut state = PickerState::build(sessions, &config);
        state.expand();
        state.move_cursor(2); // rows: [session, window 0 "editor", window 1 "logs"]

        let windows_after = vec![Window { id: String::new(), index: 0, name: "editor".into(), active: true }];
        let tmux = FakeTmux::with_gather(Gathered {
            sessions: vec![Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: false, windows: windows_after }],
            current: None,
            ..Default::default()
        });

        handle_kill(&mut state, &tmux, &mut config, &path); // arm
        assert!(!state.pending_kill_warning().unwrap().contains("exit tmux"), "non-last window is never risky");
        handle_kill(&mut state, &tmux, &mut config, &path); // confirm

        assert_eq!(*tmux.calls.borrow(), vec!["kill-window:alpha:1".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_kill_warns_of_ejection_when_killing_the_attached_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-session-risky-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        let sessions = vec![Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: true, windows: vec![Window { id: String::new(), index: 0, name: "w".into(), active: true }] }];
        let mut state = PickerState::build(sessions, &config);

        let tmux = FakeTmux::with_gather(Gathered { sessions: vec![], current: None, ..Default::default() });
        // FakeTmux's detach_on_destroy_off defaults to false ("on" / risky).

        handle_kill(&mut state, &tmux, &mut config, &path); // arm
        let warning = state.pending_kill_warning().expect("armed");
        assert!(warning.contains("exit tmux"), "attached session with detach-on-destroy on is risky: {warning}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_kill_on_the_only_window_of_an_attached_session_is_risky() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-only-window-risky-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        let sessions = vec![Session { id: String::new(), name: "alpha".into(), activity: 1, created: 1, attached: true, windows: vec![Window { id: String::new(), index: 0, name: "w".into(), active: true }] }];
        let mut state = PickerState::build(sessions, &config);
        state.expand();
        state.move_cursor(1); // the only window in alpha

        let tmux = FakeTmux::with_gather(Gathered { sessions: vec![], current: None, ..Default::default() });

        handle_kill(&mut state, &tmux, &mut config, &path); // arm
        let warning = state.pending_kill_warning().expect("armed");
        assert!(warning.contains("exit tmux"), "killing the only window of an attached session is risky: {warning}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_create_writes_config_and_returns_switch_action_on_tmux_success() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-create-ok-{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut config = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["alpha".into()], ..Default::default() }],
            ..Default::default()
        };
        let sessions = vec![sess("alpha")];
        let mut state = PickerState::build(sessions, &config);

        let pending = crate::model::PendingCreate {
            session_name: "newsess".into(),
            window_name: Some("editor".into()),
            placement: crate::model::CreatePlacement::BelowSelected { group: 0, member_index: 0 },
            source: None,
        };

        let tmux = FakeTmux::default();

        let action = commit_create(&pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["new-session:newsess:Some(\"editor\")".to_string()]);
        assert_eq!(action, Some(crate::model::Action::SwitchSession("newsess".to_string())));
        assert_eq!(config.groups[0].members, vec!["newsess".to_string(), "alpha".to_string()]);
        assert!(std::fs::metadata(&path).is_ok(), "config should be written to disk on success");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_new_window_creates_it_after_the_anchor_and_leaves_groups_alone() {
        let path = std::env::temp_dir().join(format!("rolomux-commit-new-window-{}", std::process::id())).join("config.toml");
        let mut config = Config::default();
        let mut state = PickerState::build(vec![sess("alpha")], &config);
        let pending = crate::model::PendingCreate {
            session_name: "alpha".into(),
            window_name: Some("build".into()),
            placement: crate::model::CreatePlacement::BelowWindow { index: 3 },
            source: None,
        };
        let tmux = FakeTmux::default();

        let action = commit_create(&pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["new-window:alpha:3:Some(\"build\")".to_string()]);
        assert_eq!(action, Some(crate::model::Action::SwitchSession("alpha".to_string())));
        assert!(std::fs::metadata(&path).is_err(), "no config write for a new window");
    }

    #[test]
    fn commit_break_out_moves_the_window_instead_of_creating_a_blank_session() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-break-out-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["alpha".into()], ..Default::default() }],
            ..Default::default()
        };
        let mut state = PickerState::build(vec![sess("alpha")], &config);
        let pending = crate::model::PendingCreate {
            session_name: "split".into(),
            window_name: None,
            placement: crate::model::CreatePlacement::BelowSelected { group: 0, member_index: 0 },
            source: Some(crate::model::BreakOutSource { session: "alpha".into(), index: 2, window_name: "logs".into() }),
        };
        let tmux = FakeTmux::default();

        let action = commit_create(&pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["break-out:alpha:2:split".to_string()]);
        assert_eq!(action, Some(crate::model::Action::SwitchSession("split".to_string())));
        assert_eq!(config.groups[0].members, vec!["split".to_string(), "alpha".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_create_writes_no_config_and_stays_open() {
        let dir = std::env::temp_dir().join(format!("rolomux-commit-create-fail-{}", std::process::id()));
        let path = dir.join("config.toml");

        let mut config = Config {
            groups: vec![Group { name: "WORK".into(), members: vec!["alpha".into()], ..Default::default() }],
            ..Default::default()
        };
        let sessions = vec![sess("alpha")];
        let mut state = PickerState::build(sessions, &config);

        let pending = crate::model::PendingCreate {
            session_name: "newsess".into(),
            window_name: None,
            placement: crate::model::CreatePlacement::BelowSelected { group: 0, member_index: 0 },
            source: None,
        };

        let tmux = FakeTmux::default().with_new_session_fails(true);

        let action = commit_create(&pending, &tmux, &mut config, &path, &mut state);

        assert_eq!(*tmux.calls.borrow(), vec!["new-session:newsess:None".to_string()]);
        assert_eq!(action, None, "tmux failure yields no switch action");
        assert_eq!(config.groups[0].members, vec!["alpha".to_string()], "no membership written on tmux failure");
        assert!(!state.dirty, "state must not be marked dirty on tmux failure");
        assert!(std::fs::metadata(&path).is_err(), "config must not be written to disk on tmux failure");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_kill_on_an_unattached_session_is_never_risky_even_with_detach_on_destroy_on() {
        let dir = std::env::temp_dir().join(format!("rolomux-kill-unattached-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        let sessions = vec![sess("alpha")];
        let mut state = PickerState::build(sessions, &config);

        let tmux = FakeTmux::with_gather(Gathered { sessions: vec![], current: None, ..Default::default() });

        handle_kill(&mut state, &tmux, &mut config, &path); // arm
        let warning = state.pending_kill_warning().expect("armed");
        assert!(!warning.contains("exit tmux"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
