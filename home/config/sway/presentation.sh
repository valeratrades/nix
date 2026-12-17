#!/usr/bin/env bash
# Toggle: mirror the laptop panel onto the external output, also arming it before one is plugged; every workspace lives on the panel and focus stays there meanwhile.
set -euo pipefail

state="$XDG_RUNTIME_DIR/sway_presentation"
conf="$XDG_RUNTIME_DIR/sway_presentation.conf" # included by the sway config, so its workspace rules hold through any reload
pid="$XDG_RUNTIME_DIR/sway_presentation.pid"
die() { notify-send -u critical presentation "$1"; echo "$1" >&2; exit 1; }
windows() { timeout 5 eww --no-daemonize open-many $(<"$HOME/.config/eww/eww_windows.txt") --arg zoom="$(timeout 5 eww --no-daemonize get zoom)" --arg presenting="$1" >/dev/null || notify-send -u critical presentation "eww windows not reopened with presenting=$1"; } # a dead eww must not block the toggle
external() { swaymsg -t get_outputs | jq -r '[.[] | select(.name | startswith("eDP") | not).name] | if length > 1 then error("want at most one external output, got \(length)") end | .[0] // empty'; }

laptop=$(swaymsg -t get_outputs | jq -r '[.[] | select(.name | startswith("eDP"))] | if length == 1 then .[0].name else error("want exactly one eDP output, got \(length)") end') || die "no unique built-in panel"

if [ -e "$state" ]; then
	ext=$(external) || die "need at most one external output besides $laptop"
	focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')
	{ read -r bg; read -r bg_mode; mapfile -t moved; } <"$state"
	kill -- -"$(<"$pid")" || true # the daemon having died must not keep us from restoring
	rm "$state" "$conf" "$pid"
	windows false
	swaymsg reload >/dev/null
	swaymsg "output * bg \"$bg\" $bg_mode" >/dev/null # reload put back the config's fallback
	[ -z "$ext" ] || for ws in "${moved[@]}"; do
		swaymsg "workspace $ws; move workspace to output $ext" >/dev/null
	done
	[ "$focused" = presentation ] || swaymsg "workspace $focused" >/dev/null
	exit 0
fi

sway_pid=${SWAYSOCK%.sock}
sway_pid=${sway_pid##*.}
bg_pid=$(pgrep -x -P "$sway_pid" 'swaybg|\.swaybg-wrapped') || die "no swaybg under sway $sway_pid" # nested test sways run their own
[ "$(wc -l <<<"$bg_pid")" = 1 ] || die "want exactly one swaybg, got: $bg_pid"
mapfile -d '' bg_args </proc/"$bg_pid"/cmdline
for i in "${!bg_args[@]}"; do
	case "${bg_args[i]}" in
	-i) bg=${bg_args[i + 1]} ;;
	-m) bg_mode=${bg_args[i + 1]} ;;
	esac
done
[ -n "${bg:-}" ] && [ -n "${bg_mode:-}" ] || die "can't read image and mode off swaybg's args: ${bg_args[*]}"
printf '%s\n%s\n' "$bg" "$bg_mode" >"$state" # workspaces moved off the external get appended by attach
windows true

attach() {
	local ext focused moved laptop_w
	ext=$(external) || { notify-send -u critical presentation "need at most one external output besides $laptop"; return; }
	[ "$ext" != "$attached" ] || return 0
	attached=$ext
	[ -z "${mirror:-}" ] || { pkill -x -P "$mirror" wl-mirror; kill "$mirror"; mirror=; }
	focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')
	if [ -z "$ext" ]; then
		printf '%s\n' 'set $primary $output_laptop' 'workspace presentation output $all_possible_output_monitors' >"$conf" # whatever gets plugged opens on presentation, not on one of ours
		swaymsg reload >/dev/null
		return
	fi
	moved=$(swaymsg -t get_workspaces | jq -r --arg o "$ext" '.[] | select(.output == $o and .name != "presentation").name')
	[ -z "$moved" ] || echo "$moved" >>"$state"
	laptop_w=$(swaymsg -t get_outputs | jq -r --arg o "$laptop" '.[] | select(.name == $o).rect.width')
	printf '%s\n' 'set $primary $output_laptop' "workspace presentation output $ext" "output $laptop pos 0 0" "output $ext pos $((laptop_w + 10000)) 0" >"$conf" # disjoint, so the cursor can't wander onto the mirror
	swaymsg reload >/dev/null # `workspace N output` only appends, so $ext would stay ahead of the panel otherwise
	swaymsg "output $ext enable; workspace presentation" >/dev/null
	[ -z "$moved" ] || while read -r ws; do
		swaymsg "workspace $ws; move workspace to output $laptop" >/dev/null
	done <<<"$moved"
	swaymsg "workspace $focused" >/dev/null
	while :; do
		wl-mirror -b screencopy-dmabuf --fullscreen-output "$ext" "$laptop" # the auto-picked extcopy-dmabuf shows stale or black frames on sway 1.12
		sleep 1 # closed by hand or crashed: back after a second
	done &
	mirror=$!
}
present() {
	echo $$ >"$pid" # session leader under setsid, so its group is the whole daemon
	swaymsg -m -t subscribe '["workspace", "window"]' \
		| jq --unbuffered -r 'select(.change != "title") | .change' \
		| while read -r _; do
			swaymsg -t get_workspaces | jq -e --arg o "$laptop" 'any(.[]; .focused and .output != $o)' >/dev/null \
				&& swaymsg "focus output $laptop" >/dev/null
		done & # the mirror going fullscreen on $ext takes focus along with no focus event
	swaymsg -m -t subscribe '["output"]' | { attached=-; attach; while read -r _; do attach; done; } # subscribed before the first read, so a plug between them can't slip past
}
export -f present attach external
export state conf pid laptop
setsid -f bash -c present >/dev/null 2>&1
