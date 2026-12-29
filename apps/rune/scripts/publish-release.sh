#!/bin/bash
# Publishes the beta build as a GitHub pre-release on the fixed rune-beta tag. It never creates a
# v* tag, never becomes "latest", and never triggers the Release workflow.
set -euo pipefail
: "${GITHUB_SHA:?}"
cd "$(dirname "$0")/.."
TAG=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["releaseTag"])')
REPOSITORY=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["repository"])')
VERSION=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "build/Matilde Beta.app/Contents/Info.plist")
OUT="build/releases/$VERSION"
cat > build/release-notes.md <<'NOTES'
## Matilde Beta

Matilde Beta is the Rune-based app, published as a pre-release beside Matilde. The two apps share your notes and database; the beta has its own app icon, bundle identifier and update feed.

## Download

Download **MatildeBeta.dmg**, open it, and drag Matilde Beta into Applications. Supports Apple silicon Macs (M1 or later) running macOS 14 or later.

## Updates

Matilde Beta checks the beta update feed and offers to install new builds of this pre-release. You can also use the command palette's **Check for Updates...**. Updates and the update feed are verified with Matilde's signing key.
NOTES
if [[ "${SIGN_WITH_APPLE:-}" != true ]]; then
    cat >> build/release-notes.md <<'NOTES'

## First launch

This beta is not Apple-notarized or Developer ID signed. macOS may block its first launch. If you trust this build, follow [Apple's instructions for opening an app from an unknown developer](https://support.apple.com/guide/mac-help/mh40616/mac). Managed Macs may not allow it.
NOTES
fi
if gh release view "$TAG" --repo "$REPOSITORY" >/dev/null 2>&1; then
    # The fixed beta tag keeps its first commit; every run replaces the assets.
    :
else
    gh release create "$TAG" --repo "$REPOSITORY" --prerelease --target "$GITHUB_SHA" --title "Matilde Beta" --notes-file build/release-notes.md
fi
gh release upload "$TAG" "$OUT/MatildeBeta.dmg" "$OUT/appcast.xml" "$OUT/SHA256SUMS" --clobber --repo "$REPOSITORY"
gh release edit "$TAG" --repo "$REPOSITORY" --prerelease --notes-file build/release-notes.md
