#!/usr/bin/env bash
# External outputs get text no smaller relative to their height than the laptop panel's, laid out in a row centered above it; re-applied on every output change.
set -euo pipefail

for p in $(pgrep -xf "bash $0"); do [ "$p" = $$ ] || kill "$p"; done # exec_always re-runs on reload

layout='
	map(select(.name | startswith("eDP"))) as $laps
	| if ($laps | length) != 1 then error("want exactly one eDP output, got \($laps | length)") end
	| $laps[0] as $lap
	| if ($lap.active | not) then empty end # shortcut: panel off (clamshell) leaves externals as they are; needs a reference other than the panel if that matters
	| [.[] | select(.active and (.name | startswith("eDP") | not))] | sort_by(.name) # shortcut: ignores rotated transforms
	| map(. + {s: ([1, ((.current_mode.height / $lap.rect.height * 20) | round) / 20] | max)})
	| map(. + {w: (.current_mode.width / .s | floor), h: (.current_mode.height / .s | floor)})
	| (map(.w) | add // 0) as $row_w
	| (map(.h) | max // 0) as $row_h
	| ([0, (($row_w - $lap.rect.width) / 2 | floor)] | max) as $lap_x
	| reduce .[] as $o ({x: ([0, (($lap.rect.width - $row_w) / 2 | floor)] | max), out: []}; .out += [$o + {x: .x}] | .x += $o.w)
	| [.out[] | select(((.scale - .s) | fabs) > 0.01 or .rect.x != .x or .rect.y != 0) | "output \(.name) scale \(.s) pos \(.x) 0"]
	+ (if $lap.rect.x != $lap_x or $lap.rect.y != $row_h then ["output \($lap.name) pos \($lap_x) \($row_h)"] else [] end)
	| join("; ")
'
apply() {
	[ -e "$XDG_RUNTIME_DIR/sway_presentation" ] && return # presentation.sh owns the layout meanwhile
	cmds=$(swaymsg -t get_outputs | jq -r "$layout")
	[ -z "$cmds" ] || swaymsg "$cmds" >/dev/null
}

swaymsg -m -t subscribe '["output"]' | { apply; while read -r _; do apply; done; } # subscribed before the first read, so a reload's deferred modeset can't slip between them