#!/bin/bash
# 打包 macOS .app（从源码生成到 dist/ 目录），用于本地分发与 GitHub Release。
# 依赖：sips、iconutil（macOS 自带）；签名可选用固定自签名证书。
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="模拟输入助手"
BUNDLE_ID="com.example.simulate-input-helper"
EXECUTABLE="paste2typing"
TARGET="aarch64-apple-darwin"
IDENTITY="${SIGN_IDENTITY:-P2T Local Code Signing}"

if [ ! -f "target/$TARGET/release/$EXECUTABLE" ]; then
  echo "未找到 target/$TARGET/release/${EXECUTABLE}，请先执行：cargo build --release --target $TARGET" >&2
  exit 1
fi

APP_DIR="dist/$APP_NAME.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

# 1. 图标：logo.png 加浅色底衬后生成 .icns
ICONSET="$(mktemp -d)"
sips -z 760 760 src/logo.png --out "$ICONSET/logo.png" >/dev/null
sips -p 1024 1024 --padColor F4F6FB "$ICONSET/logo.png" --out "$ICONSET/icon_1024.png" >/dev/null
mkdir -p "$ICONSET/AppIcon.iconset"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" "$ICONSET/icon_1024.png" --out "$ICONSET/AppIcon.iconset/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z "$d" "$d" "$ICONSET/icon_1024.png" --out "$ICONSET/AppIcon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET/AppIcon.iconset" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"

# 2. Info.plist
cat > "$APP_DIR/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIconFile</key>
    <string>AppIcon.icns</string>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
    <key>CFBundleShortVersionString</key>
    <string>$(grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')</string>
    <key>CFBundleVersion</key>
    <string>$(grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')</string>
    <key>LSUIElement</key>
    <false/>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>$EXECUTABLE</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
PLIST

# 3. 可执行文件
cp "target/$TARGET/release/$EXECUTABLE" "$APP_DIR/Contents/MacOS/$EXECUTABLE"

# 4. 签名（可选：没有固定证书时退化为 ad-hoc）
if security find-identity -v -p codesigning 2>/dev/null | grep -q "$IDENTITY"; then
  codesign --force --deep --sign "$IDENTITY" "$APP_DIR"
else
  echo "未找到签名身份 ${IDENTITY}，使用 ad-hoc 签名（更新后需重新授权）"
  codesign --force --deep --sign - "$APP_DIR"
fi

echo "已生成：$APP_DIR"
echo "打包发布：cd dist && zip -r ../dist/$APP_NAME.zip "$APP_NAME.app""
