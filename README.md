# rolomux

![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust&logoColor=white)
![TUI](https://img.shields.io/badge/TUI-ratatui-1f6feb)
![License](https://img.shields.io/badge/license-MIT-green)
![Platform](https://img.shields.io/badge/platform-macOS%20(Apple%20Silicon)-lightgrey)
![Vibe coded](https://img.shields.io/badge/vibe%20coded-100%25-ff69b4)

A slick tmux session picker that sorts your sessions into color-coded groups for a tidier terminal.

Your terminal is your workshop. In a well-kept workshop, every tool has a home and goes back there when the job is done. Rolomux gives every tmux session the same treatment: active projects on the workbench, everything else on the shelf.

![rolomux session picker: sorting a session into place, expanding its windows, and jumping directly into one](docs/images/organize.gif)

## Install

```sh
brew install jeffdt/tap/rolomux
```

Then add a keybind to `~/.tmux.conf` to pop it open:

```tmux
bind s display-popup -E -B -w 84 -h 60% "exec rolomux"
```

Reload tmux and press `prefix + s`.

You can use other popup dimensions, but these work well to start. `-h` also accepts a fixed line count (e.g. `-h 30`) instead of a percentage.

tmux 3.8 and later give popups a grey background by default, which makes rolomux's dimmed hints and footer hard to read. Reset popups to your terminal background:

```tmux
set -g popup-style "bg=default"
set -g popup-border-style "bg=default"
```

This affects every popup. To change only rolomux's, add `-s "bg=default"` to its `display-popup` bind instead.

## Quick start
1. Press `prefix + s` to open rolomux. All of your sessions start out in a group called `INBOX`.
2. Move a few sessions around with `⇧J` and `⇧K`.
3. Press `g` to raise the cursor to group altitude.
4. Press `n` to create a new group. Call it `PROJECTS`, then press `Esc` to return to the picker.
5. Move a session into `PROJECTS` with `⇧J` and `⇧K`.
6. Try creating a few more groups, reordering the groups themselves, and changing their colors.
7. Press `d` on a session to mark it dormant, then `f` to enter focus mode and watch it drop out of view. Press `f` again to bring it back.

New sessions arrive in INBOX. Over time, you sort, group, and reorder them until your workspace feels the way you want it to.

## How it works

- **Create your groups.** Press `g` to raise the cursor to group altitude, where you can create, rename and color code your groups while your sessions stay visible below.
- **Sort your sessions.** Move your sessions between groups with `⇧J`/`⇧K`. Once sorted, they stay there, in that order.
  New sessions collect in an inbox until you're ready to sort them.
  Groups and their ordering persist across tmux restarts, and they stick around until you delete them.
- **Dim sessions, then focus past them.** Press `d` to mark a session dormant; it stays in place but renders in a dimmed state to indicate that you're not actively working with it. Press `f` to enter focus mode, hiding dormant sessions and any group left with nothing visible in it; press `f` again to show everything. Dormant sessions are still fully usable when shown, and focus mode helps you understand your workspace at a glance. `d` also works on an individual window within an expanded session -- its own dormant flag is independent of the session's, shown with strikethrough, and hidden by focus mode unless it's the session's active window (which always stays visible, the same exemption that keeps your attached session visible).
- **Expandable trees.** Each session can be expanded to peek at the list of windows inside it or jump straight to a specific window.
- **Lightweight.** One tmux query per launch. No hooks or background processes keeping track of your sessions while you work.
- **Fuzzy search built in.** Press `/` to filter sessions by name. If this is your preferred way of working, tweak the settings to always launch in search mode.
- **Tune the colors.** Press `,` to open Settings and tune the color of the application border, palette used for group headers, and more. Uses your terminal's ANSI colors to ensure it harmonizes with your existing terminal themes.

**Note:** rolomux depends on (and promotes) good tmux hygiene.
Get in the habit of naming your sessions and windows so you can make sense of them later.
You can reinforce this habit with your binds for creating sessions and windows, immediately prompting you for the name at creation time:
```tmux
bind c new-window -c "#{pane_current_path}" \; command-prompt -I "" "rename-window '%%'"
bind C new-session \; command-prompt -I "" "rename-session '%%'" \; command-prompt -I "" "rename-window '%%'"
```

## Keys

| Key | Action |
| --- | --- |
| `↵` | Switch to the selected session/window and close |
| `1`-`9`, `0` | Switch to session 1-10 immediately (`0` = the 10th; see **Jump keys** to start at `0` instead) |
| `M-1`-`M-9`, `M-0` | Switch to session 11-20 immediately (Option/Alt; `M-1` = 11th ... `M-0` = 20th) |
| `j` / `k` | Move the cursor, wrapping between the top and bottom (also `↓` / `↑`) |
| `l` / `→` | Expand a session's window tree |
| `h` / `←` | Collapse a session's window tree |
| `z` | Expand or collapse window trees for all sessions |
| `⇧J` / `⇧K` | Move the selected session or window up/down (also `⇧↓` / `⇧↑`): a session row reorders within its group or crosses into the neighboring group; a window row reorders within its session or crosses into the neighboring session. Both wrap around at the top/bottom of the list. |
| `r` | Rename the selected session or window |
| `x` | Kill the selected session or window (press again to confirm) |
| `a` | Open the agent view: every CLI agent pane grouped by state; a number (`1`-`9`, `0`, `⌥1`-`⌥0`, up to 20) or `↵` jumps to its pane, `s` flips newest/oldest first, `g` cycles states/attention/flat/groups layouts, `d` parks the selected agent (hidden by focus mode), `p` pins the selected agent to the top, `w` hides or shows working agents, `r` reloads agent state, `f`/`⇧F` work as in the tree, `/` searches agents, `a` returns |
| `g` | Raise the cursor to group altitude |
| `n` | Create a new session and switch to it; on a window row, create a new window below it instead |
| `b` | Break the selected window out into a new session (placed below its old one) and switch to it; on a session, break it out into a new group placed below its old one |
| `m` | Move the selected window to another session: pick it with `j`/`k` and `Enter`, press its session number, or `/` to search. The window lands at the end of that session, ready to nudge with `⇧J`/`⇧K`. On a session row, `m` files the session into the group you pick with `j`/`k` and `Enter`. |
| `⇧N` | Create one level up from `n`: a new empty group below the selected session's group, or a new session when the cursor is on a window |
| `,` | Open settings |
| `d` | Toggle dormant (dim) on the selected session, or the selected window if the cursor is on one |
| `Ctrl-d` | Undormant the selected session and all of its windows |
| `⇧D` | Undormant every session and window in the picker |
| `f` | Toggle focus mode (hide dormant sessions and empty groups) |
| `⇧F` | Peek: temporarily show what focus mode hides, without saving it |
| `/` | Enter search mode (type to filter, `↵` switch, `Esc` back) |
| `?` | Show every shortcut for the current altitude or mode (works at session altitude, group altitude, and in settings; `Esc`/`q`/`?` closes it) |
| `q` / `Esc` | Quit |

`M-` is Meta (Option on macOS).
Your terminal must send Option as Meta: in Ghostty set `macos-option-as-alt = true` (iTerm2: "Left Option key → Esc+"; Terminal.app: "Use Option as Meta key").
On Linux it is automatic.

When a session is at the top of its group, `⇧K` jumps it up to the group above it; when it's at the bottom, `⇧J` drops it into the group below it. The same idea applies one level down: expand a session and put the cursor on a window, and `⇧J`/`⇧K` reorders that window within its session, crossing into the neighboring session's last/first slot at the edge. Moving a session's very last window would destroy that session, so rolomux only ever does that automatically when it's provably safe (no attached client, or one that tmux will gracefully switch elsewhere via `detach-on-destroy off`); otherwise it asks you to press the same key again to confirm, or -- if confirming would eject someone's attached client -- quietly leaves a placeholder window behind instead of destroying the session at all.

Every `⇧J`/`⇧K` press also flashes a brief `▲`/`▼` next to whichever row(s) just moved (sessions, windows, and groups alike) -- right before a session's metadata, or after a window's or group's name -- fading out after about a second.

### Groups

![rolomux group altitude: creating a group, coloring it, moving a session into it, and reordering it to the top](docs/images/groups.gif)

Press `g` to raise the cursor to group altitude: the cursor moves up onto group headers while your sessions stay visible underneath, dimmed to show they're not the current focus. Group structure (create, rename, recolor, reorder, delete) all happen in place, with your sessions still on screen for reference. `g` or `Esc` descends back to exactly the session or window you were on.

| Key | Action |
| --- | --- |
| `j` / `k` | Navigate between group headers, wrapping between the first and last group (also `↓` / `↑`) |
| `⇧J` / `⇧K` | Reorder the selected group down / up (also `⇧↓` / `⇧↑`) |
| `r` | Rename the selected group |
| `n` | Create a new group below the selected one, name it, then optionally name its first session |
| `c` | Cycle the selected group's header color |
| `x` | Delete the selected group (press again to confirm; its sessions fall back to the inbox group) |
| `↵` | Descend into the selected group, landing on its first session |
| `/` | Enter search |
| `Esc` / `g` | Back to session altitude |
| `q` | Quit the picker |

As you create groups, they'll be assigned a color from your terminal theme (cyan, green, yellow, magenta, blue, red, white); new groups rotate through them, `c` flips a group's color, and empty groups show grayed out until you fill them.

The inbox can be renamed and recolored like any other group, but it always stays last and can't be reordered or deleted.

You don't have to raise to group altitude just to add a group: at session altitude, `⇧N` names a new group and drops it in below the group of whichever session the cursor is on, without leaving the session list. Either way, once the group is named you're offered its first session; press `Esc` to leave the group empty. To start a group with an existing session instead, press `b` on that session.

`n` creates at the cursor's altitude and `⇧N` one level up. On a session, `n` creates a brand new tmux session: you're prompted first for a session name, then optionally for a window name (leave it blank and press `↵` to skip and let tmux name it), and rolomux switches you straight to the new session once it's created. On a window, `n` prompts for just a window name and switches you to the new window, placed below the highlighted one. New sessions and groups likewise land just below the highlighted session or group.

### Search

![rolomux fuzzy search: typing a partial match narrows and re-ranks results live](docs/images/search.gif)

Press `/` to enter search mode.
Type any part of a session name; results are ranked best-match-first, with the top result auto-selected as you type.
`Enter` switches to the highlighted session or window; `Esc` returns to picker mode with the cursor left on the same match.
Move within results with `↑`/`↓` (or `Ctrl-n`/`Ctrl-p`, `Ctrl-j`/`Ctrl-k`), wrapping between the first and last match.
`Backspace` deletes the last character, `Ctrl-W` (or `Option/Alt` + `Backspace`) deletes the last word, and `Ctrl-U` clears the query.
`→` (or `Ctrl-L`) expands the highlighted session's window tree and `←` (or `Ctrl-H`) collapses it -- `h`/`l` themselves still just type into the query, since search never wants to steal an ordinary filter character.

While searching, section headers and jump numbers (sessions 1-20) are still hidden, but the tree otherwise behaves like picker mode: expand a session to select and switch to one of its windows directly.
If focus mode is on, search results exclude dormant sessions, and the footer shows how many are currently hidden.
Turn on the **Search window names** setting to match window names too.

`rolomux --search` opens the popup straight into search, and `rolomux --picker` opens it in picker mode. Without either flag the popup opens in the picker, so two binds can open different modes:

```tmux
bind s display-popup -E -B -w 84 -h 60% "exec rolomux --picker"
bind / display-popup -E -B -w 84 -h 60% "exec rolomux --search"
```

### Dormant sessions and focus mode

![rolomux focus mode: marking a few sessions dormant, then narrowing the whole workspace down to what matters right now](docs/images/focus.gif)

Press `d` to mark the selected session dormant.
It will render in a dimmed state as a visual cue of your paused work.
Dormant sessions are still fully usable, and by default they also get assigned jump numbers.
In Settings, change **Number dormant sessions** to **No** if you want dormant sessions to be skipped when jump numbers are assigned.

Once you have a few sessions marked dormant, you can press `f` to enter focus mode.
In focus mode, both dormant sessions and empty groups disappear from view altogether.
This is a powerful tool when you cannot afford distractions luring you away from your priorities.
You will see a small reminder like `Focused: 8 sessions hidden` while focus mode is active.

Dormant sessions and focus mode persist across popups until turned off.
Press `f` again to exit focus mode and everything will be restored exactly as it was.
To grab a hidden session just this once, press `⇧F` to peek: everything shows, but the next popup opens in focus mode again.
Press `d` again on a dormant session to mark it active again.
`Ctrl-d` wakes up the selected session and every one of its windows in one press, and `⇧D` is the nuclear option: it clears every dormant flag in the picker at once, instantly and with no confirmation.

Think of this as one more tool in your kit to keep your workbench clear and your focus intact.

#### Marking dormant from the command line

Scripts and agents can set the same flags without opening the picker: `rolomux sleep <session>` or `rolomux sleep <session>:<window>` (the window by index or name), and `rolomux wake` with the same targets to clear them.
Session and window flags stay independent, just as with `d` in the picker.

#### Cycling without the picker

`rolomux --next` and `rolomux --prev` switch straight to the next or previous non-dormant session in picker order, wrapping around at the ends, without opening the popup.
Bind them in `~/.tmux.conf` to hop between sessions that might need you. For a single hop per prefix press, the plain form is enough:

```tmux
bind N run-shell -b "rolomux --next"
bind P run-shell -b "rolomux --prev"
```

To keep tapping after one prefix press (`-r`), add `--target-only`. rolomux then writes the target to the `@rolomux_target` option and the binding does the switch itself; a switch made by rolomux directly would drop tmux out of the prefix table and end the repeat. This needs tmux 3.2+:

```tmux
bind -r C-n set -gu @rolomux_target \; run-shell "rolomux --next --target-only" \; run-shell -C 'switch-client -t "#{@rolomux_target}"'
bind -r C-p set -gu @rolomux_target \; run-shell "rolomux --prev --target-only" \; run-shell -C 'switch-client -t "#{@rolomux_target}"'
```

If the repeat window closes before your next tap, raise tmux's `repeat-time` (500ms by default), e.g. `set -g repeat-time 800`.

### Agent status

![rolomux agent view: every agent grouped by state with what each one asks or said, then a jump straight to the one waiting on you](docs/images/agents.gif)

rolomux shows a badge for each CLI agent on its window and session rows: a red `?` when the agent is waiting on you, a yellow `✓` when it's done and it's your move, a blue `◌` when it has ended its turn but background work or a scheduled task will wake it (watching, no need for you), and a blue `✻` while it's working (the **Working animation** setting changes this one).
Agents in dormant sessions, windows or parked panes show a gray badge instead. Turn the badges off with the **Agent badges** setting.

Press `a` for the agent view, which lists every agent pane grouped by state, newest in its state first, or open it directly with a tmux bind such as `bind a display-popup -E -B -w 84 -h 60% "exec rolomux --agents"`. `s` sorts oldest first instead, `g` cycles to a needs-attention layout (blocked and done together) then one flat list in that order, then a list grouped by your session groups, `d` parks (or unparks) the selected agent, which comes back on its own once it changes state, and `w` hides agents that are working or watching so only the ones waiting on you are listed; `s`, `g` and `w` are remembered. `p` pins (or unpins) the selected agent: pinned agents stay at the top with the first numbers, through focus mode, parking and `w`. With the Stale after setting on, blocked or done agents untouched for longer than it move to a STALE section near the bottom, still listed and numbered. The view refreshes every 0.5 seconds, so agents move between sections as their state changes; it holds off for a few seconds after each keypress so rows don't shift while you navigate, and `r` reloads right away. `/` searches the listed agents by session name and title, `↵` jumps to the match and `Esc` returns to the view. A `●` marks the window you opened it from. Working agents are animated, and in the states and attention layouts they sit at the bottom of the view, apart from the ones that need you, with watching agents (a WATCHING section, which never goes stale) just above them.
Focus mode works there the same as in the tree: `f` hides parked agents and agents in dormant sessions and windows, which otherwise drop to a DORMANT section at the bottom of the list (listed dimmed), and `⇧F` peeks. If focus mode is hiding an agent that's waiting on you, the footer says so in red, for example `1 blocked`.

| Grouped by state (default) | Flat, `g` twice |
|---|---|
| ![agent view grouped into BLOCKED, DONE and WORKING sections](docs/images/agents-grouped.png) | ![agent view as one list, newest first, with a state-colored glyph per row](docs/images/agents-flat.png) |

Any agent can opt in by setting a tmux pane option from its hooks, which requires tmux 3.1+: `tmux set -p -t "$TMUX_PANE" @rolomux_agent_state waiting|done|working`. Clear it with `tmux set -pu -t "$TMUX_PANE" @rolomux_agent_state`. Optionally set `@rolomux_agent_since` to the Unix time the state began, `@rolomux_agent_note` to a one-line note, `@rolomux_agent_bg` to a count of running background tasks, and `@rolomux_agent_title` to a name shown in place of the window name.

Claude Code sessions running in tmux appear in the agent view on their own, with no setup, in the right state (including sessions you renamed or moved between tmux sessions). Each shows how long it has been in its state and any title you gave it with `/rename`. The hook script below is optional and adds a short note for the selected agent (what it asks, what it said, or your last prompt), a marker for agents with background tasks running, and detection of agents waiting on a scheduled task. Install the hook script and merge its hooks into `~/.claude/settings.json` (needs `jq`; your other hooks are kept, a backup is saved as `settings.json.bak`, nothing changes if a step fails, and rerunning it upgrades in place):

```sh
base=https://raw.githubusercontent.com/jeffdt/rolomux/main/contrib/claude-code
mkdir -p ~/.claude/hooks
curl -fsSL "$base/rolomux-agent-state.sh" -o ~/.claude/hooks/rolomux-agent-state.sh
chmod +x ~/.claude/hooks/rolomux-agent-state.sh
s=~/.claude/settings.json
[ -s "$s" ] || echo '{}' > "$s"
curl -fsSL "$base/hooks.json" -o "$s.rolomux-hooks" &&
  jq --slurpfile add "$s.rolomux-hooks" '
    .hooks = reduce ($add[0].hooks | to_entries[]) as $e (.hooks // {};
      .[$e.key] = [(.[$e.key] // [])[]
        | .hooks |= map(select(.command | tostring | contains("rolomux-agent-state") | not))
        | select(.hooks | length > 0)] + $e.value)' "$s" > "$s.new" &&
  cp "$s" "$s.bak" && mv "$s.new" "$s"
rm -f "$s.rolomux-hooks" "$s.new"
```

The script and hooks live in [`contrib/claude-code`](contrib/claude-code).
Agents that report only through hooks (not Claude Code) appear after their next hook fires, for example the next time you send them a prompt.

### Settings

![rolomux settings: behavior, color, and appearance preferences, with a changed setting marked](docs/images/settings.png)

Press `,` to open Settings, a full-screen view of picker-wide preferences, grouped into three colored sections. A description of the currently selected setting is always shown at the bottom. Any setting you've changed from its default is marked with a yellow `•`, and `r` puts it back.
Each row shows a jump number in its gutter; pressing it jumps straight to that row and flips it, the same as moving there with `j`/`k` and pressing `Enter` -- handy for a setting you flip on and off often, like **Remember expanded sessions**.

**Behavior**

- **Number dormant sessions.** Whether visible dormant sessions are included in jump numbering (sessions 1-20).
- **Jump keys.** `1-0` by default: `1`-`9` then `0`, and `⌥1`-`⌥9` then `⌥0`. Set it to `0-9` to start every numbered list (sessions, agents, Settings rows) at `0`, so `0` reaches the first target and `⌥9` the 20th.
- **Remember expanded sessions.** Off by default (every popup starts fully collapsed). When on, expanding or collapsing a session's window tree (`l`/`h`/`z`) persists across popups, so the sessions you're actively jumping between stay expanded.
- **Clear dormant on attach.** Off by default. When on, opening rolomux while attached to a dormant session or window clears that flag, so you don't have to remember to press `d` yourself.
- **Session metadata.** Whether the row's trailing timestamp shows time since last activity (**Recency**, default), time since the session was created (**Age**), or is omitted entirely (**Hidden**).
- **Show shortcuts.** Whether the footer's key-shortcut legend is always visible (**On**, default), or hidden entirely (**Off**) -- press `?` any time for the full shortcut list regardless of this setting.
- **Search window names.** Off by default. When on, search also matches window names: a session that matches only through a window shows just that window beneath it, already selected, so `Enter` jumps straight to it.

**Colors**

- **Border color.** How rolomux's own border frame color is chosen: always use one Static color (default), Rotate through the palette each time the popup opens, or pick a Random one each time.
- **Palette.** Which of the 16 colors from your terminal theme Border color and New group color draw from when set to Rotate or Random. Dims while both are Static.
- **New group color.** How a newly created group picks its header color: Rotate through the palette in order, pick a Random color each time, or always use one Static color.
- **Shortcut highlight color.** The color used to highlight keys in the shortcut legend.

**Appearance**

- **Inbox icon.** The glyph shown before the inbox group's header. Cycle through a curated set with `h`/`l`.
- **Caret style.** The glyph used for the inline text caret when renaming, creating, or searching: a thin bar (default), an underline, or a solid block.
- **Caret blink.** Off by default (the caret stays solid). When on, the caret blinks.
- **Background badge.** The glyph that marks agents with background tasks still running in the agent view. Cycle through ↻, ⧗ and ◔ with `h`/`l`.
- **Agent badges.** On by default. Whether session and window rows show agent badges, in the tree and in search. The agent view is unaffected.
- **Working animation.** How a working agent is drawn: Twinkle (default), Pie, Braille, Notes or Dice. It moves in the agent view and shows a still frame in the tree and search.
- **Stale after.** Off by default. How long a blocked or done agent sits before it moves to the STALE section of the agent view: 1h, 3h, 6h, 12h or 24h.
- **Auto refresh.** On by default. Whether the agent view refreshes on its own every 0.5 seconds. Off, it reloads only when you press `r`.

| Key | Action |
| --- | --- |
| `j` / `k` | Move between rows, wrapping between the first and last row (also `↓` / `↑`) |
| `h` / `l` | Cycle a value / expand-collapse a color picker (also `←` / `→`) |
| `Space` / `Enter` | Toggle or activate the selected row |
| `1`-`9`, `0`, `M-1`-`M-8` | Jump directly to a row by its gutter number and activate it (`0` = the 10th row, `M-1`-`M-8` = rows 11-18) |
| `c` | Cycle the selected color row |
| `r` | Reset the selected row to its default |
| `R` | Reset every setting to its default (press twice to confirm; groups and sessions are untouched) |
| `Esc` / `q` / `,` | Back to the picker |

## Configuration

Groups, session state, and settings persist to `~/.config/rolomux/config.toml`. You normally don't edit this by hand; rolomux updates it automatically as you work.

**Note:** rolomux tracks each session by its tmux session id in this file, so renaming a session won't lose any of its rolomux state.

## Motivation

Agent-driven development has stretched our expectations on parallelism/multitasking to the extreme, and the biggest challenge is now context switching and staying organized.
And while there are brand new tools popping up every day to launch and manage agents, tmux is an extremely mature, stable, and full-featured app that solved parallelism decades ago.
It just lacks a few key qualities for keeping things organized.
It isn't going to become vaporware, it's not going to have weird bugs that nobody catches because the userbase is too small, and its APIs are stable and easy for an agent to manipulate.
It makes more sense to solve that organization gap than to throw it away and build some new tool altogether.

## Design philosophy

I want this tool to be fun to use, nice to look at, unobtrusive, and low-commitment.
It places a high value on aesthetics but remembers it is a productivity tool first and foremost.
It doesn't hook into your tmux session and watch for sessions being created or destroyed; it relies on live data available at the time it's invoked.
It stores everything in a simple TOML file you could hand-edit if you desire, but should never have to.
It's minimalist and clean in presentation and prefers to spend its complexity on customization.
As a tool intended to be used all day every day, it should aim for zero friction.
If a workflow takes two keystrokes instead of one, there would ideally be a setting that makes it one keystroke, for the people that plan to invoke that workflow every time they launch it.
It favors your existing terminal palette over complete color customization to ensure it always feels like a "native" tool and not something bolted on later.
Any new features must make the tool easier or more fun to use.
Bloat is an enemy that must be actively kept at bay.

## Development

```sh
cargo build
cargo test
cargo run
```

This repo also ships two Claude Code skills for working on it visually:
`mockup`, for comparing ANSI mockups of a design change before
implementing it, and `live-preview`, for popping the freshly built binary
open in a real tmux window once a feature is done. Both come from the
`tui-utils` plugin:

```
/plugin marketplace add jeffdt/tui-utils
/plugin install tui-utils@tui-utils
```

## Disclaimer

This project was fully vibe coded. Use at your own risk.

rolomux is designed and tested for one tmux client attached to one session at a time.
Running multiple terminals attached to different sessions simultaneously may or may not work; it isn't a tested or supported scenario.

rolomux is designed for dark terminal themes. It does not currently support light themes (the selected row can be unreadable), but support has been considered: see [#236](https://github.com/jeffdt/rolomux/issues/236).

## License

MIT
