#!/bin/sh
# Builds build/NotchIsland.app from source. Needs Rust (https://rustup.rs) and
# the Xcode command line tools.
set -eu
cd "$(dirname "$0")/.."

CARGO="$(command -v cargo || true)"
[ -n "$CARGO" ] || CARGO="$HOME/.cargo/bin/cargo"
if [ ! -x "$CARGO" ]; then
    echo "Rust isn't installed. Get it from https://rustup.rs, then run this again." >&2
    exit 1
fi

"$CARGO" build --release

APP="build/NotchIsland.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/notch-island "$APP/Contents/MacOS/NotchIsland"
cp target/release/notch-hook "$APP/Contents/MacOS/notch-hook"

cat > "$APP/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>local.notchisland</string>
    <key>CFBundleName</key>
    <string>Notch Island</string>
    <key>CFBundleExecutable</key>
    <string>NotchIsland</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>2.0</string>
    <key>CFBundleVersion</key>
    <string>2</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

codesign --force --sign - "$APP" 2>/dev/null
echo "Built $APP"
