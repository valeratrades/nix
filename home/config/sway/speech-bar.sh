#!/usr/bin/env bash
# speech-bar.sh <jq filter> [jq args]: applied to eww's speech_recording. Locked: start, stop and speech-engines.sh each write their own fields of it
export PATH="$HOME/.nix-profile/bin:$PATH"
exec 9>/tmp/speech_bar.lock
flock 9
eww --no-daemonize update speech_recording="$(eww --no-daemonize get speech_recording | jq -c "$@")"
