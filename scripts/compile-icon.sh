#!/bin/bash
# Compile assets/icon/Ramen.icon (Icon Composer) into assets/icon/compiled/
# (Assets.car + Ramen.icns), which bundle.sh copies into Ramen.app. Run it after
# changing the icon, on a Mac with Xcode 26 or later, and commit the result:
# CI runners' actool can't compile this format (Xcode 26 crashes on macOS 15).
set -euo pipefail
cd "$(dirname "$0")/.."
out=assets/icon/compiled
tmp=$(mktemp -d)
xcrun actool --compile "$tmp" --platform macosx \
  --minimum-deployment-target 14.0 --app-icon Ramen \
  --output-partial-info-plist "$tmp/icon.plist" \
  assets/icon/Ramen.icon >/dev/null
[ -f "$tmp/Ramen.icns" ] && [ -f "$tmp/Assets.car" ] || {
  echo "compile-icon: actool produced no icon (need Xcode 26+; have: $(xcodebuild -version | head -1))" >&2
  exit 1
}
mkdir -p "$out"
cp "$tmp/Ramen.icns" "$tmp/Assets.car" "$out/"
rm -rf "$tmp"
echo "compile-icon: wrote $out/Ramen.icns and $out/Assets.car"
