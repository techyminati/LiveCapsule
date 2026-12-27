#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Put LiveCapsule.app on a disk image, next to a link to Applications.
#
# Usage: scripts/bundle-dmg.sh APP VERSION OUT_DIR
#
# packaging/macos/dmg has what Finder shows: DS_Store holds the size of the
# window and the places of the icons, for a volume with this name and these
# files. Changing one of them means arranging the window again.
set -euo pipefail

if [ "$#" -ne 3 ]; then
    echo "usage: $0 APP VERSION OUT_DIR" >&2
    exit 2
fi

app=$1
version=$2
out_dir=$3

window="$(cd "$(dirname "$0")/.." && pwd)/packaging/macos/dmg"

if [ ! -d "$app" ]; then
    echo "missing: $app" >&2
    exit 1
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/LiveCapsule.app"
ln -s /Applications "$stage/Applications"
install -m 644 "$window/background.tiff" "$stage/.background.tiff"
install -m 644 "$window/DS_Store" "$stage/.DS_Store"

mkdir -p "$out_dir"
out="$out_dir/livecapsule-$version-macos-universal.dmg"
# Another process, such as a virus scanner, can keep the new image busy.
for try in 1 2 3 4 5; do
    if hdiutil create -quiet -ov -volname LiveCapsule -srcfolder "$stage" \
        -fs HFS+ -format UDZO -imagekey zlib-level=9 "$out"; then
        echo "$out"
        exit 0
    fi
    echo "hdiutil failed, try $try" >&2
    sleep $((try * 3))
done
exit 1
