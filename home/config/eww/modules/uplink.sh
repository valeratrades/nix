#!/bin/sh
# Device whose default route wins: lowest metric, NM's connectivity penalty included.
dev=$(ip -4 route show default | awk '{for (i = 1; i < NF; i++) { if ($i == "dev") d = $(i + 1); if ($i == "metric") m = $(i + 1) } if (best == "" || m + 0 < best) { best = m + 0; out = d } } END { print out }')
warn=false
if [ -z "$dev" ]; then
	content="󰤮"
elif [ "$(nmcli -g GENERAL.TYPE device show "$dev")" = wifi ]; then
	signal=$(nmcli -g IN-USE,SIGNAL dev wifi list --rescan no ifname "$dev" | sed -n 's/^\*://p')
	if [ "$signal" -ge 75 ]; then content="󰤨"
	elif [ "$signal" -ge 55 ]; then content="󰤥"
	elif [ "$signal" -ge 35 ]; then content="󰤢"
	else # the network's name is only worth its width when it is the likely culprit
		content="󰤟 $(nmcli -g GENERAL.CONNECTION device show "$dev")"
		warn=true
	fi
else
	case "$(readlink -f "/sys/class/net/$dev/device")" in
	*/usb*) content="󰄜 tether" ;;
	*) content="󰈀 eth" ;;
	esac
fi
jq -nc --arg content "$content" --argjson warn "$warn" '{$content, $warn}'
