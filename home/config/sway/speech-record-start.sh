#!/usr/bin/env bash
# speech-record-start.sh — on space press in speech mode
export PATH="$HOME/.nix-profile/bin:$PATH"
LOG=/tmp/stt.log
REC=/tmp/speech_rec.current # "<arecord pid> <wav path>"
DIR=$HOME/.local/state/speech # a recording stays here until it is typed out
mkdir -p "$DIR"
echo "[$(date -Is)] start" >> "$LOG"

if [ -f "$REC" ]; then
	read -r PID STALE < "$REC"
	kill "$PID" 2>/dev/null # its release was missed; arecord may be gone already
	notify-send -u critical -t 0 "🎤 Speech STT" "A recording was never transcribed, kept: $STALE"
fi

AUDIO="$DIR/$(date +%Y%m%d-%H%M%S-%N).wav"
arecord -r 16000 -c 1 -f S16_LE -t wav "$AUDIO" 2>>"$LOG" &
echo "$! $AUDIO" > "$REC"
~/.config/sway/speech-bar.sh '.rec = true'
echo "[$(date -Is)] recording: $AUDIO" >> "$LOG"
