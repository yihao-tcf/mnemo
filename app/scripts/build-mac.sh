#!/usr/bin/env bash
# 打 macOS 安装包（默认 Apple 芯片 aarch64；传 x86_64-apple-darwin 打 Intel 版）。
# mnemo-mcp（MCP 服务 / 召回 hook / 命令行）要和主程序放在一起，作为 sidecar 打进 Contents/MacOS/。
# 没有开发者证书，用 ad-hoc 签名；别人下载后首次打开需要右键 → 打开（或 xattr -cr）。
set -euo pipefail

TARGET="${1:-aarch64-apple-darwin}"
APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TAURI_DIR="$APP_DIR/src-tauri"

if command -v brew >/dev/null && [ -d "$(brew --prefix rustup 2>/dev/null)/bin" ]; then
  export PATH="$(brew --prefix rustup)/bin:$PATH"
fi
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"

echo "==> 编译 mnemo-mcp（${TARGET}，release）"
(cd "$TAURI_DIR" && cargo build --release --bin mnemo-mcp --target "$TARGET")
mkdir -p "$TAURI_DIR/binaries"
cp "$TAURI_DIR/target/$TARGET/release/mnemo-mcp" "$TAURI_DIR/binaries/mnemo-mcp-$TARGET"

echo "==> 打包智忆（${TARGET}）"
cd "$APP_DIR"
pnpm tauri build --target "$TARGET" --bundles app,dmg \
  --config '{"bundle":{"externalBin":["binaries/mnemo-mcp"],"macOS":{"signingIdentity":"-"}}}'

echo "==> 产物"
ls -lh "$TAURI_DIR/target/$TARGET/release/bundle/dmg/"*.dmg
ls -d "$TAURI_DIR/target/$TARGET/release/bundle/macos/"*.app
