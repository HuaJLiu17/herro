#!/bin/zsh
# Build Herro.app for this Mac. It installs nothing.
# Usage: tools/build-mac-app.sh [signing identity]
# It signs with the "Herro Local Signer" certificate from the login keychain, so
# macOS keeps Herro's permissions after a rebuild. Without that certificate it
# signs for this build only, and macOS asks for the permissions again.
set -euo pipefail
cd "${0:A:h}/.."
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release -p herro-desktop --bin herro
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="$CARGO_TARGET_DIR/Herro.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/Fonts"
cp "$CARGO_TARGET_DIR/release/herro" "$app/Contents/MacOS/Herro"
# Each font's licence travels with it.
for font in Figtree EBGaramond; do
  cp "icons/fonts/$font-Variable.ttf" "icons/fonts/OFL-$font.txt" "$app/Contents/Resources/Fonts/"
done
cp icons/Herro.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.huajliu.herro</string>
  <key>CFBundleName</key><string>Herro</string>
  <key>CFBundleExecutable</key><string>Herro</string>
  <key>CFBundleIconFile</key><string>Herro</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>26.0</string>
  <key>LSUIElement</key><true/>
  <key>ATSApplicationFontsPath</key><string>Fonts</string>
  <key>NSMicrophoneUsageDescription</key>
  <string>Herro listens while you hold the shortcut, and turns your speech into text on this Mac.</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>Herro turns your speech into text on this Mac.</string>
</dict>
</plist>
PLIST
identity=${1:-$(security find-identity -p codesigning | sed -n 's/.*) \([0-9A-F]*\) "Herro Local Signer".*/\1/p' | head -1)}
codesign --force --sign "${identity:--}" --identifier com.huajliu.herro "$app"
codesign --verify --strict "$app"
# macOS files the icon under the date of this folder, which a rebuild leaves alone.
touch "$app"
print "Built $app"
