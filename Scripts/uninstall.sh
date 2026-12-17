#!/bin/sh
# Removes Notch Island: the launchd job, the app, and its hooks.
set -eu
cd "$(dirname "$0")/.."

LABEL="local.notchisland"

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
pkill -x NotchIsland 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.plist"
rm -rf "$HOME/Applications/NotchIsland.app"

echo "Removing hooks"
python3 Scripts/hooks.py uninstall

# Settings backups in ~/.notch-island/backups are left in place.
rm -rf "$HOME/.notch-island/bin" "$HOME/.notch-island/island.sock" "$HOME/.notch-island/island.log"
echo "Notch Island removed."
