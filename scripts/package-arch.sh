#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

set -euo pipefail

binary=$1
version=$2
revision=$3
output_dir=$4

mkdir -p "$output_dir"
output=$(realpath -m "$output_dir/fono-${version}-${revision}-x86_64.pkg.tar.zst")
pkg=$(mktemp -d)
trap 'rm -r -- "$pkg"' EXIT

install -Dm755 "$binary" "$pkg/usr/bin/fono"
install -Dm644 -t "$pkg/usr/share/doc/fono" README.md LICENSE CHANGELOG.md
install -Dm644 packaging/slackbuild/fono/fono.desktop "$pkg/usr/share/applications/fono.desktop"
install -Dm644 packaging/slackbuild/fono/fono.svg "$pkg/usr/share/icons/hicolor/scalable/apps/fono.svg"
install -Dm644 packaging/systemd/fono.service "$pkg/usr/lib/systemd/user/fono.service"

size=$(du -sb "$pkg" | cut -f1)
cat > "$pkg/.PKGINFO" <<EOF
pkgname = fono
pkgbase = fono
pkgver = ${version}-${revision}
pkgdesc = Native desktop voice dictation tool
url = https://github.com/bogdanr/fono
builddate = $(date +%s)
packager = Bogdan Rădulescu <bogdan@nimblex.net>
size = $size
arch = x86_64
license = GPL-3.0-only
depend = glibc
depend = gcc-libs
depend = alsa-lib
depend = gtk3
depend = libayatana-appindicator
optdepend = xsel: X11 clipboard fallback
optdepend = xclip: X11 clipboard fallback
optdepend = wl-clipboard: Wayland clipboard fallback
EOF

# Pacman expects .PKGINFO first, without a ./ prefix.
(cd "$pkg" && bsdtar --zstd -cf "$output" .PKGINFO usr)
ls -l "$output"
