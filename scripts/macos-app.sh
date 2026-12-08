#!/bin/sh
# midimap-gui を macOS の .app バンドルにまとめる
#
# usage: scripts/macos-app.sh <midimap-gui binary> <version> <output dir>
#   例: scripts/macos-app.sh target/release/midimap-gui 2026.12.7 target/release
#   → <output dir>/midimap-gui.app ができる
set -eu

if [ $# -ne 3 ]; then
  echo "usage: $0 <midimap-gui binary> <version> <output dir>" >&2
  exit 2
fi
bin=$1
version=$2
app="$3/midimap-gui.app"

rm -rf "${app}"
mkdir -p "${app}/Contents/MacOS"
cp "${bin}" "${app}/Contents/MacOS/midimap-gui"

cat > "${app}/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>midimap-gui</string>
  <key>CFBundleDisplayName</key>
  <string>midimap-gui</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.a-skua.midimap-gui</string>
  <key>CFBundleExecutable</key>
  <string>midimap-gui</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST
plutil -lint "${app}/Contents/Info.plist" >/dev/null

# Info.plist を含めてバンドル全体に ad-hoc 署名する
# (Developer ID 署名・notarization はしていない)
codesign --force --sign - "${app}"
codesign --verify --strict "${app}"

echo "${app}"
