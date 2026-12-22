#!/usr/bin/env bash
# @author kongweiguang
#
# 第二阶段 macssh 一键闭环验证脚本：
# - 若在 Windows/WSL2/Linux 设置了 MACSSH_HOST（或传入 --host <ssh-target>），自动将最小必需代码树同步至远程 Mac 并远程执行；
# - 若已在 macOS 本机（或远程会话内）执行，依次运行 build_xcframework_macos.sh 生成 XCFramework，
#   随后调用 xtool build 并在需要时启动 xtool dev --simulator（或真机 xtool dev）。

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
MOBILE_ROOT="$(cd "${IOS_DIR}/.." && pwd)"
WORKSPACE_CODE_DIR="$(cd "${MOBILE_ROOT}/.." && pwd)"

SSH_HOST="${MACSSH_HOST:-}"
REMOTE_DIR="${MACSSH_REMOTE_DIR:-~/nndesk-ios-verify}"
MODE="${NNDESK_XTOOL_MODE:-simulator}"
PROFILE="${NNDESK_CARGO_PROFILE:-release}"
EXTRA_XTOOL_ARGS=()

# 解析命令行参数，支持本地 macOS 直跑与跨机 SSH 同步编排双模式。
parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --host)
        SSH_HOST="$2"
        shift 2
        ;;
      --remote-dir)
        REMOTE_DIR="$2"
        shift 2
        ;;
      --build-only)
        MODE="build"
        shift
        ;;
      --simulator)
        MODE="simulator"
        shift
        ;;
      --device)
        MODE="device"
        shift
        ;;
      --debug)
        PROFILE="debug"
        shift
        ;;
      --release)
        PROFILE="release"
        shift
        ;;
      -h|--help)
        cat <<'EOF'
用法: ./ios/scripts/macssh_verify.sh [选项] [-- extra-xtool-args...]

选项:
  --host <ssh-host>      通过 SSH 同步代码至远程 Mac 并执行（也可设环境变量 MACSSH_HOST）
  --remote-dir <path>    远程 Mac 工作目录（默认: ~/nndesk-ios-verify）
  --build-only           执行 XCFramework 打包 + xtool build（不启动模拟器/真机安装）
  --simulator            执行 XCFramework 打包 + xtool dev --simulator（默认）
  --device               执行 XCFramework 打包 + xtool dev（安装并调试已连接真机）
  --debug / --release    控制底层 Rust XCFramework 编译模式（默认: release）
EOF
        exit 0
        ;;
      --)
        shift
        EXTRA_XTOOL_ARGS+=("$@")
        break
        ;;
      *)
        EXTRA_XTOOL_ARGS+=("$1")
        shift
        ;;
    esac
  done
}

# 从非 macOS 环境通过 rsync + ssh 将共享核心库与移动端工程增量同步至远程 Mac 并触发远端验证。
sync_and_run_over_ssh() {
  if [[ -z "${SSH_HOST}" ]]; then
    echo "[macssh_verify] 当前系统不是 macOS，请指定 --host <macssh> 或设置环境变量 MACSSH_HOST。" >&2
    exit 1
  fi

  for tool in ssh rsync; do
    if ! command -v "${tool}" >/dev/null 2>&1; then
      echo "[macssh_verify] 缺少远程同步工具: ${tool}" >&2
      exit 1
    fi
  done

  echo "[macssh_verify] 同步代码至 ${SSH_HOST}:${REMOTE_DIR}/code ..."
  ssh "${SSH_HOST}" "mkdir -p ${REMOTE_DIR}/code/nndesk ${REMOTE_DIR}/code/nndesk-mobile"

  rsync -az --delete \
    --exclude 'target/' \
    --exclude '.git/' \
    "${WORKSPACE_CODE_DIR}/nndesk/" "${SSH_HOST}:${REMOTE_DIR}/code/nndesk/"

  rsync -az --delete \
    --exclude 'target/' \
    --exclude '.git/' \
    --exclude 'android/.gradle/' \
    --exclude 'android/build/' \
    --exclude 'android/app/build/' \
    --exclude 'ios/.build/' \
    --exclude 'ios/.swiftpm/' \
    --exclude 'ios/xtool/' \
    --exclude 'ios/Frameworks/*.xcframework/' \
    "${MOBILE_ROOT}/" "${SSH_HOST}:${REMOTE_DIR}/code/nndesk-mobile/"

  local remote_mode_flag="--simulator"
  if [[ "${MODE}" == "build" ]]; then
    remote_mode_flag="--build-only"
  elif [[ "${MODE}" == "device" ]]; then
    remote_mode_flag="--device"
  fi

  echo "[macssh_verify] 在远程 Mac (${SSH_HOST}) 执行 XCFramework 构建与 xtool 验证..."
  ssh "${SSH_HOST}" "bash -lc 'cd ${REMOTE_DIR}/code/nndesk-mobile && NNDESK_CARGO_PROFILE=${PROFILE} bash ./ios/scripts/macssh_verify.sh ${remote_mode_flag}'"
}

# 在 macOS 本机依次完成 XCFramework 构建、xtool 配置校验与 App 打包/模拟器运行。
run_on_macos() {
  export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

  if ! command -v xtool >/dev/null 2>&1; then
    echo "[macssh_verify] 错误: macOS 未检测到 xtool CLI，请先安装 https://xtool.sh" >&2
    exit 1
  fi

  echo "[macssh_verify] 1/2 构建 NnDeskMobileCoreFFI.xcframework (${PROFILE})..."
  NNDESK_CARGO_PROFILE="${PROFILE}" bash "${SCRIPT_DIR}/build_xcframework_macos.sh" "--${PROFILE}"

  cd "${IOS_DIR}"
  unset NNDESK_SWIFT_HOST_FFI

  echo "[macssh_verify] 2/2 执行 xtool (${MODE})..."
  xtool --version || true

  case "${MODE}" in
    build)
      xtool dev build -c "${PROFILE}" ${EXTRA_XTOOL_ARGS[@]+"${EXTRA_XTOOL_ARGS[@]}"}
      ;;
    simulator)
      if xtool dev --help 2>&1 | grep -q -- "--simulator"; then
        xtool dev --simulator ${EXTRA_XTOOL_ARGS[@]+"${EXTRA_XTOOL_ARGS[@]}"}
      else
        local sim_arch
        sim_arch="$(uname -m)"
        if [[ "${sim_arch}" != "arm64" && "${sim_arch}" != "x86_64" ]]; then
          sim_arch="arm64"
        fi
        echo "[macssh_verify] 使用 xtool dev build 编译模拟器包 (${sim_arch}-apple-ios-simulator)..."
        xtool dev build -c "${PROFILE}" --triple "${sim_arch}-apple-ios-simulator" ${EXTRA_XTOOL_ARGS[@]+"${EXTRA_XTOOL_ARGS[@]}"}
        local sim_app
        sim_app="$(find "${IOS_DIR}/xtool" -maxdepth 3 -name 'NnDeskApp.app' -print -quit 2>/dev/null || true)"
        if [[ -n "${sim_app}" ]] && xcrun simctl list devices booted | grep -q "(Booted)"; then
          echo "[macssh_verify] 检测到已启动 iOS Simulator，自动安装并拉起 com.nndesk.mobile..."
          xcrun simctl install booted "${sim_app}"
          xcrun simctl launch booted com.nndesk.mobile
        fi
      fi
      ;;
    device)
      xtool dev run -c "${PROFILE}" ${EXTRA_XTOOL_ARGS[@]+"${EXTRA_XTOOL_ARGS[@]}"}
      ;;
    *)
      echo "[macssh_verify] 未知运行模式: ${MODE}" >&2
      exit 2
      ;;
  esac
}

main() {
  parse_args "$@"
  if [[ "$(uname -s)" == "Darwin" && -z "${SSH_HOST}" ]]; then
    run_on_macos
  else
    sync_and_run_over_ssh
  fi
}

main "$@"
