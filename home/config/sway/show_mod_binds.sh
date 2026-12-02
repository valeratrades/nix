#!/bin/sh
swaymsg -t get_config | jq -r .config \
	| awk '/^mode /{m=1} m && /^}/{m=0; next} !m && /^[[:space:]]*bindsym/ && /\$mod\+/' \
	| sed -E 's/^[[:space:]]*bindsym ((--[^ ]+ )*)//' \
	| awk '{k=$1; $1=""; printf "%-28s%s\n", k, $0}' \
	| rofi -m 0 -dmenu -i -no-custom -p 'Win+' >/dev/null
