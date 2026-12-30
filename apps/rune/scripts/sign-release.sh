#!/bin/bash
# Signs the beta update archive and writes appcast.xml for the fixed pre-release tag.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/sparkle.sh
ensure_sparkle
VERSION=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "build/Matilde Beta.app/Contents/Info.plist")
OUT="$PWD/build/releases/$VERSION"
REPOSITORY=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["repository"])')
TAG=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["releaseTag"])')
# The update dialog shows this beta's own notes (changelog/<version>.md in apps/rune, same format
# as the repo's changelog). What's New in the Mac and iPhone apps keeps listing full
# releases only; matilde.page/changelog lists beta notes beside them with a Beta label.
python3 - "$OUT/MatildeBeta.html" "$VERSION" <<'PY'
import sys
sys.path.insert(0, "../macos/scripts")
import changelog
fields, body = changelog.require(sys.argv[2], "changelog")
open(sys.argv[1], "w", encoding="utf-8").write(changelog.to_html(fields, body))
PY
ARGS=(--embed-release-notes --download-url-prefix "https://github.com/$REPOSITORY/releases/download/$TAG/" --maximum-deltas 0 "$OUT")
if [[ -n "${SPARKLE_PRIVATE_KEY:-}" ]]; then
    # Pipe the key, never pass it as a command-line argument or echo it to logs.
    printf '%s' "$SPARKLE_PRIVATE_KEY" | "$SPARKLE_DIR/bin/generate_appcast" --ed-key-file - "${ARGS[@]}"
else
    "$SPARKLE_DIR/bin/generate_appcast" --account app.matilde.local "${ARGS[@]}"
fi
python3 scripts/verify-appcast.py "$OUT/appcast.xml" "$VERSION"
