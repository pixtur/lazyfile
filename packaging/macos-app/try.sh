#!/usr/bin/env bash
# Opens lazyfile.app and checks that lazyfile runs in it: try.sh <lazyfile.app> [folder]
# With a folder, pictures of the screen go there: a video (needs ffmpeg) and pictures, read.
set -euo pipefail
app=$(cd "$1" && pwd) shots=${2:-}
files=$(mktemp -d)/pictures
mkdir -p "$files"
if [ -n "$shots" ]; then
    mkdir -p "$shots"
    ffmpeg -v error -f lavfi -i testsrc2=size=1280x720:rate=25:duration=20 -pix_fmt yuv420p "$files/clip-001.mp4"
    for i in 2 3 4 5; do ffmpeg -v error -ss "$((i * 3))" -i "$files/clip-001.mp4" -frames:v 1 "$files/photo-00$i.png"; done
fi
runs() { pgrep -x lazyfile_core >/dev/null; }
open -a "$app" "$files"
for _ in $(seq 60); do runs && break; sleep 0.25; done
sleep 3
runs || { echo "lazyfile doesn't run in the app" >&2; exit 1; }
if [ -n "$shots" ]; then
    press() { osascript -e "tell application \"System Events\" to key code $1"; sleep "$2"; }
    shot() { screencapture -x "$shots/$1.png"; }
    press 53 2  # Esc: the first question
    shot 1-video
    press 124 5 # →: read it
    shot 2-video-read
    press 125 4 # ↓: the next file
    shot 3-picture-read
    runs || { echo "lazyfile ended" >&2; exit 1; }
fi
pkill -x lazyfile_core
