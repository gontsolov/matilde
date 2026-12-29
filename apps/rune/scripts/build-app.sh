#!/bin/bash
# Builds the Rune app into the Matilde Beta bundle: apps/rune/build/Matilde Beta.app.
# Apple silicon only, optimised build, Sparkle embedded for updates, signed inside-out.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
APP="$PWD/build/Matilde Beta.app"
DIST="$PWD/../macos"
SIGN_IDENTITY="${CODE_SIGN_IDENTITY:--}"
EXECUTABLE=$(python3 -c 'import json;print(json.load(open("Config/release.json"))["executable"])')

source scripts/sparkle.sh
ensure_sparkle
source scripts/voice.sh
ensure_voice_helper

cargo build --release --locked --bin matilde-rune
BIN="$PWD/target/release/matilde-rune"
[[ "$(lipo -archs "$BIN")" == arm64 ]] || { echo "Beta executable must be arm64 only" >&2; exit 1; }

# This is exclusively the generated app bundle, never a user's installation.
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks" "$APP/Contents/Helpers"
cp "$BIN" "$APP/Contents/MacOS/$EXECUTABLE"
cp "$VOICE_HELPER" "$APP/Contents/Helpers/matilde-voice"
cp "$VOICE_LICENSE" "$APP/Contents/Resources/Voice-LICENSE.txt"
cp assets/Voice-NOTICE.txt "$APP/Contents/Resources/Voice-NOTICE.txt"
ditto "$SPARKLE_DIR/Sparkle.framework" "$APP/Contents/Frameworks/Sparkle.framework"
cp "$SPARKLE_DIR/LICENSE" "$APP/Contents/Resources/Sparkle-LICENSE.txt"
cp "$DIST/Sources/Matilde/Resources/Fonts/OFL.txt" "$APP/Contents/Resources/Newsreader-OFL.txt"
cp "$DIST/assets/tabler-icons/LICENSE" "$APP/Contents/Resources/Tabler-LICENSE.txt"

# The same app icon as the Mac app.
ICONSET="$PWD/build/Matilde.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$DIST/assets/AppIcon.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$DIST/assets/AppIcon.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Matilde.icns"
python3 scripts/write-info.py "$APP/Contents/Info.plist"

# The friendly changelog (changelog/*.md at the repo root) is embedded in the binary by build.rs
# for What's New in Matilde; validate it the same way the Mac app's build does.
python3 "$DIST/scripts/changelog.py" check

SIGN_FLAGS=(--force --sign "$SIGN_IDENTITY")
if [[ "$SIGN_IDENTITY" != '-' ]]; then SIGN_FLAGS+=(--options runtime --timestamp); fi
FRAMEWORK="$APP/Contents/Frameworks/Sparkle.framework"
# Sign from the inside out; never use --deep for signing.
for part in XPCServices/Installer.xpc XPCServices/Downloader.xpc Autoupdate Updater.app; do
    codesign "${SIGN_FLAGS[@]}" "$FRAMEWORK/Versions/B/$part"
done
codesign "${SIGN_FLAGS[@]}" "$FRAMEWORK"
codesign "${SIGN_FLAGS[@]}" --identifier app.matilde.beta.voice "$APP/Contents/Helpers/matilde-voice"
codesign "${SIGN_FLAGS[@]}" "$APP"
codesign --verify --deep --strict "$APP"
echo "Built $APP"
