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
    target/release/libcapsule_mediaremote.dylib 1.4.0 dist
scripts/bundle-dmg.sh dist/LiveCapsule.app 1.4.0 dist
scripts/bundle-deb.sh target/release/livecapsule amd64 1.4.0 dist
```

The first two must run on macOS. They use `PlistBuddy`, `plutil`, `codesign` and `hdiutil`. `bundle-deb.sh`
needs `dpkg-deb`.

## Making a release

The version lives in one place, `Cargo.toml`. Change it there, run `cargo check` so `Cargo.lock` follows,
and commit both. Then push a tag with the same number, like `v1.4.0`. GitHub builds everything and
publishes the release. The changelog is the list of commits since the last version, so write commit titles
that make sense to people. To see it first, run `scripts/changelog.sh v1.4.0` once you've made the tag.
