#!/bin/sh
# Builds Notch Island, installs it to ~/Applications, registers the Claude Code
# and Codex hooks, and has macOS start it whenever an agent starts working.
set -eu
cd "$(dirname "$0")/.."

LABEL="local.notchisland"
APP="$HOME/Applications/NotchIsland.app"
SUPPORT="$HOME/.notch-island"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"

./Scripts/build.sh

# Stop a running copy before replacing it.
launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true
pkill -x NotchIsland 2>/dev/null || true

mkdir -p "$HOME/Applications" "$SUPPORT/bin" "$HOME/Library/LaunchAgents"
chmod 700 "$SUPPORT"
rm -rf "$APP"
cp -R build/NotchIsland.app "$APP"
# The hooks call this copy, at a path with no spaces in it.
cp build/NotchIsland.app/Contents/MacOS/notch-hook "$SUPPORT/bin/notch-hook"

echo "Registering hooks"
python3 Scripts/hooks.py install

# launchd owns the socket the hooks write to and starts the app when the first
# event arrives. The app quits again once it has had nothing to show for a
# while. It also starts when the Claude app opens its database (a new file
# appears in the watched folder), and then stays until the Claude app quits:
# project chats run in the cloud, so what that app saves is the only sign of
# them. RunAtLoad covers a Claude app that is already open.
rm -f "$SUPPORT/island.sock"
cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$APP/Contents/MacOS/NotchIsland</string>
    </array>
    <key>Sockets</key>
    <dict>
        <key>Listeners</key>
        <dict>
            <key>SockPathName</key>
            <string>$SUPPORT/island.sock</string>
            <key>SockPathMode</key>
            <integer>384</integer>
        </dict>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>WatchPaths</key>
    <array>
        <string>$HOME/Library/Application Support/Claude/IndexedDB/https_claude.ai_0.indexeddb.leveldb</string>
    </array>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
EOF
launchctl bootstrap "$DOMAIN" "$PLIST"

echo
echo "Notch Island is installed."
# What was found on this Mac and what is left for the person to do. An agent
# that ran this for someone should pass all of it on: without the Codex step
# the island never lights up for Codex, and nothing says why.
python3 Scripts/hooks.py status || true
echo "  Try it:    ./Scripts/demo.sh        (add \"codex\" for the Codex logo)"
echo "  Remove it: ./Scripts/uninstall.sh"
