#!/bin/bash
# 在 macOS 上交叉编译 Windows (x86_64-pc-windows-gnu) 版本。
# 依赖：rustup（~/.cargo/bin）、mingw-w64（brew install mingw-w64）。
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/mingw-w64/bin:$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc

if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then
  echo "缺少 mingw-w64，请先执行：brew install mingw-w64" >&2
  exit 1
fi

cargo build --release --target x86_64-pc-windows-gnu
echo "产物：target/x86_64-pc-windows-gnu/release/paste2typing.exe"
