#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Assemble LiveCapsule.app from a built binary and ad-hoc sign it.
#
# Usage: scripts/bundle-macos.sh BINARY MEDIA_LIBRARY VERSION OUT_DIR
#
# Ad-hoc signing (codesign -s -) is not a Developer ID signature. It only gives
# the bundle a consistent signature so macOS does not report it as damaged.
set -euo pipefail

if [ "$#" -ne 4 ]; then
    echo "usage: $0 BINARY MEDIA_LIBRARY VERSION OUT_DIR" >&2
    exit 2
fi

binary=$1
library=$2
version=$3
out_dir=$4

root=$(cd "$(dirname "$0")/.." && pwd)
plist_template="$root/packaging/macos/Info.plist"
icon="$root/assets/icon.icns"
license="$root/LICENSE"
ofl="$root/assets/Inter-OFL.txt"

for file in "$binary" "$library" "$plist_template" "$icon" "$license" "$ofl"; do
    if [ ! -f "$file" ]; then
        echo "missing: $file" >&2
        exit 1
    fi
done

case "$version" in
    ""|*[!0-9A-Za-z.+-]*) echo "invalid version: $version" >&2; exit 2 ;;
esac

app="$out_dir/LiveCapsule.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"

install -m 755 "$binary" "$app/Contents/MacOS/livecapsule"
install -m 755 "$library" "$app/Contents/Frameworks/libcapsule_mediaremote.dylib"
install -m 644 "$plist_template" "$app/Contents/Info.plist"
install -m 644 "$icon" "$app/Contents/Resources/icon.icns"
install -m 644 "$license" "$app/Contents/Resources/LICENSE"
install -m 644 "$ofl" "$app/Contents/Resources/Inter-OFL.txt"

/usr/libexec/PlistBuddy \
    -c "Set :CFBundleShortVersionString $version" \
    -c "Set :CFBundleVersion $version" \
    "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

codesign --force --sign - --timestamp=none "$app/Contents/Frameworks/libcapsule_mediaremote.dylib"
codesign --force --sign - --timestamp=none "$app"
codesign -v "$app"
echo "$app"
