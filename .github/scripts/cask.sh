#!/bin/bash
# Write Casks/ramen.rb for $VERSION / $SHA256 into the tap repo and push it.
# Also used locally by scripts/setup-release.sh to create the first cask.
# The cask has no `auto_updates`, so `brew upgrade` updates Ramen too; the app
# itself updates in place through Sparkle.
set -euo pipefail
: "${VERSION:?}" "${SHA256:?}" "${TAP_REPO:?}" "${TAP_TOKEN:?}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git clone -q "https://x-access-token:${TAP_TOKEN}@github.com/${TAP_REPO}.git" "$work/tap"
mkdir -p "$work/tap/Casks"
cat > "$work/tap/Casks/ramen.rb" <<EOF
cask "ramen" do
  version "$VERSION"
  sha256 "$SHA256"

  url "https://github.com/reyzai/ramen/releases/download/v#{version}/Ramen-#{version}-arm64.dmg"
  name "Ramen"
  desc "Fast, native, keyboard-driven database client"
  homepage "https://github.com/reyzai/ramen"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Ramen.app"

  zap trash: [
    "~/Library/Application Support/ramen",
    "~/Library/Application Support/tusk",
    "~/Library/Caches/ai.reyz.tusk",
    "~/Library/HTTPStorages/ai.reyz.tusk",
    "~/Library/Preferences/ai.reyz.tusk.plist",
    "~/Library/Saved Application State/ai.reyz.tusk.savedState",
  ]
end
EOF
cd "$work/tap"
# Installs of the old cask move to this one with `brew upgrade`.
git rm -q --ignore-unmatch Casks/tusk.rb
echo '{ "tusk": "ramen" }' > cask_renames.json
git add Casks/ramen.rb cask_renames.json
if git diff --cached --quiet; then
  echo "cask: already at $VERSION"
  exit 0
fi
git -c user.name="ramen-release" -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
  commit -q -m "ramen $VERSION"
git push -q origin HEAD
echo "cask: ramen $VERSION pushed to $TAP_REPO"
