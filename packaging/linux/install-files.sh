#!/bin/sh
# Copies the files of Framelet into a package root: install-files.sh <program> <root>
# Used by build-deb.sh and the PKGBUILD, so that both contain the same files.
set -eu
program=$1
root=$2
source=$(cd "$(dirname "$0")/../.." && pwd)
install -Dm755 "$program" "$root/usr/bin/framelet"
install -Dm644 "$source/packaging/linux/framelet.desktop" "$root/usr/share/applications/framelet.desktop"
install -Dm644 "$source/apps/desktop/assets/framelet.svg" "$root/usr/share/icons/hicolor/scalable/apps/framelet.svg"
install -Dm644 "$source/apps/desktop/assets/framelet.png" "$root/usr/share/icons/hicolor/256x256/apps/framelet.png"
