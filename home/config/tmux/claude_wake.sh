#!/usr/bin/env bash
# Window $1 just came into sight: wakes the dormant claudes in it ahead of the first keystroke (claude_sessions' README, "Dormancy").
set -u
for p in $(tmux list-panes -t "$1" -F '#{pane_pid}'); do
	for c in $(cat /proc/$p/task/$p/children 2>/dev/null); do # pane closed mid-loop
		[[ $(cat /proc/$c/comm 2>/dev/null) == .claude-unwrapp ]] || continue # nvim catches SIGUSR1 too, and dies on SIGUSR2
		caught=$(awk '/^SigCgt:/ {print $2}' /proc/$c/status 2>/dev/null) || continue # exited mid-loop
		if (( 0x$caught & 1 << 9 )); then # catches SIGUSR1: a claude that can go dormant
			kill -USR2 "$c" 2>/dev/null # exited mid-loop
		fi
	done
done
