#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="SS Client"
BUNDLE_ID="com.ss-client.app"
EXECUTABLE="ss-client"

VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/p' Cargo.toml | tr -d '\r' | sed -n 's/^version = "\(.*\)"$/\1/p' | head -n 1)"
if [[ -z "$VERSION" ]]; then
    echo "无法从 Cargo.toml 读取 workspace 版本" >&2
    exit 1
fi

ARCH_LABEL="${MACOS_ARCH:-$(uname -m)}"
DIST_DIR="$ROOT/dist"
BUILD_DIR="$DIST_DIR/macos-build"
APP_DIR="$BUILD_DIR/${APP_NAME}.app"
CONTENTS_DIR="$APP_DIR/Contents"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
ICONSET_DIR="$BUILD_DIR/AppIcon.iconset"
ICON_SOURCE="$BUILD_DIR/AppIcon-256.png"
BIN_PATH="$ROOT/target/release/$EXECUTABLE"

if [[ -n "${MACOS_TARGET:-}" ]]; then
    BIN_PATH="$ROOT/target/${MACOS_TARGET}/release/$EXECUTABLE"
fi

echo "==> 构建 ss-client ${VERSION} (${ARCH_LABEL})"
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    if [[ -n "${MACOS_TARGET:-}" ]]; then
        # shellcheck disable=SC2086
        cargo ${CARGO_ARGS:-} build --release -p ss-client --target "$MACOS_TARGET"
    else
        # shellcheck disable=SC2086
        cargo ${CARGO_ARGS:-} build --release -p ss-client
    fi
fi
if [[ ! -x "$BIN_PATH" ]]; then
    echo "未找到可执行文件: $BIN_PATH" >&2
    exit 1
fi

echo "==> 生成 App 包"
rm -rf "$APP_DIR" "$ICONSET_DIR"
mkdir -p "$CONTENTS_DIR/MacOS" "$RESOURCES_DIR" "$ICONSET_DIR"
cp "$BIN_PATH" "$CONTENTS_DIR/MacOS/$EXECUTABLE"
chmod 755 "$CONTENTS_DIR/MacOS/$EXECUTABLE"

sips -s format png "$ROOT/assets/ss-client.ico" --out "$ICON_SOURCE" >/dev/null
make_icon() {
    local size="$1"
    local name="$2"
    sips -z "$size" "$size" "$ICON_SOURCE" --out "$ICONSET_DIR/$name" >/dev/null
}
make_icon 16 icon_16x16.png
make_icon 32 icon_16x16@2x.png
make_icon 32 icon_32x32.png
make_icon 64 icon_32x32@2x.png
make_icon 128 icon_128x128.png
make_icon 256 icon_128x128@2x.png
make_icon 256 icon_256x256.png
make_icon 512 icon_256x256@2x.png
make_icon 512 icon_512x512.png
make_icon 1024 icon_512x512@2x.png
iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/AppIcon.icns"

cp "$ROOT/LICENSE" "$RESOURCES_DIR/LICENSE.txt"
cp "$ROOT/assets/OFL-NotoSansSC.txt" "$RESOURCES_DIR/OFL-NotoSansSC.txt"
cp "$ROOT/README.md" "$RESOURCES_DIR/README.md"

cat > "$CONTENTS_DIR/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>${EXECUTABLE}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>Copyright (c) 2026 SS Client Contributors</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF

echo "==> Ad-hoc 签名"
codesign --force --sign - "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

echo "==> 生成 DMG 安装镜像"
STAGING_DIR="$BUILD_DIR/dmg"
DMG_PATH="$DIST_DIR/${EXECUTABLE}-${VERSION}-macos-${ARCH_LABEL}.dmg"
rm -rf "$STAGING_DIR"
mkdir -p "$STAGING_DIR"
ditto "$APP_DIR" "$STAGING_DIR/${APP_NAME}.app"
ln -s /Applications "$STAGING_DIR/Applications"
rm -f "$DMG_PATH"
hdiutil create -volname "$APP_NAME" -srcfolder "$STAGING_DIR" -ov -format UDZO "$DMG_PATH" >/dev/null
hdiutil verify "$DMG_PATH" >/dev/null

echo "==> 导出可直接安装的 App"
DIST_APP="$DIST_DIR/${APP_NAME}.app"
rm -rf "$DIST_APP"
ditto "$APP_DIR" "$DIST_APP"

echo "==> 验证安装镜像"
MOUNT_POINT="$(mktemp -d "${TMPDIR:-/tmp}/ss-client-dmg.XXXXXX")"
trap 'hdiutil detach "$MOUNT_POINT" -quiet >/dev/null 2>&1 || true; rmdir "$MOUNT_POINT" >/dev/null 2>&1 || true' EXIT
hdiutil attach "$DMG_PATH" -nobrowse -readonly -mountpoint "$MOUNT_POINT" >/dev/null
test -d "$MOUNT_POINT/${APP_NAME}.app"
test -L "$MOUNT_POINT/Applications"
codesign --verify --deep --strict "$MOUNT_POINT/${APP_NAME}.app"
hdiutil detach "$MOUNT_POINT" -quiet >/dev/null
rmdir "$MOUNT_POINT"
trap - EXIT

echo
echo "打包完成:"
echo "  应用:   $DIST_APP"
echo "  安装包: $DMG_PATH"
