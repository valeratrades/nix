# sourced by the chromium / google-chrome wrappers (overlays/headless_gate.nix): at most @max@ headless browsers at once, machine-wide.
# A slot is an flock on fd 9, which `exec` hands on to the browser: it frees when the browser exits, however it dies.
__hg_take() {
	for ((__hg_slot = 1; __hg_slot <= @max@; __hg_slot++)); do
		exec 9<>"$__hg_dir/$__hg_slot"
		@flock@ -n 9 && return 0
		exec 9>&-
	done
	return 1
}
for __hg_a in "$@"; do
	[[ $__hg_a == --headless* ]] || continue
	: "${XDG_RUNTIME_DIR:?headless gate: XDG_RUNTIME_DIR unset, nowhere to keep the slots}"
	__hg_dir="$XDG_RUNTIME_DIR/headless-browser-slots"
	mkdir -p "$__hg_dir"
	if ! __hg_take; then
		{
			echo "headless gate: all @max@ headless browser slots are taken, by:"
			cat "$__hg_dir"/*.who
			echo "Waiting for one to free up; this browser starts then."
			echo "Several of these from sessions in one repo: make its harness share one browser across them. One session holding most: optimize its harness for its neighbours."
		} >&2
		until __hg_take; do sleep 1; done
	fi
	__hg_where=${TMUX_PANE:+$(@tmux@ display -p -t "$TMUX_PANE" '#S:#W' 2>/dev/null)} # a pane already gone leaves the line without a session
	printf '  pid %s  tmux %s  cwd %s  by: %.150s\n' "$$" "${__hg_where:--}" "$PWD" "$(@ps@ -o args= -p "$PPID")" >"$__hg_dir/$__hg_slot.who"
	break
done
unset -f __hg_take
unset __hg_a __hg_dir __hg_slot __hg_where
