#!/usr/bin/env bash
# speech-record-stop.sh — on space release in speech mode: transcribe, type, and only then drop the recording
export PATH="$HOME/.nix-profile/bin:$PATH"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-1}"
LOG=/tmp/stt.log
REC=/tmp/speech_rec.current
DRIVER_FILE=/tmp/speech_stt_driver
echo "[$(date -Is)] stop" >> "$LOG"

~/.config/sway/speech-bar.sh '.rec = false'
if [ ! -f "$REC" ]; then
	echo "[$(date -Is)] no recording in progress" >> "$LOG"
	exit 0
fi
read -r PID AUDIO < "$REC"
rm -f "$REC"
kill "$PID"
while kill -0 "$PID" 2>/dev/null; do sleep 0.05; done # arecord writes the wav header on exit

SIZE=$(stat -c%s "$AUDIO" 2>/dev/null || echo 0)
echo "[$(date -Is)] audio: $AUDIO, $SIZE bytes" >> "$LOG"
if [ "$SIZE" -lt 3244 ]; then # header + 0.1s: a tap, no speech in it
	rm -f "$AUDIO"
	notify-send -t 2000 "🎤 Speech STT" "Too short, nothing recorded"
	exit 0
fi

DRIVER=$(cat "$DRIVER_FILE" 2>/dev/null || echo whisper) # no driver file: nothing picked since boot, and whisper is the default
SECS=$(awk "BEGIN { print ($SIZE - 44) / 32000 }") # 16 kHz mono s16
ERR=$AUDIO.err
trap "~/.config/sway/speech-bar.sh '.busy = \"\"'" EXIT # every exit comes after the text is typed or the failure is reported
transcribe() {
	local rate=$HOME/.local/state/speech/$1.rate # seconds taken per second of audio, last time
	local start until text
	start=$(date +%s.%N)
	until=0
	[ -f "$rate" ] && until=$(awk "BEGIN { printf \"%.1f\", $start + $SECS * $(cat "$rate") }")
	~/.config/sway/speech-bar.sh '.busy = $e | .since = $s | .until = $u' --arg e "$1" --argjson s "$start" --argjson u "$until"
	text=$(ask_llm --transcribe "$AUDIO" --transcriber "$1" 2>"$ERR") || return 1
	awk "BEGIN { print ($(date +%s.%N) - $start) / $SECS }" > "$rate"
	printf '%s' "$text" | sed 's/^\s*//' | paste -sd ' ' # whisper gives a line per segment, and a typed newline is Enter
}
# a remote failure retries on whisper: the probe on entering the mode can be stale, and a kept wav nobody re-runs is speech lost all the same
for ENGINE in "$DRIVER" whisper; do
	TEXT=$(transcribe "$ENGINE") && break
	cat "$ERR" >> "$LOG"
	WHY=$(sed -n '/^Error:/,$p' "$ERR")
	if [ "$ENGINE" = whisper ]; then
		notify-send -u critical -t 0 "🎤 Speech STT" "whisper failed. Recording kept: $AUDIO"$'\n'"$WHY"
		exit 1
	fi
	notify-send -u critical -t 8000 "🎤 Speech STT" "$ENGINE failed, transcribing locally; driver: whisper"$'\n'"$WHY"
	echo whisper > "$DRIVER_FILE"
	~/.config/sway/speech-engines.sh &
done
rm -f "$ERR"
echo "[$(date -Is)] $ENGINE: '$TEXT'" >> "$LOG"

if ! wtype -- "$TEXT" 2>>"$LOG"; then
	printf '%s\n' "$TEXT" > "$AUDIO.txt"
	notify-send -u critical -t 0 "🎤 Speech STT" "wtype failed. Transcript kept: $AUDIO.txt"
	exit 1
fi
rm -f "$AUDIO"
