#!/usr/bin/env bash
set -euo pipefail

kind="${1:?usage: package-linux.sh deb|rpm|arch}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
bundle="target/release/bundle"
bundle_dir="$(realpath "$bundle")"
archive="$bundle/Ramen-$version-linux-x86_64.tar.gz"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/usr"
tar -C "$stage/usr" -xzf "$archive"

case "$kind" in
    deb)
        mkdir -p "$stage/DEBIAN"
        cat > "$stage/DEBIAN/control" <<EOF
Package: ramen
Version: $version
Section: devel
Priority: optional
Architecture: amd64
Maintainer: Ramen contributors
Depends: libc6 (>= 2.39), libstdc++6, libdbus-1-3, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libvulkan1
Provides: tusk
Conflicts: tusk
Replaces: tusk
Description: GPU-rendered database client for Wayland and Xwayland
EOF
        dpkg-deb --build --root-owner-group "$stage" "$bundle/Ramen-$version-ubuntu-amd64.deb"
        ;;
    rpm)
        command -v rpmbuild >/dev/null
        mkdir -p "$stage/rpmbuild" "$stage/rpmroot"
        mv "$stage/usr" "$stage/rpmroot/usr"
        cat > "$stage/ramen.spec" <<EOF
Name: ramen
Version: $version
Release: 1%{?dist}
Summary: GPU-rendered database client for Wayland and Xwayland
License: MIT
Requires: vulkan-loader
Obsoletes: tusk < 0.3
Provides: tusk = %{version}
BuildArch: x86_64

%description
Ramen database client with bundled SQL language servers.

%install
mkdir -p %{buildroot}
cp -a $stage/rpmroot/usr %{buildroot}/

%files
/usr/bin/ramen
/usr/bin/postgres-language-server
/usr/bin/sqls
/usr/share/applications/ramen.desktop
/usr/share/icons/hicolor/1024x1024/apps/ramen.png
/usr/share/icons/hicolor/scalable/apps/ramen.svg
/usr/share/doc/ramen/LICENSE
EOF
        rpmbuild -bb --define "_topdir $stage/rpmbuild" --define "_rpmdir $bundle" "$stage/ramen.spec"
        mv "$bundle/x86_64/ramen-$version"-*.rpm "$bundle/Ramen-$version-fedora-x86_64.rpm"
        rmdir "$bundle/x86_64"
        ;;
    arch)
        command -v makepkg >/dev/null
        ln -s "$PWD/$archive" "$stage/$(basename "$archive")"
        checksum="$(sha256sum "$archive" | cut -d' ' -f1)"
        cat > "$stage/PKGBUILD" <<EOF
pkgname=ramen
pkgver=$version
pkgrel=1
pkgdesc='GPU-rendered database client for Wayland and Xwayland'
arch=('x86_64')
url='https://github.com/reyzai/ramen'
license=('MIT')
depends=('dbus' 'fontconfig' 'libxcb' 'libxkbcommon' 'libxkbcommon-x11' 'vulkan-icd-loader')
optdepends=('gnome-keyring: save credentials with Secret Service' 'postgresql: backup and restore')
options=('!strip')
provides=('tusk')
conflicts=('tusk')
replaces=('tusk')
source=('$(basename "$archive")')
sha256sums=('$checksum')

package() {
    install -d "\$pkgdir/usr"
    cp -R "\$srcdir/bin" "\$srcdir/share" "\$pkgdir/usr/"
    install -Dm644 "\$srcdir/share/doc/ramen/LICENSE" "\$pkgdir/usr/share/licenses/ramen/LICENSE"
}
EOF
        (cd "$stage" && PKGDEST="$bundle_dir" makepkg --nodeps --noconfirm)
        mv "$bundle/ramen-$version-1-x86_64.pkg.tar.zst" "$bundle/Ramen-$version-arch-x86_64.pkg.tar.zst"
        ;;
    *) echo "unknown package format: $kind" >&2; exit 2 ;;
esac
