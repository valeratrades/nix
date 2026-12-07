#!/usr/bin/env bash
# Window $1 just came into sight: wakes the claudes in it that claude_sessions froze or hibernated (see its README).
set -u
now=$(date +%s)
tmux list-panes -t "$1" -F '#{pane_id} #{pane_pid} #{pid}' | while read -r pane p server; do
	tmux set -p -t "$pane" @claude_seen "$now"
	mark="$XDG_RUNTIME_DIR/claude-hibernate/$server$pane"
	if mv -T "$mark" "$mark.woken" 2>/dev/null; then # only the waker that wins the rename signals: the loop waits once per hibernation
		tmux wait-for -S "claude-wake-$server$pane"
	fi
	for c in $(cat /proc/$p/task/$p/children 2>/dev/null); do # pane closed mid-loop
		scope=$(cut -d: -f3 /proc/$c/cgroup 2>/dev/null) || continue # exited mid-loop
		if grep -qx 'frozen 1' "/sys/fs/cgroup$scope/cgroup.events" 2>/dev/null; then
			systemctl --user thaw "${scope##*/}"
		fi
	done
done
