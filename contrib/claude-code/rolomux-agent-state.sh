#!/bin/sh
# Reports this Claude Code session's state to rolomux through tmux pane options.
[ -n "$TMUX_PANE" ] || exit 0
input=$(cat)
field() { printf '%s' "$input" | jq -r "$1" 2>/dev/null; }
# tmux reads a trailing ; as a command separator, so escape it.
opt() { case $2 in *';') set -- "$1" "${2%;}\\;" ;; esac; tmux set -p -t "$TMUX_PANE" "$1" "$2"; }
unset_opt() { tmux set -pu -t "$TMUX_PANE" "$1"; }
# Flattens whitespace and keeps the head and tail of long text: tmux rejects
# commands over about 16KB, and the closing question is usually at the end.
text='gsub("\\s+"; " ") | if length > 3000 then .[:1500] + " … " + .[-1500:] else . end'
# What rolomux shows: the state, plus whether background tasks are running.
shown() { tmux display -p -t "$TMUX_PANE" '#{@rolomux_agent_state}#{?@rolomux_agent_bg,+,}'; }
# A /rename title rides on SessionStart and UserPromptSubmit; no hook fires on the rename itself.
title() { t=$(field ".session_title // empty | $text"); if [ -n "$t" ]; then opt @rolomux_agent_title "$t"; else unset_opt @rolomux_agent_title; fi; }
questions() { field "[.tool_input.questions[]?.question] | join(\" · \") | $text"; }
before=$(shown)
case "$1" in
  start|end)
    # Compaction (even mid-turn) also fires SessionStart; it is not a new session.
    [ "$(field .source)" = compact ] && exit 0
    for o in @rolomux_agent_state @rolomux_agent_note @rolomux_agent_bg @rolomux_agent_cron @rolomux_agent_since @rolomux_agent_prompt @rolomux_agent_title @rolomux_agent_wants; do unset_opt "$o"; done
    [ "$1" = start ] && title
    exit 0 ;;
  prompt)
    p=$(field ".prompt | $text")
    opt @rolomux_agent_state working; unset_opt @rolomux_agent_bg; title
    # A subagent's report arrives as a prompt; keep showing what you asked.
    case "$p" in '<agent-message'*|'<task-notification'*) opt @rolomux_agent_note "$(tmux show -pqv -t "$TMUX_PANE" @rolomux_agent_prompt)" ;; *) opt @rolomux_agent_note "$p"; opt @rolomux_agent_prompt "$p" ;; esac ;;
  tool)
    # Back to work after a question, a permission, or a Stop that fired mid-turn: show your prompt again.
    case "$before" in working*) ;; *) opt @rolomux_agent_note "$(tmux show -pqv -t "$TMUX_PANE" @rolomux_agent_prompt)" ;; esac
    opt @rolomux_agent_state working; unset_opt @rolomux_agent_wants ;;
  ask) opt @rolomux_agent_state waiting; opt @rolomux_agent_note "$(questions)" ;;
  permission)
    # Auto mode can still approve a request after this fires, so only stash the note;
    # the agent is blocked once the dialog's notification arrives.
    # AskUserQuestion can also raise a permission request; keep its questions.
    if [ "$(field .tool_name)" = AskUserQuestion ]; then opt @rolomux_agent_wants "$(questions)"
    else opt @rolomux_agent_wants "wants $(field .tool_name)"; fi ;;
  dialog)
    opt @rolomux_agent_state waiting
    w=$(tmux show -pqv -t "$TMUX_PANE" @rolomux_agent_wants); [ -n "$w" ] && opt @rolomux_agent_note "$w" ;;
  notify) opt @rolomux_agent_state waiting ;;
  stop)
    opt @rolomux_agent_state 'done'
    opt @rolomux_agent_note "$(field ".last_assistant_message // \"\" | $text")"
    n=$(field '.background_tasks | length')
    if [ "${n:-0}" -gt 0 ] 2>/dev/null; then opt @rolomux_agent_bg "$n"; else unset_opt @rolomux_agent_bg; fi
    c=$(field '.session_crons | length')
    if [ "${c:-0}" -gt 0 ] 2>/dev/null; then opt @rolomux_agent_cron "$c"; else unset_opt @rolomux_agent_cron; fi ;;
esac
[ "$(shown)" = "$before" ] || opt @rolomux_agent_since "$(date +%s)"
exit 0
