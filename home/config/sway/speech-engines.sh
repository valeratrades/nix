#!/usr/bin/env bash
# speech-engines.sh [ENGINE]: marks in the bar every engine that can't transcribe now; ENGINE (else the current driver) stays the driver only if it can
export PATH="$HOME/.nix-profile/bin:$PATH"
LOG=/tmp/stt.log
DRIVER_FILE=/tmp/speech_stt_driver
ENGINES=(whisper gpt-4o-transcribe)
WANT=${1:-$(cat "$DRIVER_FILE" 2>/dev/null || echo whisper)} # no driver file: nothing picked since boot, and whisper is the default

[[ " ${ENGINES[*]} " == *" $WANT "* ]] || WANT_WHY="unknown engine"
DOWN=() WHY=()
for E in "${ENGINES[@]}"; do
	R=$(ask_llm dev transcriber-ready "$E" 2>>"$LOG") && continue
	echo "[$(date -Is)] $E down: $R" >> "$LOG"
	DOWN+=("✗$E")
	WHY+=("$E: $R")
	[ "$E" = "$WANT" ] && WANT_WHY=$R
done
~/.config/sway/speech-bar.sh '.down = $d | .why = $w' --arg d "${DOWN[*]}" --arg w "$(printf '%s\n' "${WHY[@]}")"

if [ -n "$WANT_WHY" ]; then
	echo whisper > "$DRIVER_FILE"
	notify-send -u critical -t 6000 "🎤 Speech STT" "$WANT unavailable, driver: whisper"$'\n'"$WANT_WHY"
	exit 1
fi
echo "$WANT" > "$DRIVER_FILE"
[ -n "$1" ] && notify-send -t 1500 "🎤 Speech STT" "Driver: $1"
exit 0
