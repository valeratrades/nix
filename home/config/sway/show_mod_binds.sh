#!/bin/sh
if swaymsg -t get_outputs | jq -e 'any(.[]; .active and .power == false)' >/dev/null; then
	exec swaymsg 'output eDP-1 dpms on, output eDP-2 dpms on'
fi
pkill -f '^rofi -m 0 -dmenu .*-p Win\+' && exit

binds=$(swaymsg -t get_config | jq -r .config \
	| awk '/^mode /{m=1} m && /^}/{m=0; next} !m && /^[[:space:]]*bindsym/ && /\$mod\+/' \
	| sed -E 's/^[[:space:]]*bindsym ((--[^ ]+ )*)//' \
	| awk '{k=$1; $1=""; printf "%-28s%s\n", k, $0}')
{
	echo '── with their own block ──'
	echo "$binds" | grep 'swaymsg mode ' | sed -E "s/exec \"swaymsg mode .*sway_mode='([^']*)'.*/\1/"
	echo '── direct ──'
	echo "$binds" | grep -v 'swaymsg mode '
} | rofi -m 0 -dmenu -i -no-custom -p 'Win+' >/dev/null
