#!/usr/bin/env bash
# Toggle: mirror the laptop panel onto the single external output; all workspaces live on the panel meanwhile.
set -euo pipefail

state="$XDG_RUNTIME_DIR/sway_presentation"
die() { notify-send -u critical presentation "$1"; echo "$1" >&2; exit 1; }

outputs=$(swaymsg -t get_outputs)
laptop=$(jq -r '[.[] | select(.name | startswith("eDP"))] | if length == 1 then .[0].name else error("want exactly one eDP output, got \(length)") end' <<<"$outputs") || die "no unique built-in panel"
ext=$(jq -r '[.[] | select(.name | startswith("eDP") | not)] | if length == 1 then .[0].name else error("want exactly one external output, got \(length)") end' <<<"$outputs") || die "need exactly one external output besides $laptop"
focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')

if [ -e "$state" ]; then
	pkill -x wl-mirror || true # already closed by hand
	mapfile -t moved <"$state"
	rm "$state" # before reload, so output_layout.sh restarted by it lays outputs out again
	swaymsg reload >/dev/null # brings back configured workspace->output rules
	for ws in "${moved[@]}"; do
		swaymsg "workspace $ws; move workspace to output $ext" >/dev/null
	done
	[ "$focused" = presentation ] || swaymsg "workspace $focused" >/dev/null
	exit 0
fi

swaymsg -t get_workspaces | jq -r --arg o "$ext" '.[] | select(.output == $o).name' >"$state"
swaymsg "output $ext enable" >/dev/null
for ws in 1 2 3 4 5 6 7 8 9 0; do
	swaymsg "workspace $ws output $laptop" >/dev/null
done
swaymsg "workspace presentation output $ext; focus output $ext; workspace presentation" >/dev/null
while read -r ws; do
	swaymsg "workspace $ws; move workspace to output $laptop" >/dev/null
done <"$state"
# disjoint from the panel, so the cursor can't wander onto the mirror
laptop_w=$(jq -r --arg o "$laptop" '.[] | select(.name == $o).rect.width' <<<"$outputs")
swaymsg "output $ext pos $((laptop_w + 10000)) 0" >/dev/null
setsid -f wl-mirror --fullscreen-output "$ext" "$laptop" >/dev/null 2>&1
for _ in $(seq 50); do
	swaymsg -t get_tree | jq -e '[.. | select(.app_id? == "at.yrlf.wl_mirror" and .fullscreen_mode == 1)] | length > 0' >/dev/null && break
	sleep 0.1
done
swaymsg -t get_tree | jq -e '[.. | select(.app_id? == "at.yrlf.wl_mirror")] | length > 0' >/dev/null || die "wl-mirror never showed up"
swaymsg "workspace $focused" >/dev/null # going fullscreen on $ext grabs focus
