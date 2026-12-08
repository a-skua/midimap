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

# Info.plist は ERB テンプレートから生成する (erb は macOS runner の Ruby に入っている)
erb version="${version}" "$(dirname "$0")/Info.plist.erb" > "${app}/Contents/Info.plist"
plutil -lint "${app}/Contents/Info.plist" >/dev/null

# Info.plist を含めてバンドル全体に ad-hoc 署名する
# (Developer ID 署名・notarization はしていない)
codesign --force --sign - "${app}"
codesign --verify --strict "${app}"

echo "${app}"
