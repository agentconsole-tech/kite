#!/usr/bin/env bash
# Build and stage "Kite Code.app" from the Kite GPUI editor fork.
#
# Usage:
#   ./scripts/build-kite-code-macos.sh                 # release-lto, host arch
#   PROFILE=release ./scripts/build-kite-code-macos.sh # faster functional build
#   KITE_CODESIGN_IDENTITY="Developer ID Application: …" ./scripts/build-kite-code-macos.sh
#
# Output: target/kite-code/Kite Code.app
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PROFILE="${PROFILE:-release-lto}"
VERSION="${KITE_CODE_VERSION:-0.19.0}"
IDENTITY="${KITE_CODESIGN_IDENTITY:--}"
APP_NAME="Kite Code.app"
STAGE="$ROOT/target/kite-code"
APP="$STAGE/$APP_NAME"
TEMPLATE="$ROOT/extra/macos/$APP_NAME"
ICON_SRC="$ROOT/../../app/src-tauri/icons/icon.icns"

if [ -n "${TARGET:-}" ]; then
  BIN="$ROOT/target/$TARGET/$PROFILE/lapce"
else
  BIN="$ROOT/target/$PROFILE/lapce"
fi

echo "=== Building Kite Code ($PROFILE) ==="
BUILD_ARGS=(build --profile "$PROFILE" --no-default-features \
  --features vendored-fonts,runtime-shaders,serde)
if [ -n "${TARGET:-}" ]; then
  BUILD_ARGS+=(--target "$TARGET")
fi
KITE_CODE_VERSION="$VERSION" RELEASE_TAG_NAME="v$VERSION" \
  cargo "${BUILD_ARGS[@]}"

if [ ! -x "$BIN" ]; then
  echo "error: expected binary at $BIN" >&2
  exit 1
fi

echo "=== Staging $APP ==="
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp -R "$TEMPLATE/Contents/." "$APP/Contents/"
cp "$BIN" "$APP/Contents/MacOS/lapce"

if [ -f "$ICON_SRC" ]; then
  cp "$ICON_SRC" "$APP/Contents/Resources/kite.icns"
else
  echo "warning: no icon at $ICON_SRC; bundle will use the template icon" >&2
  [ -f "$TEMPLATE/Contents/Resources/kite.icns" ] && \
    cp "$TEMPLATE/Contents/Resources/kite.icns" "$APP/Contents/Resources/kite.icns"
fi

/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" \
  "$APP/Contents/Info.plist" >/dev/null

echo "=== Signing ($IDENTITY) ==="
if [ "$IDENTITY" = "-" ]; then
  codesign --force --deep --sign - "$APP"
else
  ENTITLEMENTS=()
  [ -f "$ROOT/extra/macos/entitlements.plist" ] && \
    ENTITLEMENTS=(--entitlements "$ROOT/extra/macos/entitlements.plist")
  codesign --force --options runtime --timestamp \
    "${ENTITLEMENTS[@]}" --sign "$IDENTITY" "$APP/Contents/MacOS/lapce"
  codesign --force --options runtime --timestamp \
    "${ENTITLEMENTS[@]}" --sign "$IDENTITY" "$APP"
fi

codesign --verify --deep --strict "$APP"
echo "=== Built $APP ==="
