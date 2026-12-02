#alias tmux="TERM='alacritty-direct' tmux"
function ta
	tmux has-session -t $argv[1] 2>/dev/null; or set argv[1] "*$argv[1]" # starred favorites
	tmux attach -t $argv
end
complete -c ta -w tmux
function tl --wraps 'tmux ls'; tmux ls $argv; end
function tks --wraps 'tmux kill-server'; tmux kill-server $argv; end

function tkc --description "Kill the current tmux session"
	if test -z "$TMUX"
		echo "Not in a tmux session."
		return 1
	end
	tmux kill-session -t (tmux display-message -p '#{session_name}')
end

function tk --description "Kill tmux session + direnv deny its root"
	if test (count $argv) != 1
		echo "Usage: tk <session_name>"
		return 1
	end
	set requested_session $argv[1]
	set root (tmux display-message -p -t "$requested_session" "#{session_path}"); or return
	tmux kill-session -t "$requested_session"; or return
	while not test -e "$root/.envrc" # direnv deny walks up to the nearest .envrc and fails when there is none
		test "$root" = /; and return 0
		set root (path dirname $root)
	end
	direnv deny "$root"
end

function tmux_new_session_base
	argparse 'a/allow' 'm/math' 'd/detach' -- $argv
	or return 1

	set -l cs_cmd 'cs'
	if set -q _flag_a
		set cs_cmd 'cs -a'
	end
	if set -q _flag_d
		set cs_cmd "$cs_cmd -d"
	end
	set -l detach (set -q _flag_d; and echo 1; or echo 0)
	set -l math_workspace (set -q _flag_m; and echo 1; or echo 0)
	set -l args $argv

	# only nesting is refused; building a detached session from inside tmux is fine
	if test -n "$TMUX"; and test $detach = 0
		echo "Already in a tmux session."
		return 1
	end
	if test -n "$args[2]"
		cd $args[2]; or return 1
	end
	set -l SESSION_NAME (basename (pwd))
	if test -n "$args[1]"
		set SESSION_NAME $args[1]
	end
	set SESSION_NAME (echo "$SESSION_NAME" | sed 's/\./_/g')
	# add tmp- prefix if any ancestor directory is named "tmp" and session name doesn't already start with it
	if not string match -q 'tmp-*' -- "$SESSION_NAME"
		set -l current_path (pwd)
		while test "$current_path" != "/"
			if test (basename "$current_path") = "tmp"
				set SESSION_NAME "tmp-$SESSION_NAME"
				break
			end
			set current_path (dirname "$current_path")
		end
	end
	if tmux has-session -t "=$SESSION_NAME" 2>/dev/null; or tmux has-session -t "=*$SESSION_NAME" 2>/dev/null
		echo "Session $SESSION_NAME already exists."
		return 1
	end

	# Source window
	tmux new-session -d -s "$SESSION_NAME" -n "source"
	if test $math_workspace = 1
		tmux send-keys -t "$SESSION_NAME:source.0" 'typst_workspace' Enter
	else
		tmux send-keys -t "$SESSION_NAME:source.0" 'nvim .' Enter
	end

	# Build window
	tmux new-window -t "$SESSION_NAME" -n "build"
	tmux send-keys -t "$SESSION_NAME:build.0" "$cs_cmd ." Enter
	tmux split-window -h -t "$SESSION_NAME:build"
	tmux send-keys -t "$SESSION_NAME:build.1" "$cs_cmd ." Enter
	tmux split-window -v -t "$SESSION_NAME:build.1"
	tmux send-keys -t "$SESSION_NAME:build.2" "$cs_cmd .; clear" Enter
	tmux resize-pane -t "$SESSION_NAME:build.2" -D 30
	tmux select-pane -t "$SESSION_NAME:build.0"

	# Tmp window
	tmux new-window -t "$SESSION_NAME" -n "tmp"
	tmux send-keys -t "$SESSION_NAME:tmp.0" 'cd tmp; clear' Enter
	tmux split-window -h -t "$SESSION_NAME:tmp"
	tmux send-keys -t "$SESSION_NAME:tmp.1" 'cd tmp; clear' Enter
	tmux split-window -v -t "$SESSION_NAME:tmp.1"
	tmux send-keys -t "$SESSION_NAME:tmp.2" 'cd tmp; clear' Enter
	tmux send-keys -t "$SESSION_NAME:tmp.0" 'nvim .' Enter
	tmux select-pane -t "$SESSION_NAME:tmp.0"

	# `window` window
	tmux new-window -t "$SESSION_NAME" -n "window"
	tmux split-window -h -t "$SESSION_NAME:window"
	tmux split-window -v -t "$SESSION_NAME:window.0"
	tmux select-pane -t "$SESSION_NAME:window.0"

	tmux new-window -t "$SESSION_NAME" -n "claude"

	echo $SESSION_NAME
	return 0
end

function tn
	#! Github issues init
	set -l session_name_or_err (tmux_new_session_base $argv)
	if test $status = 1
		echo $session_name_or_err
		return 1
	end
	set -l session_name $session_name_or_err

	argparse 'a/allow' 'm/math' 'd/detach' -- $argv
	or return 1

	set -l detach (set -q _flag_d; and echo 1; or echo 0)
	set -l math_workspace (set -q _flag_m; and echo 1; or echo 0)
	set -l positionals $argv

	set -l assume_project_name (basename (pwd))
	if test -n "$positionals[1]"
		set assume_project_name $positionals[1]
	end

	set -l log_dir "$XDG_STATE_HOME/$assume_project_name/"

	#TODO!: make it use `script` to preserve coloring
	#DEPRECATE
	#tmux send-keys -t "$session_name:build.2" 'echo """$(gil)\n$(gifm)\n$(gifa)""" | less' Enter # all issues
	#DEPRECATE
	#tmux send-keys -t "$session_name:build.2" "nvim '+AnsiEsc' \"$log_dir/.log\"" Enter

	# `window`: cd
	if test $math_workspace = 1
		tmux send-keys -t "$session_name:window.0" "cd $log_dir" Enter
	else
		tmux send-keys -t "$session_name:window.0" "cd $log_dir && nvim window.toml" Enter
	end
	tmux send-keys -t "$session_name:window.1" "cd $log_dir && ~/.cargo/bin/window .log" Enter
	#TODO: run it in a loop (gets SIGBUS-terminated on overwrite of .log file)
	tmux send-keys -t "$session_name:window.2" "cd $log_dir && nvim '+AnsiEsc' .log..window" Enter

	if test $detach = 1
		echo $session_name
		return 0
	end

	tmux attach-session -t "$session_name:source.0"
end

# Rebuilds the working set recorded by `save_sessions` (`tmux_sessions.tsv` + `claude_restore.tsv` + `typst_restore.tsv`).
# Idempotent: sessions and claudes already live are skipped, so reruns (e.g. home-manager restarting the unit) are safe.
# `-r[<timeframe>]`: claudes whose turn the shutdown cut off are nudged on, or sent that prompt again when the turn got nowhere within the timeframe (see `save_sessions --interrupted`); live ones too, so it works after the boot unit already restored them.
function restore_sessions
	argparse 'n/dry-run' 'r/resume=?' -- $argv
	or return 1
	set -l within
	if test -n "$_flag_resume" # bare `-r`: save_sessions' default
		set within --replay-within $_flag_resume
		save_sessions $within --help >/dev/null; or return 1
	end
	set -l state_home $XDG_STATE_HOME
	test -n "$state_home"; or set state_home "$HOME/.local/state"
	set -l sf "$state_home/tmux_sessions.tsv"
	set -l f "$state_home/claude_restore.tsv"
	set -l tf "$state_home/typst_restore.tsv"
	for x in $sf $f $tf
		if not test -f $x
			echo "restore_sessions: nothing to restore, $x absent (only save_sessions writes it)" >&2
			return 0
		end
	end

	set -l fresh # sessions built by this run, whose empty `claude` window takes the first claude
	set -l nvims # `source.0` panes of fresh sessions, where `tn` starts `nvim .`
	set -l failed 0
	while read -l --delimiter \t name path
		if test -z "$path"
			echo "restore_sessions: malformed line in $sf: '$name	$path' (want '<session_name>	<session_path>')" >&2
			set failed 1
			continue
		end
		tmux has-session -t "=$name" 2>/dev/null; and continue
		if set -q _flag_dry_run
			echo "restore_sessions: would build $name at $path, and load its nvim session"
			set -a fresh $name
			continue
		end
		if not test -d $path
			echo "restore_sessions: skipping session $name — $path no longer a directory" >&2
			set failed 1
			continue
		end
		set -l built (cs -t -d $path)
		if test $status != 0
			echo "restore_sessions: cs -t -d $path failed: $built" >&2
			set failed 1
			continue
		end
		if not tmux rename-session -t "=$built" $name # `cs` names by dir; the recorded name carries renames and the `*` favorite
			echo "restore_sessions: could not rename $built to $name" >&2
			set failed 1
			continue
		end
		set -a fresh $name
		set -a nvims (tmux display-message -p -t "=$name:source.0" '#{pane_id}')
		echo "restore_sessions: built $name at $path"
	end <$sf

	set -l typst # pane (empty outside tmux), workspace, dir per typst_workspace setup to reopen
	set -l live_typst (for p in (pgrep -x fish); string match -q '*typst#Watch()*' -- (cat /proc/$p/cmdline 2>/dev/null | string split0); and readlink /proc/$p/cwd 2>/dev/null; end) # stderr: exited since listed, so not live
	while read -l --delimiter \t ws session at dir
		if test -z "$ws"; or test -z "$dir"; or test (count (string match -v -- '' $session $at)) = 1
			echo "restore_sessions: malformed line in $tf: '$ws	$session	$at	$dir' (want '<workspace>	<session_name>	<window.pane>	<dir>', session and pane both empty outside tmux)" >&2
			set failed 1
			continue
		end
		if contains -- $dir $live_typst
			echo "restore_sessions: typst_workspace in $dir already live, skipping"
			continue
		end
		if set -q _flag_dry_run
			echo "restore_sessions: would reopen typst_workspace in $dir as a tab on workspace $ws"(test -n "$session"; and echo " from $session:$at")
			continue
		end
		if not test -d $dir
			echo "restore_sessions: skipping typst_workspace — $dir no longer a directory" >&2
			set failed 1
			continue
		end
		set -l pane
		if test -n "$session"
			set pane (tmux display-message -p -t "=$session:$at" '#{pane_id}' 2>&1)
			if test $status != 0
				echo "restore_sessions: typst_workspace in $dir — no pane $session:$at: $pane" >&2
				set failed 1
				continue
			end
		end
		set -a typst "$pane" $ws $dir
	end <$tf
	set -l typst_panes $typst[(seq 1 3 (count $typst))]

	set -l live
	set -l live_panes
	for s in $HOME/.claude/sessions/*.json
		test -d /proc/(jq -r .pid $s); or continue
		set -a live (jq -r .sessionId $s)
		set -a live_panes (jq -r '.tmux // "" | split(".") | last // ""' $s)
	end

	set -l done 0
	set -l pending # pane, escaped draft, escaped rewind target, resume mode (`continue`/`replay`/empty); replayed once the claude there is up
	set -l typed # ids whose `<launcher> --resume` was typed; the pane's shell runs it only once its direnv load finishes
	while read -l --delimiter \t session cwd id launcher draft rewind
		if not string match -qr '^([0-9a-f-]{36})?$' -- "$id"; or not contains -- "$launcher" cl clm clc
			echo "restore_sessions: malformed line in $f: '$session	$cwd	$id	$launcher	$draft	$rewind' (want '<session_name>	<cwd>	<session_id>	<cl|clm|clc>	<draft>	<rewind>')" >&2
			set failed 1
			continue
		end
		set -l resume
		if set -q _flag_resume; and test -z "$rewind"; and test -n "$id" # a rewound claude sat idle
			set -l verdict (save_sessions --interrupted $id $within)
			if test $status != 0
				echo "restore_sessions: $id — could not tell whether its turn was cut off, not resumed" >&2
				set failed 1
			end
			set verdict (string split -m1 \t -- $verdict)
			set resume $verdict[1]
			test "$resume" = replay; and set rewind $verdict[2]
		end
		if set -l i (contains -i -- $id $live)
			if test -z "$resume"
				echo "restore_sessions: $id already live, skipping"
			else if test -z "$live_panes[$i]"
				echo "restore_sessions: $id — live outside tmux, not resumed" >&2
				set failed 1
			else if set -q _flag_dry_run
				echo "restore_sessions: would $resume live $session ($live_panes[$i])"
			else
				set -a pending $live_panes[$i] "" "$rewind" $resume
				echo "restore_sessions: $session ($live_panes[$i]) — turn cut off, will $resume it"
			end
			continue
		end
		if not test -d $cwd
			echo "restore_sessions: skipping $id — $cwd no longer a directory" >&2
			set failed 1
			continue
		end
		set -l cmd "cd "(string escape -- $cwd)"; and $launcher"
		test -n "$id"; and set cmd "$cmd --resume $id" # empty: never prompted, so a fresh one

		if set -q _flag_dry_run
			echo "restore_sessions: would run in $session: $cmd"
			test -n "$rewind"; and echo "restore_sessions: would rewind $session to: $rewind"
			test -n "$resume"; and echo "restore_sessions: would $resume $session"
			test -n "$draft"; and echo "restore_sessions: would type draft into $session: $draft"
			continue
		end
		if not tmux has-session -t "=$session" 2>/dev/null
			echo "restore_sessions: $id — session $session neither live nor rebuilt" >&2
			set failed 1
			continue
		end
		set -l target
		if set -l i (contains -i -- $session $fresh)
			set -e fresh[$i]
			set target (tmux display-message -p -t "=$session:claude" '#{pane_id}') # later claude windows reuse the name
		else
			set target (tmux new-window -P -F '#{pane_id}' -t "=$session:" -c $cwd -n claude)
			if test $status != 0
				echo "restore_sessions: $session — could not add claude window: $target" >&2
				set failed 1
				continue
			end
		end
		if not tmux send-keys -t $target $cmd Enter
			echo "restore_sessions: $session — send-keys to '$target' failed" >&2
			set failed 1
			continue
		end
		set done (math $done + 1)
		test -n "$id"; and set -a typed $id
		echo "restore_sessions: $session ← $id ($cwd)"
		test -n "$draft$rewind$resume"; and set -a pending $target "$draft" "$rewind" "$resume"
	end <$f

	for i in (seq 1 4 (count $pending))
		set -l pane $pending[$i]
		set -l lines (printf %b $pending[(math $i + 1)])
		set -l rewind (printf %b $pending[(math $i + 2)] | string collect)
		set -l resume $pending[(math $i + 3)]
		set -l waited 0
		while not string match -qr '(?m)^─.*─\n❯\x{a0}$' -- (tmux capture-pane -p -t $pane | string collect) # empty prompt box: claude is up and takes input
			test $waited -ge 120; and break
			test $waited = 10; and echo "restore_sessions: $pane — waiting for claude to show an empty prompt…"
			sleep 0.5
			set waited (math $waited + 1)
		end
		if test $waited -ge 120
			echo "restore_sessions: $pane — claude never showed an empty prompt, rewind not replayed, draft not typed:" >&2
			printf '%s\n' $lines >&2
			set failed 1
			continue
		end
		if test -n "$rewind" # replays the user's Esc Esc: claude keeps a rewind in memory only, so the transcript resumes at its end
			set -l want (string replace -ra '\s+' ' ' -- $rewind | string trim)
			set -l stuck "rewind dialog never opened"
			tmux send-keys -t $pane Escape
			sleep 0.2 # back to back they read as alt+Esc
			tmux send-keys -t $pane Escape
			for step in (seq 20)
				sleep 0.3
				string match -qr '(?m)^ +Rewind$' -- (tmux capture-pane -p -t $pane | string collect); and set stuck; and break
			end
			if test -z "$stuck"
				set stuck "no prompt listed in the rewind dialog matches"
				set -l prev
				for step in (seq 500)
					set -l sel (string match -rg '(?s)\n +Rewind\n.*?\n +❯ ([^\n]*\S)' -- (tmux capture-pane -p -t $pane | string collect)) # below the title: tool output above can hold a `❯` too
					set sel (string replace -r '…$' '' -- $sel | string replace -ra '\s+' ' ')
					if test -n "$sel"; and test "$sel" != '(current)'; and test (string sub -l (string length -- $sel) -- $want) = "$sel"
						tmux send-keys -t $pane Enter
						set stuck
						break
					end
					test $step -gt 1; and test "$sel" = "$prev"; and break # Up no longer moves: top of the list
					set prev $sel
					tmux send-keys -t $pane Up
					sleep 0.2
				end
			end
			if test -z "$stuck"
				set stuck "no 'Restore conversation' option" # never Enter on another: those rewrite files or summarize
				for step in (seq 20)
					sleep 0.3
					set -l opt (string match -rg '(?s)\n +Rewind\n.*?\n +❯ \d+\. ([^\n]*\S)' -- (tmux capture-pane -p -t $pane | string collect))
					if test "$opt" = 'Restore conversation'
						tmux send-keys -t $pane Enter
						set stuck
						break
					end
					test -n "$opt"; and tmux send-keys -t $pane Down
				end
			end
			if test -z "$stuck"
				set stuck "rewind never landed on a refilled prompt"
				for step in (seq 20)
					sleep 0.3
					if string match -qr '(?m)^─.*─\n❯\x{a0}\S' -- (tmux capture-pane -p -t $pane | string collect)
						if test "$resume" = replay
							tmux send-keys -t $pane Enter
						else
							tmux send-keys -t $pane C-c # drop the prompt claude refills; the saved draft is what was in the box
						end
						set stuck
						break
					end
				end
			end
			if test -n "$stuck"
				echo "restore_sessions: $pane — $stuck, not rewound to: $rewind" >&2
				set failed 1
				for step in (seq 4)
					string match -qr '(?m)^ +Rewind$' -- (tmux capture-pane -p -t $pane | string collect); or break
					tmux send-keys -t $pane Escape # the confirm step backs into the list, the list closes
					sleep 0.6 # apart, or two read as Esc Esc and reopen it
				end
			else if test "$resume" = replay
				echo "restore_sessions: $pane ← sent again: $rewind"
			else
				echo "restore_sessions: $pane ← rewound to: $rewind"
			end
			set waited 0
			while not string match -qr '(?m)^─.*─\n❯\x{a0}$' -- (tmux capture-pane -p -t $pane | string collect)
				test $waited -ge 20; and break
				sleep 0.5
				set waited (math $waited + 1)
			end
			if test $waited -ge 20; and test (count $lines) -gt 0
				echo "restore_sessions: $pane — prompt box not empty after the rewind, draft not typed:" >&2
				printf '%s\n' $lines >&2
				set failed 1
				continue
			end
		end
		if test "$resume" = continue
			for chunk in "You were cut off at shutdown; recap where you are and continue. " "Background shells and agents you had running died with it." # one big write reads as a paste
				tmux send-keys -t $pane -l -- $chunk
				sleep 0.05
			end
			sleep 0.2
			tmux send-keys -t $pane Enter
			echo "restore_sessions: $pane ← told to continue"
		end
		test (count $lines) -gt 0; or continue
		for j in (seq (count $lines))
			test $j -gt 1; and tmux send-keys -t $pane C-j # newline without submitting
			set -l rest $lines[$j]
			while test -n "$rest" # one big write reads as a paste and collapses into `[Pasted text]`
				printf %s (string sub -l 100 -- $rest) | tmux load-buffer -b restore_draft - # no trailing newline: pasted, it would submit
				tmux paste-buffer -d -b restore_draft -t $pane
				set rest (string sub -s 101 -- $rest)
				sleep 0.05
			end
		end
		echo "restore_sessions: $pane ← draft ("(count $lines)" lines)"
	end

	for pane in $nvims
		set -l sock
		set -l waited 0
		while true # tmux keys typed mid-startup land in the buffer as text; wait for the server to finish VimEnter
			set -l tui (pgrep -P (tmux display-message -p -t $pane '#{pane_pid}') -x nvim)
			set -l server (test -n "$tui"; and pgrep -P $tui -x nvim)
			set sock $XDG_RUNTIME_DIR/nvim.$server.0
			test -n "$server"; and timeout 2 nvim --server $sock --remote-expr v:vim_did_enter 2>/dev/null | string match -q 1; and break # stderr: socket not up yet; timeout: a busy startup answers only once done, so it is polled again
			test $waited -ge 120; and break
			test $waited = 10; and echo "restore_sessions: $pane — waiting for nvim to finish starting…"
			sleep 0.5
			set waited (math $waited + 1)
		end
		if test $waited -ge 120
			echo "restore_sessions: $pane — nvim never came up, its session not loaded" >&2
			set failed 1
			continue
		end
		contains -- $pane $typst_panes; and continue # typst_workspace takes the pane over, quitting this nvim below
		if not timeout 5 nvim --server $sock --remote-send '<Cmd>Persisted load<CR><Cmd>Persisted start<CR>' # what `<space>sel` runs
			echo "restore_sessions: $pane — nvim took no keys, its session not loaded" >&2
			set failed 1
			continue
		end
		echo "restore_sessions: $pane ← nvim session"
	end

	# one at a time, in recorded order: each joins its workspace as the last tab, seeing the ones before it
	for i in (seq 1 3 (count $typst))
		set -l pane $typst[$i]
		set -l ws $typst[(math $i + 1)]
		set -l dir $typst[(math $i + 2)]
		set -l open "cd "(string escape -- $dir)"; and typst_workspace --tab "(string escape -- $ws)
		set -l term $open
		if test -n "$pane"
			if test (tmux display-message -p -t $pane '#{pane_current_command}') = nvim # the one `cs -t` started, or a previous restore loaded a session into
				echo "restore_sessions: $pane — quitting its nvim for typst_workspace"
				set -l tui (pgrep -P (tmux display-message -p -t $pane '#{pane_pid}') -x nvim)
				set -l server (test -n "$tui"; and pgrep -P $tui -x nvim)
				nvim --server $XDG_RUNTIME_DIR/nvim.$server.0 --remote-send '<Cmd>qa<CR>' # `<Cmd>`, as typed keys go through the user's mappings; not `qa!`: one holding edits stays, and is reported below
			end
			set -l waited 0
			while test (tmux display-message -p -t $pane '#{pane_current_command}') != fish
				test $waited -ge 20; and break
				sleep 0.5
				set waited (math $waited + 1)
			end
			if test $waited -ge 20
				echo "restore_sessions: $pane — still running "(tmux display-message -p -t $pane '#{pane_current_command}')", typst_workspace in $dir not reopened" >&2
				set failed 1
				continue
			end
			set term "tmux attach -t $pane" # typst_workspace finds its sway window through the pane's client
		end
		swaymsg exec "alacritty -e fish -C '"(string replace -a "'" "'\\''" -- $term)"'" >/dev/null
		if test -n "$pane"
			set -l waited 0
			while test -z "$(tmux list-clients -t $pane -F '#{client_pid}')"
				test $waited -ge 40; and break
				sleep 0.5
				set waited (math $waited + 1)
			end
			if test $waited -ge 40
				echo "restore_sessions: $pane — no terminal attached, typst_workspace in $dir not reopened" >&2
				set failed 1
				continue
			end
			tmux send-keys -t $pane $open Enter
		end
		set -l waited 0
		while not contains -- $dir (for p in (pgrep -x fish); string match -q '*typst#Watch()*' -- (cat /proc/$p/cmdline 2>/dev/null | string split0); and readlink /proc/$p/cwd 2>/dev/null; end) # done once it execs into its nvim; a previous one's viewers still being placed holds it up
			test $waited -ge 600; and break
			sleep 0.5
			set waited (math $waited + 1)
		end
		if test $waited -ge 600
			echo "restore_sessions: typst_workspace in $dir never came up; its terminal on workspace $ws says why" >&2
			set failed 1
			continue
		end
		echo "restore_sessions: workspace $ws ← typst_workspace in $dir"
	end

	for id in $typed # until then this unit reads as done, and `save_sessions` records the working set without them
		set -l waited 0
		while not contains -- $id (for s in $HOME/.claude/sessions/*.json; test -d /proc/(jq -r .pid $s); and jq -r .sessionId $s; end)
			test $waited -ge 600; and break
			test $waited = 20; and echo "restore_sessions: $id — waiting for claude to come up…"
			sleep 0.5
			set waited (math $waited + 1)
		end
		if test $waited -ge 600
			echo "restore_sessions: $id — claude never came up" >&2
			set failed 1
		end
	end

	if test $failed = 1
		echo "restore_sessions: some entries failed; keeping $f so a rerun can retry" >&2
		return 1
	end
	echo "restore_sessions: restored $done claude(s); keeping $f for future restores"
end
