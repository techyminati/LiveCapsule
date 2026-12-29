<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Building LiveCapsule

It's all Rust. No Electron, no web view, no GTK. You need a stable Rust toolchain, then:

```sh
cargo build --release -p livecapsule
```

On a Mac, build the media library too. The app looks for it right next to its own binary:

```sh
cargo build --release -p capsule-mediaremote
```

You'll find the app in `target/release`. Run the tests with `cargo test --workspace`. If you want to
know how the pieces fit together, start with the [architecture notes](ARCHITECTURE.md). Sizes,
colors and motion are written down in the [design notes](DESIGN.md).

## Building the packages

Build as above, then run the script for your system. The last two values are the version and the output folder:

```sh
scripts/bundle-macos.sh target/release/livecapsule \
    target/release/libcapsule_mediaremote.dylib 1.6.0 dist
scripts/bundle-dmg.sh dist/LiveCapsule.app 1.6.0 dist
scripts/bundle-deb.sh target/release/livecapsule amd64 1.6.0 dist
```

The first two must run on macOS. They use `PlistBuddy`, `plutil`, `codesign` and `hdiutil`. `bundle-deb.sh`
needs `dpkg-deb`.

## Signing the Mac app

macOS ties the camera, Accessibility and the keychain to whoever signed an app. So all releases are signed with one
certificate, which you make yourself. Run this once, on a Mac, with `gh` signed in to your GitHub account:

```sh
scripts/signing-certificate.sh
```

It puts the certificate in `~/.livecapsule-signing` and stores it in the repository's secrets, as `MACOS_CERTIFICATE` and
`MACOS_CERTIFICATE_PASSWORD`. Keep a backup of that folder and don't share it: whoever has it can make an app
that a Mac takes for yours. If you lose it, everyone has to install the next version by hand and allow everything again.

A release stops right away when the secrets are missing. Other builds without a certificate, like those for pull
requests from forks, are signed ad hoc. They work, but macOS sees a new app in each of them. On your own Mac
`bundle-macos.sh` finds the folder by itself.

## Making a release

The version lives in one place, `Cargo.toml`. Change it there, run `cargo check` so `Cargo.lock` follows,
and commit both. Then push a tag with the same number, like `v1.6.0`. GitHub builds everything and
publishes the release. The changelog is the list of commits since the last version, so write commit titles
that make sense to people. To see it first, run `scripts/changelog.sh v1.6.0` once you've made the tag.
