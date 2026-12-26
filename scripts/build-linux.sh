#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

cargo build --release --locked -p mrarch-app -p mrarch-cli -p mrarch-server

STAGE_DIR="$ROOT/release/Mr.Arch-0.2.0-linux-x86_64"
TAR_PATH="$ROOT/release/Mr.Arch-0.2.0-linux-x86_64.tar.gz"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

cp "$ROOT/target/release/mrarch-app" "$STAGE_DIR/mrarch-app"
cp "$ROOT/target/release/mrarch" "$STAGE_DIR/mrarch"
cp "$ROOT/target/release/mrarch-server" "$STAGE_DIR/mrarch-server"
cp "$ROOT/README.md" "$STAGE_DIR/README.md"
cp "$ROOT/LICENSE-MIT" "$STAGE_DIR/LICENSE-MIT"
cp "$ROOT/LICENSE-APACHE" "$STAGE_DIR/LICENSE-APACHE"

cat > "$STAGE_DIR/mrarch.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Mr.Arch Studio
Comment=Open-source AI-native architectural modeling studio (Mist Architect)
Exec=mrarch-app
Terminal=false
Categories=Graphics;3DGraphics;Engineering;CAD;
EOF

chmod +x "$STAGE_DIR/mrarch-app" "$STAGE_DIR/mrarch" "$STAGE_DIR/mrarch-server"
"$STAGE_DIR/mrarch-app" --smoke-check

rm -f "$TAR_PATH"
tar -C "$ROOT/release" -czf "$TAR_PATH" "Mr.Arch-0.2.0-linux-x86_64"

echo "Packaged Linux release: $TAR_PATH"
