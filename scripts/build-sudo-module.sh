#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Build the PAM module that lets the face answer sudo.
#
# Usage: scripts/build-sudo-module.sh OUT
#
# sudo is arm64e, so that slice has to be there next to the other two.
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "usage: $0 OUT" >&2
    exit 2
fi

out=$1
root=$(cd "$(dirname "$0")/.." && pwd)
minimum=$(/usr/libexec/PlistBuddy -c "Print :LSMinimumSystemVersion" \
    "$root/packaging/macos/Info.plist")

# The test overrides are undone, so that no flag from outside can get them in.
xcrun clang -bundle -O2 \
    -arch x86_64 -arch arm64 -arch arm64e \
    -mmacosx-version-min="$minimum" \
    -Wall -Wextra -Werror -fstack-protector-strong \
    -ULIVECAPSULE_TEST_HOME -ULIVECAPSULE_TEST_WAIT_MS \
    -Wl,-exported_symbol,_pam_sm_authenticate \
    -Wl,-exported_symbol,_pam_sm_setcred \
    -o "$out" "$root/packaging/macos/sudo/pam_livecapsule.c" -lpam

for arch in x86_64 arm64 arm64e; do
    if ! lipo "$out" -verify_arch "$arch"; then
        echo "$out has no $arch slice" >&2
        exit 1
    fi
done
