#!/usr/bin/env bash
# Toggle: mirror the laptop panel onto the single external output; every workspace lives on the panel and focus stays there meanwhile.
set -euo pipefail

state="$XDG_RUNTIME_DIR/sway_presentation"
conf="$XDG_RUNTIME_DIR/sway_presentation.conf" # included by the sway config, so its workspace rules hold through any reload
die() { notify-send -u critical presentation "$1"; echo "$1" >&2; exit 1; }

outputs=$(swaymsg -t get_outputs)
laptop=$(jq -r '[.[] | select(.name | startswith("eDP"))] | if length == 1 then .[0].name else error("want exactly one eDP output, got \(length)") end' <<<"$outputs") || die "no unique built-in panel"
ext=$(jq -r '[.[] | select(.name | startswith("eDP") | not)] | if length == 1 then .[0].name else error("want exactly one external output, got \(length)") end' <<<"$outputs") || die "need exactly one external output besides $laptop"
focused=$(swaymsg -t get_workspaces | jq -r '.[] | select(.focused).name')

if [ -e "$state" ]; then
	{ read -r bg; read -r bg_mode; mapfile -t moved; } <"$state"
	rm "$state" "$conf" # the mirror loop and focus guard stop on it
	pkill -x wl-mirror || true # already gone if $ext was unplugged
	swaymsg reload >/dev/null
	swaymsg "output * bg \"$bg\" $bg_mode" >/dev/null # reload put back the config's fallback
	for ws in "${moved[@]}"; do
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

{
	printf '%s\n%s\n' "$bg" "$bg_mode"
	swaymsg -t get_workspaces | jq -r --arg o "$ext" '.[] | select(.output == $o and .name != "presentation").name'
} >"$state"
laptop_w=$(jq -r --arg o "$laptop" '.[] | select(.name == $o).rect.width' <<<"$outputs")
printf '%s\n' 'set $primary $output_laptop' "workspace presentation output $ext" "output $laptop pos 0 0" "output $ext pos $((laptop_w + 10000)) 0" >"$conf" # disjoint, so the cursor can't wander onto the mirror
swaymsg reload >/dev/null # `workspace N output` only appends, so $ext would stay ahead of the panel otherwise
swaymsg "output $ext enable; workspace presentation" >/dev/null
while read -r ws; do
	swaymsg "workspace $ws; move workspace to output $laptop" >/dev/null
done < <(tail -n +3 "$state")
swaymsg "workspace $focused" >/dev/null
present() {
	swaymsg -m -t subscribe '["workspace", "window"]' \
		| jq --unbuffered -r 'select(.change != "title") | .change' \
		| while read -r _; do
			[ -e "$state" ] && swaymsg -t get_workspaces | jq -e --arg o "$laptop" 'any(.[]; .focused and .output != $o)' >/dev/null \
				&& swaymsg "focus output $laptop" >/dev/null
		done & # the mirror going fullscreen on $ext takes focus along with no focus event
	while [ -e "$state" ]; do
		wl-mirror -b screencopy-dmabuf --fullscreen-output "$ext" "$laptop" # the auto-picked extcopy-dmabuf shows stale or black frames on sway 1.12
		sleep 1 # closed by hand or crashed: back after a second
	done
	kill 0
}
export -f present
export state laptop ext
setsid -f bash -c present >/dev/null 2>&1
