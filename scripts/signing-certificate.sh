#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Make the certificate that every Mac version is signed with, and hand it to
# GitHub. Run it once, on a Mac. Running it again uses the same certificate.
#
# Usage: scripts/signing-certificate.sh
#
# macOS ties the camera, Accessibility and the keychain to whoever signed an
# app. With one certificate for all versions, an update keeps them. Apple does
# not know this certificate, so opening the app the first time stays as it is.
#
# Keep a backup of the folder. With another certificate, everyone has to allow
# everything again, and the app does not install such an update by itself.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
folder=${LIVECAPSULE_SIGNING:-$HOME/.livecapsule-signing}
repository=$(sed -n 's#^repository = "https://github.com/\(.*\)"#\1#p' "$root/Cargo.toml")

if [ -f "$folder/certificate.p12" ]; then
    echo "Using the certificate in $folder"
else
    umask 077
    mkdir -p "$folder"
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    cat > "$work/settings" <<'SETTINGS'
[req]
distinguished_name = name
x509_extensions = use
prompt = no
[name]
CN = LiveCapsule
[use]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
SETTINGS
    # The one of macOS, which writes files that its keychain can read.
    /usr/bin/openssl rand -hex 24 | tr -d '\n' > "$work/password"
    /usr/bin/openssl req -x509 -newkey rsa:3072 -nodes -days 10950 -config "$work/settings" \
        -keyout "$work/key.pem" -out "$work/certificate.pem" 2>/dev/null
    /usr/bin/openssl pkcs12 -export -name LiveCapsule -inkey "$work/key.pem" \
        -in "$work/certificate.pem" -out "$work/certificate.p12" -passout "file:$work/password"
    mv "$work/password" "$folder/password"
    mv "$work/certificate.p12" "$folder/certificate.p12"
    echo "Made a certificate in $folder"
fi

base64 < "$folder/certificate.p12" | gh secret set MACOS_CERTIFICATE --repo "$repository"
gh secret set MACOS_CERTIFICATE_PASSWORD --repo "$repository" < "$folder/password"
echo "GitHub signs the releases of $repository with it from now on."
echo "Keep a backup of $folder somewhere safe, and never put it in the repository."
