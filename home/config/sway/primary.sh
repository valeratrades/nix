#!/usr/bin/env bash
# mine: every workspace onto the laptop panel, `workspace N output $primary` rules too; all: those rules back to the externals first.
set -euo pipefail

conf="$XDG_RUNTIME_DIR/sway_mine.conf" # included by the sway config, so the rules hold through any reload
die() { notify-send -u critical primary "$1"; echo "$1" >&2; exit 1; }

laptop=$(swaymsg -t get_outputs | jq -r '[.[] | select(.name | startswith("eDP"))] | if length == 1 then .[0].name else error("want exactly one eDP output, got \(length)") end') || die "no unique built-in panel"
focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')
config=$(swaymsg -t get_config | jq -r .config)
externals=$(jq -Rsc '[scan("(?m)^set \\$all_possible_output_monitors (.*)$")[0] | scan("\"([^\"]+)\"")[0]]' <<<"$config")
[ "$externals" != "[]" ] || die "no \`set \$all_possible_output_monitors\` in the sway config"

case "${1:-}" in
mine)
	# an emptied external otherwise gets the next free number, i.e. one of our workspaces
	jq -r '"set $primary $output_laptop", (.[] | "workspace \(.) output \(.)")' <<<"$externals" >"$conf"
	swaymsg reload >/dev/null # `workspace N output` only appends, so the externals would stay ahead of the panel otherwise
	for ws in $(swaymsg -t get_workspaces | jq -r --arg o "$laptop" --argjson e "$externals" '.[] | select(.output != $o and .name != "presentation" and (.name | IN($e[]) | not)).name'); do
		swaymsg "workspace $ws; move workspace to output $laptop" >/dev/null
	done
	;;
all)
	rm -f "$conf"
	swaymsg reload >/dev/null
	ext=$(swaymsg -t get_outputs | jq -r --argjson e "$externals" '[.[] | select(.active) | .name] as $a | [$e[] | select(IN($a[]))][0] // empty')
	[ -n "$ext" ] || exit 0 # no external: the panel is all there is
	for ws in $(jq -Rsr --argjson have "$(swaymsg -t get_workspaces | jq -c 'map(.name)')" 'scan("(?m)^workspace (\\S+) output \\$primary$")[0] | select(IN($have[]))' <<<"$config"); do
		swaymsg "workspace $ws; move workspace to output $ext" >/dev/null
	done
	;;
*) die "usage: $0 mine|all" ;;
esac
swaymsg "workspace $focused" >/dev/null
