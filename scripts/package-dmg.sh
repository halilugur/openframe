#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
APP_NAME="Openframe.app"
APP_DIR="$DIST_DIR/$APP_NAME"
DMG_PATH="$DIST_DIR/Openframe-0.1.1-mac-arm64.dmg"

export PATH="$HOME/.cargo/bin:$PATH"

echo "[1/4] Building Openframe release binary..."
(cd "$ROOT_DIR" && cargo build --release -p openframe-app)

echo "[2/4] Assembling $APP_NAME bundle..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$ROOT_DIR/target/release/openframe" "$APP_DIR/Contents/MacOS/openframe"
chmod +x "$APP_DIR/Contents/MacOS/openframe"
cp "$ROOT_DIR/resources/icon.icns" "$APP_DIR/Contents/Resources/icon.icns"

for sub in config recipes sounds styles; do
  if [ -d "$ROOT_DIR/resources/$sub" ]; then
    cp -R "$ROOT_DIR/resources/$sub" "$APP_DIR/Contents/Resources/$sub"
  fi
done

cat > "$APP_DIR/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>tr</string>
  <key>CFBundleExecutable</key><string>openframe</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>com.openframe.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Openframe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.1</string>
  <key>CFBundleVersion</key><string>0.1.1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeExtensions</key><array><string>opn</string></array>
      <key>CFBundleTypeName</key><string>Openframe Project</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
    </dict>
  </array>
</dict>
</plist>
PLIST

echo "[3/4] Packaging macOS DMG ($DMG_PATH)..."
rm -f "$DMG_PATH"
ln -sfn /Applications "$DIST_DIR/Applications"
hdiutil create -volname "Openframe" -srcfolder "$DIST_DIR" -ov -format UDZO "$DMG_PATH"

echo "[4/4] Done: $DMG_PATH"
ls -lh "$DMG_PATH"
