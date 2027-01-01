#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_DIR="$HERE/build"
RELEASE_TAG="v2.4.2373"
SERVER_JAR_NAME="Suwayomi-Server-${RELEASE_TAG}.jar"
RELEASE_BASE="https://github.com/Suwayomi/Suwayomi-Server/releases/download/${RELEASE_TAG}"
DEFAULT_SERVER_JAR="$BUILD_DIR/$SERVER_JAR_NAME"
SERVER_JAR="${SERVER_JAR:-$DEFAULT_SERVER_JAR}"
OUT="$BUILD_DIR/extension-host.jar"

mkdir -p "$BUILD_DIR"

if [ ! -f "$SERVER_JAR" ]; then
    if [ "$SERVER_JAR" != "$DEFAULT_SERVER_JAR" ]; then
        echo "error: server jar not found: $SERVER_JAR" >&2
        exit 1
    fi
    TMP_JAR="$BUILD_DIR/${SERVER_JAR_NAME}.tmp"
    CHECKSUMS="$BUILD_DIR/Checksums.sha256"
    trap 'rm -f "$TMP_JAR" "$CHECKSUMS"' EXIT
    curl -fsSL -o "$TMP_JAR" "$RELEASE_BASE/$SERVER_JAR_NAME"
    curl -fsSL -o "$CHECKSUMS" "$RELEASE_BASE/Checksums.sha256"
    EXPECTED="$(tr -d '\r' < "$CHECKSUMS" | awk -v f="$SERVER_JAR_NAME" '$2 == f { print $1 }')"
    if [ -z "$EXPECTED" ]; then
        echo "error: checksum entry not found for $SERVER_JAR_NAME" >&2
        exit 1
    fi
    if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL="$(sha256sum "$TMP_JAR" | awk '{ print $1 }')"
    else
        ACTUAL="$(shasum -a 256 "$TMP_JAR" | awk '{ print $1 }')"
    fi
    if [ "$ACTUAL" != "$EXPECTED" ]; then
        echo "error: sha256 mismatch for $SERVER_JAR_NAME: expected $EXPECTED, got $ACTUAL" >&2
        exit 1
    fi
    mv "$TMP_JAR" "$SERVER_JAR"
    rm -f "$CHECKSUMS"
    trap - EXIT
fi

mapfile -t SOURCES < <(find "$HERE/src" -name '*.kt' -print | sort)
if [ "${#SOURCES[@]}" -eq 0 ]; then
    echo "error: no Kotlin sources under $HERE/src" >&2
    exit 1
fi

kotlinc -jvm-target 21 -cp "$SERVER_JAR" -d "$OUT" "${SOURCES[@]}"
echo "built $OUT"
