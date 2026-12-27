#!/bin/bash
# 使用固定自签名证书给 macOS 应用包签名，避免每次构建后 TCC 授权失效。
# 证书 "P2T Local Code Signing" 已导入登录钥匙串并设为 codeSign 信任根，请勿删除或重新生成。
set -euo pipefail
APP_DIR="$(cd "$(dirname "$0")/.." && pwd)/模拟输入助手.app"
IDENTITY="P2T Local Code Signing"

if ! security find-identity -v -p codesigning | grep -q "$IDENTITY"; then
  echo "未找到签名身份 ${IDENTITY}，请从登录钥匙串恢复固定证书（不要重新生成，否则权限会再次失效）" >&2
  exit 1
fi

codesign --force --deep --sign "$IDENTITY" "$APP_DIR"
codesign --verify --verbose=2 "$APP_DIR"
codesign -d -r- "$APP_DIR" 2>&1 | grep designated
