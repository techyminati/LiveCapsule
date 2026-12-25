#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# changelog.sh TAG [REPOSITORY_URL]
# Prints the release notes for TAG as Markdown: the subject of every commit
# since the version tag before it, newest first, without merge commits.

set -euo pipefail

tag=${1:?usage: changelog.sh TAG [REPOSITORY_URL]}
url=${2:-}

git rev-parse --quiet --verify "refs/tags/$tag^{commit}" > /dev/null || {
  echo "changelog.sh: there is no tag $tag" >&2
  exit 1
}

# The first version has none before it, and lists everything.
previous=$(git describe --tags --abbrev=0 --match 'v*' "refs/tags/$tag^" 2> /dev/null || true)
range="${previous:+refs/tags/$previous..}refs/tags/$tag"

changes=$(git log --no-merges --format='- %s (%h)' "$range")
printf '## What changed\n\n%s\n' "${changes:-- Nothing but the version number.}"

if [ -n "$url" ] && [ -n "$previous" ]; then
  printf '\n**All the details**: %s/compare/%s...%s\n' "$url" "$previous" "$tag"
fi
