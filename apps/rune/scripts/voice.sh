#!/bin/bash
# Pinned Pocket TTS helper for Read it Back: the standalone pocket-tts binary (MIT) that speaks with
# the voice people can download in the app. Only the helper is bundled; the model never is.
#
# Source this file, then call ensure_voice_helper. It sets VOICE_HELPER and VOICE_LICENSE. The
# model's own pins are in src/voice.rs.

VOICE_RELEASE=v4.0.2
VOICE_NAME=pocket-tts-4.0.1-aarch64-apple-darwin
VOICE_SHA256=49136e651701f95d086f34de2c92e3708df884bd5c9607f3f56bfef786c77ba2
VOICE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/.build/voice/$VOICE_SHA256"
VOICE_HELPER="$VOICE_DIR/$VOICE_NAME/pocket-tts"
VOICE_LICENSE="$VOICE_DIR/$VOICE_NAME/LICENSE"

ensure_voice_helper() {
    [[ -x "$VOICE_HELPER" && -f "$VOICE_LICENSE" ]] && return 0
    mkdir -p "$VOICE_DIR"
    local archive="$VOICE_DIR/voice.tar.gz"
    echo "Voice helper $VOICE_RELEASE: downloading from GitHub"
    curl -fsSL -o "$archive" "https://github.com/kyutai-labs/pocket-tts/releases/download/$VOICE_RELEASE/$VOICE_NAME.tar.gz"
    printf '%s  %s\n' "$VOICE_SHA256" "$archive" | shasum -a 256 -c -
    tar -xzf "$archive" -C "$VOICE_DIR"
    rm -f "$archive"
    [[ -x "$VOICE_HELPER" ]] || { echo "Voice helper missing from its archive" >&2; exit 1; }
}
