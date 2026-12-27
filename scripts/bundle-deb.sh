#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Build a .deb package with dpkg-deb, without debhelper.
#
# Usage: scripts/bundle-deb.sh BINARY ARCH VERSION OUT_DIR
#   ARCH is amd64 or arm64 (Debian names).
set -euo pipefail

if [ "$#" -ne 4 ]; then
    echo "usage: $0 BINARY ARCH VERSION OUT_DIR" >&2
    exit 2
fi

binary=$1
arch=$2
version=$3
out_dir=$4

case "$arch" in
    amd64|arm64) ;;
    *) echo "unsupported architecture: $arch" >&2; exit 2 ;;
esac
case "$version" in
    [0-9]*) ;;
    *) echo "version must start with a digit: $version" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
desktop="$root/packaging/linux/livecapsule.desktop"
policy="$root/packaging/linux/org.cipheros.livecapsule.policy"
icon="$root/assets/icon.png"
license="$root/LICENSE"
ofl="$root/assets/Inter-OFL.txt"

for file in "$binary" "$desktop" "$policy" "$icon" "$license" "$ofl"; do
    if [ ! -f "$file" ]; then
        echo "missing: $file" >&2
        exit 1
    fi
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pkg="$work/livecapsule_${version}_${arch}"

mkdir -p "$pkg/usr/bin" "$pkg/usr/share/applications" \
    "$pkg/usr/share/icons/hicolor/1024x1024/apps" "$pkg/usr/share/doc/livecapsule" \
    "$pkg/usr/share/polkit-1/actions"
install -m 755 "$binary" "$pkg/usr/bin/livecapsule"
install -m 644 "$desktop" "$pkg/usr/share/applications/livecapsule.desktop"
install -m 644 "$policy" "$pkg/usr/share/polkit-1/actions/org.cipheros.livecapsule.policy"
install -m 644 "$icon" "$pkg/usr/share/icons/hicolor/1024x1024/apps/livecapsule.png"
install -m 644 "$license" "$pkg/usr/share/doc/livecapsule/LICENSE"
install -m 644 "$ofl" "$pkg/usr/share/doc/livecapsule/Inter-OFL.txt"

installed_size=$(du -sk "$pkg/usr" | cut -f1)
mkdir -p "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: livecapsule
Version: $version
Architecture: $arch
Maintainer: LiveCapsule contributors
Installed-Size: $installed_size
Depends: libc6
Recommends: curl, upower, pulseaudio-utils, pipewire-bin, xdg-utils, pkexec | policykit-1, zenity | kdialog
Section: utils
Priority: optional
Description: A dynamic island for laptops
 LiveCapsule shows a floating capsule at the top of the screen with the
 current media and battery state. It reads media over MPRIS and battery
 state over UPower, and uses curl for album art, calendars, and updates.
 With pactl it follows volume, the output device, and the microphone, and
 with pw-dump cameras used through PipeWire. The unlock sound plays through
 pw-play or paplay, whichever is installed. The face unlock asks who you
 are through polkit, and its questions with zenity or kdialog.
 The Inter font is licensed under the SIL Open Font License 1.1, see
 /usr/share/doc/livecapsule/Inter-OFL.txt.
CONTROL

mkdir -p "$out_dir"
out="$out_dir/livecapsule_${version}_${arch}.deb"
dpkg-deb --root-owner-group --build "$pkg" "$out" >/dev/null
echo "$out"
