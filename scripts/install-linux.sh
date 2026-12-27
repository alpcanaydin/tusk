#!/usr/bin/env bash
set -euo pipefail

if ! command -v cargo >/dev/null; then
    . "$HOME/.cargo/env"
fi
cd "$(dirname "$0")/.."
cargo build --locked --release

bin_dir="$HOME/.local/bin"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/ramen" "$bin_dir/ramen"
scripts/bundle-pgls.sh "$bin_dir"
scripts/bundle-sqls.sh "$bin_dir"
install -Dm644 assets/icon/ramen-1024.png "$data_dir/icons/hicolor/1024x1024/apps/ramen.png"
install -Dm644 assets/icon/ramen-icon.svg "$data_dir/icons/hicolor/scalable/apps/ramen.svg"
install -Dm644 assets/linux/ramen.desktop "$data_dir/applications/ramen.desktop"
# The app was called Tusk before 0.3: take its launcher and icons away.
rm -f "$bin_dir/tusk" "$data_dir/applications/tusk.desktop" \
    "$data_dir/icons/hicolor/1024x1024/apps/tusk.png" "$data_dir/icons/hicolor/scalable/apps/tusk.svg"
echo "Installed Ramen to $bin_dir/ramen"
