#!/bin/sh
# Builds the Debian/Ubuntu package: build-deb.sh <program> <version> <output folder>
#
# GStreamer and PipeWire come from the distribution and get their security
# fixes there. The libraries the program is linked with are found by
# dpkg-shlibdeps; the plugins it loads at run time are listed here.
set -eu
program=$1
version=$2
output=$3
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
architecture=$(dpkg --print-architecture)

sh "$here/install-files.sh" "$program" "$root"
install -Dm644 "$here/../../LICENSE-MIT" "$root/usr/share/doc/framelet/copyright"
printf '\n' >> "$root/usr/share/doc/framelet/copyright"
cat "$here/../../LICENSE-APACHE" >> "$root/usr/share/doc/framelet/copyright"

# dpkg-shlibdeps wants a source package around it.
mkdir "$work/debian"
printf 'Source: framelet\n\nPackage: framelet\nArchitecture: any\n' > "$work/debian/control"
libraries=$(cd "$work" && dpkg-shlibdeps -O "$root/usr/bin/framelet" | sed 's/^shlibs:Depends=//')

mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: framelet
Version: $version
Architecture: $architecture
Maintainer: Framelet contributors <noreply@github.com>
Section: video
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libraries, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-pipewire, xdg-desktop-portal, xdg-desktop-portal-gnome | xdg-desktop-portal-kde | xdg-desktop-portal-backend
Description: local recorder for screen, webcam and microphone
 Framelet records the screen, a webcam, a microphone, or the screen with the
 webcam as a picture in the picture. Recordings stay on this computer.
 .
 Screen recording needs a Wayland session.
CONTROL
mkdir -p "$output"
package=$output/framelet_${version}_$architecture.deb
dpkg-deb --root-owner-group --build "$root" "$package"
