#!/usr/bin/env bash
set -euo pipefail

# Builds a clean 1-download Linux ZergVOD.AppImage (or validates ZergVOD.AppDir with --appdir-only).
# Usage: ./packaging/linux/build_appimage.sh <ZergVOD-bin> <version> <arch> <out-dir> [--appdir-only]

ZERGVOD_BIN="${1:?missing ZergVOD binary path}"
VERSION="${2:?missing version}"
ARCH="${3:-x86_64}"
OUT_DIR="${4:-dist}"
MODE="${5:-appimage}"

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APPDIR="$OUT_DIR/ZergVOD.AppDir"

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/icons/hicolor/16x16/apps" \
  "$APPDIR/usr/share/icons/hicolor/32x32/apps" \
  "$APPDIR/usr/share/icons/hicolor/64x64/apps" \
  "$APPDIR/usr/share/icons/hicolor/128x128/apps" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps"

cp "$ZERGVOD_BIN" "$APPDIR/usr/bin/ZergVOD"
chmod +x "$APPDIR/usr/bin/ZergVOD"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "${0}")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/ZergVOD" "$@"
EOF
chmod +x "$APPDIR/AppRun"

DESKTOP_SRC="$REPO_ROOT/packaging/linux/com.qubitman.ZergVOD.desktop"
cp "$DESKTOP_SRC" "$APPDIR/com.qubitman.ZergVOD.desktop"
cp "$DESKTOP_SRC" "$APPDIR/usr/share/applications/com.qubitman.ZergVOD.desktop"
cp "$REPO_ROOT/packaging/linux/com.qubitman.ZergVOD.metainfo.xml" "$APPDIR/usr/share/metainfo/com.qubitman.ZergVOD.metainfo.xml"

PNG_DIR="$REPO_ROOT/assets/icons/png"
cp "$PNG_DIR/zergvod-16.png"  "$APPDIR/usr/share/icons/hicolor/16x16/apps/com.qubitman.ZergVOD.png"
cp "$PNG_DIR/zergvod-32.png"  "$APPDIR/usr/share/icons/hicolor/32x32/apps/com.qubitman.ZergVOD.png"
cp "$PNG_DIR/zergvod-64.png"  "$APPDIR/usr/share/icons/hicolor/64x64/apps/com.qubitman.ZergVOD.png"
cp "$PNG_DIR/zergvod-128.png" "$APPDIR/usr/share/icons/hicolor/128x128/apps/com.qubitman.ZergVOD.png"
cp "$PNG_DIR/zergvod-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/com.qubitman.ZergVOD.png"
cp "$PNG_DIR/zergvod-512.png" "$APPDIR/usr/share/icons/hicolor/512x512/apps/com.qubitman.ZergVOD.png"
cp "$REPO_ROOT/assets/icons/zergvod-app.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/com.qubitman.ZergVOD.svg"
cp "$PNG_DIR/zergvod-256.png" "$APPDIR/com.qubitman.ZergVOD.png"
ln -sf com.qubitman.ZergVOD.png "$APPDIR/.DirIcon"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPDIR/com.qubitman.ZergVOD.desktop"
fi

if [ "$MODE" = "--appdir-only" ]; then
  echo "PASS ZergVOD.AppDir validated at $APPDIR"
  exit 0
fi

TOOL="${APPIMAGETOOL:-appimagetool}"
OUT_APPIMAGE="$OUT_DIR/ZergVOD-${VERSION}-linux-${ARCH}.AppImage"
rm -f "$OUT_APPIMAGE"

ARCH="$ARCH" "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT_APPIMAGE"
chmod +x "$OUT_APPIMAGE"
ls -lh "$OUT_APPIMAGE"
sha256sum "$OUT_APPIMAGE"
