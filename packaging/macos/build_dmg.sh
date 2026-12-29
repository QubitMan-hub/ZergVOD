#!/usr/bin/env bash
set -euo pipefail

# Builds a clean 1-download ZergVOD.dmg containing ZergVOD.app (icon, Info.plist, permissions).
# Usage: ./packaging/macos/build_dmg.sh <path-to-ZergVOD-binary> <version> <arch> <output-dir>

BIN_PATH="${1:?missing ZergVOD binary path}"
VERSION="${2:?missing version}"
ARCH="${3:-arm64}"
OUT_DIR="${4:-dist}"

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APP_DIR="$WORK_DIR/ZergVOD.app"
ICONSET_DIR="$WORK_DIR/ZergVOD.iconset"
STAGE_DIR="$WORK_DIR/dmg-stage"

mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources" "$ICONSET_DIR" "$STAGE_DIR" "$OUT_DIR"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/ZergVOD"
chmod +x "$APP_DIR/Contents/MacOS/ZergVOD"

sed "s/__ZERGVOD_VERSION__/${VERSION}/g" "$REPO_ROOT/packaging/macos/Info.plist" > "$APP_DIR/Contents/Info.plist"

# Assemble macOS multi-resolution .icns from PNG masters.
PNG_DIR="$REPO_ROOT/assets/icons/png"
cp "$PNG_DIR/zergvod-16.png"  "$ICONSET_DIR/icon_16x16.png"
cp "$PNG_DIR/zergvod-32.png"  "$ICONSET_DIR/icon_16x16@2x.png"
cp "$PNG_DIR/zergvod-32.png"  "$ICONSET_DIR/icon_32x32.png"
cp "$PNG_DIR/zergvod-64.png"  "$ICONSET_DIR/icon_32x32@2x.png"
cp "$PNG_DIR/zergvod-128.png" "$ICONSET_DIR/icon_128x128.png"
cp "$PNG_DIR/zergvod-256.png" "$ICONSET_DIR/icon_128x128@2x.png"
cp "$PNG_DIR/zergvod-256.png" "$ICONSET_DIR/icon_256x256.png"
cp "$PNG_DIR/zergvod-512.png" "$ICONSET_DIR/icon_256x256@2x.png"
cp "$PNG_DIR/zergvod-512.png" "$ICONSET_DIR/icon_512x512.png"
sips -z 1024 1024 "$PNG_DIR/zergvod-512.png" --out "$ICONSET_DIR/icon_512x512@2x.png" >/dev/null
iconutil -c icns "$ICONSET_DIR" -o "$APP_DIR/Contents/Resources/ZergVOD.icns"

# Ad-hoc sign by default (or use APPLE_SIGNING_IDENTITY for Developer ID).
SIGN_ID="${APPLE_SIGNING_IDENTITY:--}"
codesign --force --deep --sign "$SIGN_ID" "$APP_DIR"

cp -R "$APP_DIR" "$STAGE_DIR/ZergVOD.app"
ln -s /Applications "$STAGE_DIR/Applications"

DMG_NAME="ZergVOD-${VERSION}-macos-${ARCH}.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
rm -f "$DMG_PATH"

hdiutil create \
  -volname "ZergVOD" \
  -srcfolder "$STAGE_DIR" \
  -ov \
  -format UDZO \
  "$DMG_PATH"

ls -lh "$DMG_PATH"
shasum -a 256 "$DMG_PATH"
