#!/usr/bin/env bash
# @author kongweiguang
# nnDesk 发布产物解压指引：把加密的 .7z 发布包解密为原始安装归档。
#
# 用法：
#   ./scripts/decrypt-archive.sh <file.7z> [输出目录]
#   ./scripts/decrypt-archive.sh nnDesk-v0.1.2-windows-x86_64-setup.exe.7z ./downloads
#
# 需要 7-Zip（Windows/macOS 安装 7-Zip、Keka 或 The Unarchiver；Linux 安装 p7zip-full）。
# 会交互提示输入 AES 密码（发布者通过带外渠道分发）。

set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  echo "用法：$0 <file.7z> [输出目录]" >&2
  echo "示例：$0 nnDesk-v0.1.2-windows-x86_64-setup.exe.7z ./downloads" >&2
  exit 2
fi

ARCHIVE="$1"
OUT_DIR="${2:-.}"

if ! command -v 7z >/dev/null 2>&1; then
  echo "错误：未找到 7z 命令。请安装 7-Zip（Windows）、p7zip-full（Linux）或使用 Keka/The Unarchiver（macOS）。" >&2
  exit 1
fi

if [[ ! -f "$ARCHIVE" ]]; then
  echo "错误：找不到归档文件：$ARCHIVE" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

echo "==> 解压加密归档：$ARCHIVE"
echo "==> 请按提示输入发布方分发的 AES 密码。"
7z x -y -o"$OUT_DIR" "$ARCHIVE"

echo "==> 完成，输出目录：$OUT_DIR"
ls -la "$OUT_DIR"
