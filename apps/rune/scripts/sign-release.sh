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
# Embed the newest friendly changelog entry as the update dialog's release notes, like the Mac
# release feed. It is the same file the What's New dialog shows.
python3 - "$OUT/MatildeBeta.html" <<'PY'
import sys
sys.path.insert(0, "../macos/scripts")
import changelog
fields, body = changelog.entries()[0]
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
