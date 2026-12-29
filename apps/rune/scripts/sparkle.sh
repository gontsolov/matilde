#!/bin/bash
# Pinned Sparkle release for the beta app: Sparkle.framework, LICENSE and the signing tools
# (bin/generate_appcast). Reuses an existing Swift Package Manager artifact when it is the pinned
# version (apps/macos/.build/artifacts/sparkle/Sparkle, or SPARKLE_SOURCE); otherwise downloads
# the official tarball and checks its pinned SHA-256 from Config/release.json.
#
# Source this file, then call ensure_sparkle. It sets SPARKLE_VERSION, SPARKLE_SHA256 and
# SPARKLE_DIR.

RUNE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

_sparkle_field() {
    python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$RUNE_DIR/Config/release.json" "$1"
}

SPARKLE_VERSION="$(_sparkle_field sparkleVersion)"
SPARKLE_SHA256="$(_sparkle_field sparkleSHA256)"
SPARKLE_DIR="$RUNE_DIR/.build/sparkle/$SPARKLE_VERSION"

ensure_sparkle() {
    local framework="$SPARKLE_DIR/Sparkle.framework"
    if [[ -d "$framework" && -x "$SPARKLE_DIR/bin/generate_appcast" && -f "$SPARKLE_DIR/LICENSE" ]]; then
        return 0
    fi
    mkdir -p "$SPARKLE_DIR"

    # Reuse an existing SPM artifact when it is the pinned version.
    local artifact="${SPARKLE_SOURCE:-$RUNE_DIR/../macos/.build/artifacts/sparkle/Sparkle}"
    local spm="$artifact/Sparkle.xcframework/macos-arm64_x86_64/Sparkle.framework"
    if [[ -d "$spm" && -x "$artifact/bin/generate_appcast" && -f "$artifact/LICENSE" ]]; then
        local found
        found="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$spm/Versions/B/Resources/Info.plist" 2>/dev/null || true)"
        if [[ "$found" == "$SPARKLE_VERSION" ]]; then
            echo "Sparkle $SPARKLE_VERSION: using $artifact"
            rm -rf "$framework" "$SPARKLE_DIR/bin"
            ditto "$spm" "$framework"
            ditto "$artifact/bin" "$SPARKLE_DIR/bin"
            cp "$artifact/LICENSE" "$SPARKLE_DIR/LICENSE"
            return 0
        fi
    fi

    # Otherwise fetch the pinned release and verify its SHA-256 before unpacking.
    local archive="$SPARKLE_DIR/Sparkle-$SPARKLE_VERSION.tar.xz"
    echo "Sparkle $SPARKLE_VERSION: downloading from GitHub"
    curl -fsSL -o "$archive.tmp" "https://github.com/sparkle-project/Sparkle/releases/download/$SPARKLE_VERSION/Sparkle-$SPARKLE_VERSION.tar.xz"
    printf '%s  %s\n' "$SPARKLE_SHA256" "$archive.tmp" | shasum -a 256 -c -
    mv "$archive.tmp" "$archive"
    local extract="$SPARKLE_DIR/extract"
    rm -rf "$extract"
    mkdir -p "$extract"
    tar -xJf "$archive" -C "$extract" ./Sparkle.framework ./bin ./LICENSE
    rm -rf "$framework" "$SPARKLE_DIR/bin"
    mv "$extract/Sparkle.framework" "$extract/bin" "$extract/LICENSE" "$SPARKLE_DIR/"
    rm -rf "$extract" "$archive"
    local version
    version="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$framework/Versions/B/Resources/Info.plist")"
    if [[ "$version" != "$SPARKLE_VERSION" ]]; then
        echo "Sparkle version mismatch: found $version, expected $SPARKLE_VERSION" >&2
        exit 1
    fi
}
