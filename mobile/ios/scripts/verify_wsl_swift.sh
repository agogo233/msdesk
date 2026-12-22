#!/usr/bin/env bash
# @author kongweiguang
#
# 在 WSL2 (Ubuntu 22.04+) 或 Linux 宿主环境下编译 Linux 版 libnndesk_mobile_core.a，
# 同步产物至 rust/target 并通过 NNDESK_SWIFT_HOST_FFI=1 运行 Swift 6 编译与测试套件。

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
MOBILE_ROOT="$(cd "${IOS_DIR}/.." && pwd)"
RUST_DIR="${MOBILE_ROOT}/rust"

export PATH="/usr/local/bin:/usr/share/swift/usr/bin:$HOME/.cargo/bin:$PATH"

PROFILE="${NNDESK_RUST_PROFILE:-debug}"
BUILD_ONLY=0
SWIFT_TEST_ARGS=()

# 解析脚本参数：支持 --release、--build-only，其余参数原样透传给 swift test（例如 --filter）。
parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --release)
        PROFILE="release"
        shift
        ;;
      --debug)
        PROFILE="debug"
        shift
        ;;
      --build-only)
        BUILD_ONLY=1
        shift
        ;;
      -h|--help)
        cat <<'EOF'
用法: ./ios/scripts/verify_wsl_swift.sh [--debug|--release] [--build-only] [swift-test-args...]

说明:
  1. 在 WSL2 Linux 原生 ext4 缓存目录编译 nndesk-mobile-core (产出 libnndesk_mobile_core.a)
  2. 将编译产物同步回 code/nndesk-mobile/rust/target/<profile>/ 兼容默认 Package.swift 搜索路径
  3. 以 NNDESK_SWIFT_HOST_FFI=1 运行 swift build 与 swift test
EOF
        exit 0
        ;;
      *)
        SWIFT_TEST_ARGS+=("$1")
        shift
        ;;
    esac
  done
}

# 校验 WSL2 / Linux 下 Swift 6、Rust 1.98+ 与 Clang 工具链就绪状态。
ensure_linux_toolchain() {
  for tool in swift cargo rustc clang pkg-config; do
    if ! command -v "${tool}" >/dev/null 2>&1; then
      echo "[verify_wsl_swift] 错误: 缺少必需工具 ${tool}" >&2
      exit 1
    fi
  done

  echo "[verify_wsl_swift] 工具链版本核验:"
  swift --version | head -n 2
  rustc --version
  if command -v xtool >/dev/null 2>&1; then
    xtool --version || true
  fi
}

# 在 WSL2 原生 ext4 文件系统编译 Rust 核心库以避免 /mnt/c (9P DrvFs) 文件锁竞争与 I/O 退化，
# 随后将 libnndesk_mobile_core.a（及 .so）同步回 ../rust/target/<profile>/，确保直接调用 swift test 同样可用。
build_linux_rust_core() {
  local wsl_cargo_target="${NNDESK_WSL_CARGO_TARGET_DIR:-/tmp/nndesk-mobile-wsl-cargo}"
  local cargo_args=(--manifest-path "${RUST_DIR}/Cargo.toml" -p nndesk-mobile-core --lib)
  if [[ "${PROFILE}" == "release" ]]; then
    cargo_args+=(--release)
  fi

  echo "[verify_wsl_swift] 编译 Linux nndesk-mobile-core (${PROFILE}, CARGO_TARGET_DIR=${wsl_cargo_target})..."
  CARGO_TARGET_DIR="${wsl_cargo_target}" cargo build "${cargo_args[@]}"

  local built_dir="${wsl_cargo_target}/${PROFILE}"
  if [[ ! -f "${built_dir}/libnndesk_mobile_core.a" ]]; then
    echo "[verify_wsl_swift] 错误: 未生成 ${built_dir}/libnndesk_mobile_core.a（请确认 Cargo.toml 已启用 staticlib）" >&2
    exit 1
  fi

  local sync_dir="${RUST_DIR}/target/${PROFILE}"
  mkdir -p "${sync_dir}"
  cp -f "${built_dir}/libnndesk_mobile_core.a" "${sync_dir}/libnndesk_mobile_core.a"
  if [[ -f "${built_dir}/libnndesk_mobile_core.so" ]]; then
    cp -f "${built_dir}/libnndesk_mobile_core.so" "${sync_dir}/libnndesk_mobile_core.so"
  fi

  HOST_CARGO_TARGET_DIR="${wsl_cargo_target}"
  echo "[verify_wsl_swift] 已产出并同步静态库: ${sync_dir}/libnndesk_mobile_core.a"
}

# 在 Linux 原生 scratch 目录执行 SwiftPM 全量构建与测试，规避 9P 文件系统下 SQLite build.db 锁失败。
run_swift_suite() {
  local swift_scratch="${NNDESK_SWIFT_SCRATCH_PATH:-/tmp/nndesk-ios-swift-build}"
  local swift_flags=(--package-path "${IOS_DIR}" --scratch-path "${swift_scratch}")
  if [[ "${PROFILE}" == "release" ]]; then
    swift_flags+=(-c release)
  fi

  export NNDESK_SWIFT_HOST_FFI=1
  export NNDESK_RUST_PROFILE="${PROFILE}"
  export CARGO_TARGET_DIR="${HOST_CARGO_TARGET_DIR}"
  export LD_LIBRARY_PATH="${HOST_CARGO_TARGET_DIR}/${PROFILE}:${LD_LIBRARY_PATH:-}"

  echo "[verify_wsl_swift] 执行全目标编译检查 (swift build)..."
  swift build "${swift_flags[@]}"

  if [[ "${BUILD_ONLY}" -eq 1 ]]; then
    echo "[verify_wsl_swift] --build-only 模式编译通过。"
    return 0
  fi

  echo "[verify_wsl_swift] 执行 Swift 6 测试套件 (swift test)..."
  swift test "${swift_flags[@]}" "${SWIFT_TEST_ARGS[@]}"
}

main() {
  parse_args "$@"
  ensure_linux_toolchain
  build_linux_rust_core
  run_swift_suite
}

main "$@"
