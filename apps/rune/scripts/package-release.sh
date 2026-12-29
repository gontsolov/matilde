#!/bin/bash
# Packages the built beta app: optional notarization, a DMG named MatildeBeta.dmg and SHA256SUMS.
set -euo pipefail
cd "$(dirname "$0")/.."
APP="$PWD/build/Matilde Beta.app"
EXECUTABLE=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["executable"])')
VERSION=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$APP/Contents/Info.plist")
# Reject accidental Intel or universal builds.
[[ "$(lipo -archs "$APP/Contents/MacOS/$EXECUTABLE")" == arm64 ]] || { echo "Beta executable must be arm64 only" >&2; exit 1; }
codesign --verify --deep --strict "$APP"
OUT="$PWD/build/releases/$VERSION"
STAGE="$PWD/build/dmg-stage"
mkdir -p "$OUT"
notarize() {
    xcrun notarytool submit "$1" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD" --wait --output-format json > "$OUT/notarization-result.json"
    python3 - "$OUT/notarization-result.json" <<'PYTHON'
import json, sys
result = json.load(open(sys.argv[1]))
if result.get("status") != "Accepted":
    raise SystemExit(f"Notarization failed: {result}")
PYTHON
}
rm -rf "$STAGE"
mkdir -p "$STAGE"
if [[ "${NOTARIZE:-0}" == 1 ]]; then
    : "${APPLE_ID:?}" "${APPLE_TEAM_ID:?}" "${APPLE_APP_PASSWORD:?}"
    ditto -c -k --keepParent "$APP" "$OUT/notarization.zip"
    notarize "$OUT/notarization.zip"
    xcrun stapler staple "$APP"
    rm "$OUT/notarization.zip"
fi
ditto "$APP" "$STAGE/Matilde Beta.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Matilde Beta" -srcfolder "$STAGE" -ov -format UDZO "$OUT/MatildeBeta.dmg"
if [[ "${NOTARIZE:-0}" == 1 ]]; then
    codesign --force --sign "$CODE_SIGN_IDENTITY" --timestamp "$OUT/MatildeBeta.dmg"
    notarize "$OUT/MatildeBeta.dmg"
    xcrun stapler staple "$OUT/MatildeBeta.dmg"
    xcrun stapler validate "$OUT/MatildeBeta.dmg"
fi
(
    cd "$OUT"
    shasum -a 256 MatildeBeta.dmg > SHA256SUMS
)
echo "Packaged $OUT/MatildeBeta.dmg"
