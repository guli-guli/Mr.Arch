#!/bin/zsh
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

cd "$ROOT"
cargo build --release --locked -p mrarch-app -p mrarch-cli -p mrarch-server

APP_DIR="$ROOT/release/Mr.Arch.app"
CONTENTS="$APP_DIR/Contents"
rm -rf "$APP_DIR"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"

cp "$ROOT/target/release/mrarch-app" "$CONTENTS/MacOS/mrarch-app"
cp "$ROOT/target/release/mrarch" "$CONTENTS/MacOS/mrarch"
cp "$ROOT/target/release/mrarch-server" "$CONTENTS/MacOS/mrarch-server"

cat > "$CONTENTS/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Mr.Arch</string>
  <key>CFBundleDisplayName</key>
  <string>Mr.Arch Studio</string>
  <key>CFBundleIdentifier</key>
  <string>com.mistarchitect.mrarch</string>
  <key>CFBundleVersion</key>
  <string>0.2.0</string>
  <key>CFBundleShortVersionString</key>
  <string>0.2.0</string>
  <key>CFBundleExecutable</key>
  <string>mrarch-app</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Mr.Arch uses the microphone for local bilingual architectural voice modeling.</string>
</dict>
</plist>
EOF

xattr -cr "$APP_DIR"
codesign --force --deep --sign - "$APP_DIR"
xattr -cr "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"

ZIP_PATH="$ROOT/release/Mr.Arch-0.2.0-macos-arm64.zip"
rm -f "$ZIP_PATH"
ditto -c -k --norsrc --keepParent "$APP_DIR" "$ZIP_PATH"

"$CONTENTS/MacOS/mrarch-app" --smoke-check
"$CONTENTS/MacOS/mrarch-server" --help >/dev/null || true
echo "Bundled & signed: $APP_DIR"
echo "Archive: $ZIP_PATH"
