#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Assemble LiveCapsule.app from a built binary and sign it.
#
# Usage: scripts/bundle-macos.sh BINARY MEDIA_LIBRARY VERSION OUT_DIR
#
# Signs with the certificate that scripts/signing-certificate.sh made, so that
# macOS takes every version for the same app and an update keeps what the person
# allowed. Without one the signature is ad hoc: the app runs, and each version
# has to be allowed everything again.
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
"$root/scripts/build-sudo-module.sh" "$app/Contents/Frameworks/pam_livecapsule.so"

/usr/libexec/PlistBuddy \
    -c "Set :CFBundleShortVersionString $version" \
    -c "Set :CFBundleVersion $version" \
    "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

signing=${LIVECAPSULE_SIGNING:-$HOME/.livecapsule-signing}
if [ -f "$signing/certificate.p12" ]; then
    # A keychain that is thrown away, listed only for a home folder that is too.
    # The person's own keychains stay as they are.
    work=$(mktemp -d)
    keychain=$work/signing.keychain-db
    mkdir -p "$work/home/Library/Preferences"
    at_home() { HOME="$work/home" "$@"; }
    trap 'at_home security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT
    secret=$(uuidgen)
    at_home security create-keychain -p "$secret" "$keychain"
    at_home security list-keychains -d user -s "$keychain"
    at_home security unlock-keychain -p "$secret" "$keychain"
    at_home security import "$signing/certificate.p12" -k "$keychain" \
        -P "$(cat "$signing/password")" -T /usr/bin/codesign >/dev/null
    at_home security set-key-partition-list -S apple-tool:,apple:,codesign: -s \
        -k "$secret" "$keychain" >/dev/null 2>&1
    identity=$(at_home security find-identity -p codesigning "$keychain" |
        sed -n 's/^ *1) \([0-9A-F]\{40\}\) .*/\1/p' | head -n 1)
    if [ -z "$identity" ]; then
        echo "no identity in $signing/certificate.p12" >&2
        exit 1
    fi
    sign() { at_home codesign --force --sign "$identity" --keychain "$keychain" --timestamp=none "$1"; }
else
    echo "no certificate in $signing, so the signature is ad hoc" >&2
    sign() { codesign --force --sign - --timestamp=none "$1"; }
fi

sign "$app/Contents/Frameworks/libcapsule_mediaremote.dylib"
sign "$app/Contents/Frameworks/pam_livecapsule.so"
sign "$app"
codesign --verify --deep --strict "$app"
# What macOS will know the app by.
if [ -n "${identity:-}" ] && ! codesign -d -r- "$app" 2>/dev/null | grep -q 'certificate leaf'; then
    echo "$app is not tied to the certificate" >&2
    exit 1
fi
echo "$app"
