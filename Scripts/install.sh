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
# while, so nothing runs between agent runs.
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
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
EOF
launchctl bootstrap "$DOMAIN" "$PLIST"

# What is left for the person to do. An agent that ran this for someone should
# pass all of it on: without the Codex step the island never lights up for
# Codex, and nothing says why.
echo
echo "Notch Island is installed."
echo
echo "NEXT STEPS (if an agent ran this for you, it should show you all of these):"
echo
if [ -d "$HOME/.claude" ]; then
    cat <<'EOF'
  Claude Code: nothing to approve. The logo appears in the notch from your
  next prompt. If it doesn't in a session that was already open, restart
  that session.

EOF
else
    echo "  Claude Code: not found on this Mac, so nothing was set up for it."
    echo "  If you install it later, run this script again."
    echo
fi
if [ -d "$HOME/.codex" ]; then
    cat <<'EOF'
  Codex: ONE STEP IS LEFT, unless you did it after an earlier install. Codex
  skips a new hook, without saying so, until you have reviewed and trusted
  it, so the island stays dark for Codex until you do this:
    - Codex app: open Settings > Hooks (or click "Review hooks" above the
      message box) and trust every notch-hook entry.
    - Codex CLI: run /hooks and trust them.
  Only work Codex does on this Mac shows; cloud tasks don't run hooks.

EOF
else
    echo "  Codex: not found on this Mac, so nothing was set up for it."
    echo "  If you install it later, run this script again."
    echo
fi
echo "  Try it:    ./Scripts/demo.sh        (add \"codex\" for the Codex logo)"
echo "  Remove it: ./Scripts/uninstall.sh"
