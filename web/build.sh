#!/usr/bin/env bash
# @author kongweiguang
# nnDesk Web 一键构建脚本（macOS / Linux）：编译 wasm32-unknown-unknown 并输出到 dist/。

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DIST_DIR="$ROOT_DIR/dist"
PKG_DIR="$DIST_DIR/pkg"
WASM_OUT="$ROOT_DIR/target/wasm32-unknown-unknown/release/nndesk_web.wasm"

echo "==> [1/4] 编译 nndesk-web -> wasm32-unknown-unknown (release)..."
(
  cd "$ROOT_DIR"
  RUSTFLAGS='--cfg getrandom_backend="wasm_js"' \
    cargo build --locked --target wasm32-unknown-unknown --release
)

if [ ! -f "$WASM_OUT" ]; then
  echo "ERROR: 未找到预期 WASM 产物：$WASM_OUT" >&2
  exit 1
fi

echo "==> [2/4] 准备输出目录 $DIST_DIR ..."
rm -rf "$DIST_DIR"
mkdir -p "$PKG_DIR"

echo "==> [3/4] 拷贝前端静态资源到 $DIST_DIR ..."
cp -R "$ROOT_DIR/web/." "$DIST_DIR/"

echo "==> [4/4] 运行 wasm-bindgen 生成 ES 绑定 -> $PKG_DIR ..."
wasm-bindgen \
  --target web \
  --no-typescript \
  --out-dir "$PKG_DIR" \
  "$WASM_OUT"

if command -v wasm-opt >/dev/null 2>&1; then
  echo "==> [可选] 使用 wasm-opt (-Oz) 压缩体积..."
  wasm-opt -Oz --strip-debug --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    "$PKG_DIR/nndesk_web_bg.wasm" -o "$PKG_DIR/nndesk_web_bg.wasm"
fi

echo "==> [5/5] 计算产物内容哈希并原子注入 dist/sw.js 与 dist/transport.js ..."
hash_cmd() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$@" | awk '{print $1}'
  else
    shasum -a 256 "$@" | awk '{print $1}'
  fi
}
BUILD_HASH="$(
  find "$DIST_DIR" -type f \( -name '*.wasm' -o -name '*.js' -o -name '*.html' -o -name '*.css' -o -name '*.svg' -o -name '*.webmanifest' \) \
    | LC_ALL=C sort \
    | while IFS= read -r f; do
        printf '%s:%s\n' "${f#"$DIST_DIR/"}" "$(hash_cmd "$f")"
      done \
    | hash_cmd \
    | cut -c1-12
)"
for target in "$DIST_DIR/sw.js" "$DIST_DIR/transport.js"; do
  tmp="${target}.tmp"
  sed "s/__NNDESK_BUILD_ID__/${BUILD_HASH}/g" "$target" > "$tmp"
  mv "$tmp" "$target"
done
echo "    BUILD_ID = $BUILD_HASH"

echo "==> 构建完成！可直接挂载：nndesk-server --web-dir \"$DIST_DIR\""
ls -lh "$PKG_DIR"
