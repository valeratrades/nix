#!/usr/bin/env bash
# Toggle: mirror the laptop panel onto the single external output; all workspaces live on the panel meanwhile.
# Only workspaces assigned to $primary in the config get mirrored; while any other is shown on the panel, the mirror stays frozen.
set -euo pipefail

state="$XDG_RUNTIME_DIR/sway_presentation"
die() { notify-send -u critical presentation "$1"; echo "$1" >&2; exit 1; }

outputs=$(swaymsg -t get_outputs)
laptop=$(jq -r '[.[] | select(.name | startswith("eDP"))] | if length == 1 then .[0].name else error("want exactly one eDP output, got \(length)") end' <<<"$outputs") || die "no unique built-in panel"
ext=$(jq -r '[.[] | select(.name | startswith("eDP") | not)] | if length == 1 then .[0].name else error("want exactly one external output, got \(length)") end' <<<"$outputs") || die "need exactly one external output besides $laptop"
focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')
plain_wallpaper="$HOME/.config/sway/wallpapers/333333.png"

if [ -e "$state" ]; then
	pkill -x wl-mirror || true # already closed by hand
	{ read -r bg; read -r bg_mode; mapfile -t moved; } <"$state"
	rm "$state" # before reload, so output_layout.sh restarted by it lays outputs out again
	swaymsg reload >/dev/null # brings back configured workspace->output rules
	swaymsg "output * bg \"$bg\" $bg_mode" >/dev/null # reload put back the config's fallback
	for ws in "${moved[@]}"; do
		swaymsg "workspace $ws; move workspace to output $ext" >/dev/null
	done
	[ "$focused" = presentation ] || swaymsg "workspace $focused" >/dev/null
	exit 0
fi

config=$(swaymsg -t get_config | jq -r .config)
mirrored=$(jq -Rsc '[scan("(?m)^workspace (\\S+) output \\$primary$")[0]]' <<<"$config")
[ "$mirrored" != "[]" ] || die "no \`workspace N output \$primary\` lines in the sway config"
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

{
	printf '%s\n%s\n' "$bg" "$bg_mode"
	swaymsg -t get_workspaces | jq -r --arg o "$ext" '.[] | select(.output == $o).name'
} >"$state"
swaymsg "output * bg \"$plain_wallpaper\" fill" >/dev/null
swaymsg "output $ext enable" >/dev/null
for ws in $(jq -Rr 'scan("(?m)^workspace (\\S+) output ")[0]' <<<"$config"); do
	swaymsg "workspace $ws output $laptop" >/dev/null
done
swaymsg "workspace presentation output $ext; focus output $ext; workspace presentation" >/dev/null
while read -r ws; do
	swaymsg "workspace $ws; move workspace to output $laptop" >/dev/null
done <"$state"
# disjoint from the panel, so the cursor can't wander onto the mirror
laptop_w=$(jq -r --arg o "$laptop" '.[] | select(.name == $o).rect.width' <<<"$outputs")
swaymsg "output $ext pos $((laptop_w + 10000)) 0" >/dev/null
mirror() {
	{
		jq -e --arg ws "$focused" 'any(.[]; . == $ws)' <<<"$mirrored" >/dev/null || echo --freeze
		# one long-lived jq, so the freeze lands as few frames after the switch as possible
		swaymsg -m -t subscribe '["workspace"]' | jq --unbuffered -r --arg o "$laptop" --argjson m "$mirrored" \
			'select(.change == "focus" and .current.output == $o) | if .current.name | IN($m[]) then "--unfreeze" else "--freeze" end'
	} | wl-mirror -S --fullscreen-output "$ext" "$laptop" # once it's gone, the feeders die of SIGPIPE on their next write
}
export -f mirror
export focused mirrored laptop ext
setsid -f bash -c mirror >/dev/null 2>&1
for _ in $(seq 50); do
	swaymsg -t get_tree | jq -e '[.. | select(.app_id? == "at.yrlf.wl_mirror" and .fullscreen_mode == 1)] | length > 0' >/dev/null && break
	sleep 0.1
done
swaymsg -t get_tree | jq -e '[.. | select(.app_id? == "at.yrlf.wl_mirror")] | length > 0' >/dev/null || die "wl-mirror never showed up"
swaymsg "workspace $focused" >/dev/null # going fullscreen on $ext grabs focus
