#!/bin/bash
# 一键构建并发布到 Releases（支持 GitHub 与自建 Gitea）。
#
# 用法：
#   ./scripts/release.sh                 # 使用 Cargo.toml 中的版本号，发布到 GitHub
#   ./scripts/release.sh 1.2.0 gitea     # 指定版本号并发布到 Gitea
#
# 环境变量：
#   GH_TOKEN      GitHub 令牌（也可用已登录的 gh CLI）
#   GITEA_TOKEN   Gitea 访问令牌
#   GITEA_URL     Gitea 地址，例如 http://192.168.88.8:3000
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:-$(grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')}"
PLATFORM="${2:-github}"
TAG="v$VERSION"

mkdir -p dist

echo "==> 构建 macOS (arm64)"
cargo build --release --target aarch64-apple-darwin
./scripts/package_macos_app.sh
# 附件名使用 ASCII：gh CLI 上传时中文文件名会被截断
rm -f dist/paste2typing-macos-arm64.zip
(cd dist && zip -qr "paste2typing-macos-arm64.zip" "模拟输入助手.app")

echo "==> 构建 Windows (x64)"
./scripts/build_windows.sh
rm -f dist/paste2typing-windows-x64.zip
zip -j -q "dist/paste2typing-windows-x64.zip" target/x86_64-pc-windows-gnu/release/paste2typing.exe

ls -l dist/*.zip

case "$PLATFORM" in
  github)
    command -v gh >/dev/null || { echo "未安装 gh CLI：brew install gh" >&2; exit 1; }
    if gh release view "$TAG" >/dev/null 2>&1; then
      gh release upload "$TAG" dist/*.zip --clobber
    else
      gh release create "$TAG" dist/*.zip --title "$TAG" --generate-notes
    fi
    echo "已发布到 GitHub Release：$TAG"
    ;;
  gitea)
    : "${GITEA_TOKEN:?请设置 GITEA_TOKEN}"
    : "${GITEA_URL:?请设置 GITEA_URL，例如 http://192.168.88.8:3000}"
    REPO="${GITEA_REPO:-$(git remote get-url origin | sed -E 's#.*[:/]([^/]+)/([^/]+)(\.git)?$#\1/\2#')}"
    API="$GITEA_URL/api/v1/repos/$REPO/releases"

    release_id="$(curl -fsS -H "Authorization: token $GITEA_TOKEN" "$API" \
      | tr '{' '\n' | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2 || true)"

    if [ -z "$release_id" ]; then
      echo "==> 创建 Gitea Release $TAG"
      payload=$(printf '{"tag_name":"%s","name":"%s","body":"由 scripts/release.sh 自动发布","draft":false,"prerelease":false}' "$TAG" "$TAG")
      release_id="$(curl -fsS -X POST -H "Authorization: token $GITEA_TOKEN" -H "Content-Type: application/json" \
        -d "$payload" "$API" | tr '{' '\n' | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)"
    fi

    echo "==> 上传附件到 Release $release_id"
    for file in dist/*.zip; do
      curl -fsS -X POST -H "Authorization: token $GITEA_TOKEN" \
        -F "attachment=@$file" \
        "$API/$release_id/assets?name=$(basename "$file")" >/dev/null
      echo "  已上传 $(basename "$file")"
    done
    echo "已发布到 Gitea Release：$TAG"
    ;;
  *)
    echo "未知平台：${PLATFORM}（可选 github / gitea）" >&2
    exit 1
    ;;
esac
