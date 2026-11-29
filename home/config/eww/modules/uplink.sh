#!/bin/sh
# Device whose default route wins: lowest metric, NM's connectivity penalty included.
dev=$(ip -4 route show default | awk '{for (i = 1; i < NF; i++) { if ($i == "dev") d = $(i + 1); if ($i == "metric") m = $(i + 1) } if (best == "" || m + 0 < best) { best = m + 0; out = d } } END { print out }')
icon="" name="" warn=false
if [ -z "$dev" ]; then
	icon="󰤮"
elif [ "$(nmcli -g GENERAL.TYPE device show "$dev")" = wifi ]; then
	signal=$(nmcli -g IN-USE,SIGNAL dev wifi list --rescan no ifname "$dev" | sed -n 's/^\*://p')
	if [ "$signal" -ge 75 ]; then icon="󰤨"
	elif [ "$signal" -ge 55 ]; then icon="󰤥"
	elif [ "$signal" -ge 35 ]; then icon="󰤢"
	else icon="󰤟"; fi
	# the network's name is only worth its width when it is the likely culprit
	[ "$signal" -lt 35 ] && warn=true && name=$(nmcli -g GENERAL.CONNECTION device show "$dev")
else
	case "$(readlink -f "/sys/class/net/$dev/device")" in
	*/usb*) icon="󰄜" name="tether" ;;
	*) icon="󰈀" name="eth" ;;
	esac
fi
jq -nc --arg icon "$icon" --arg name "$name" --argjson warn "$warn" '{$icon, $name, $warn}'
