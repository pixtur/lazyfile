#!/bin/sh
# Starts lazyfile inside lazyfile.app, from Contents/MacOS.
here=$(pwd)
# apps get a short PATH, without Homebrew's ffmpeg and poppler
PATH="$PATH:/opt/homebrew/bin:/usr/local/bin:/opt/local/bin"
export PATH
# the locale Trolley sets doesn't exist on macOS
unset LC_ALL
export LANG=en_US.UTF-8
cd "$HOME" || cd /
# a folder or file the app was opened with (the first)
if [ -n "$TROLLEY_OPEN_PATHS" ]; then
    set -- "$(printf '%s\n' "$TROLLEY_OPEN_PATHS" | head -n 1)"
fi
exec "$here/lazyfile_core" "$@"
