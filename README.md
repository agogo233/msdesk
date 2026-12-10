<!-- @author kongweiguang -->
# nnDesk Web

nnDesk 官方零安装浏览器主控端：基于纯 Rust/WASM（零 C 依赖）、Iroh 1.5 Relay QUIC、WebRTC P2P 升级、WebCodecs 硬解与 64 KiB 流式文件传输，打开浏览器即可远控受控电脑。

Official zero-install browser controller for [nnDesk](https://github.com/kongweiguang/nndesk), built with pure Rust/WASM, Iroh 1.5 relay QUIC, WebRTC P2P upgrade, WebCodecs hardware decoding, and 64 KiB streaming file transfer.

## 特性概览

- **Apple HIG 极简工作台（与桌面端视觉同源）**：40px 品牌顶栏收敛 `[主题][账号][设置]`、228px 纯净侧栏（「快速连接」+ 可折叠「我的设备」与原创几何 OS 图标）、顶部设备指挥卡 + `2×2` 快捷工具网格；远程会话提供 `356px` 三分段控制中心（`画质 / 视图 / 工具` + `1~3/←/→` 快捷键 + 固定底栏）与右下角双列磨砂性能 HUD（垂直对齐零重叠）。
- **零安装即开即用**：静态 HTML/JS/CSS + WASM，配合 [nnDesk Server](https://github.com/kongweiguang/nndesk-server) `--web-dir` 同源托管，无需额外跨域配置，内置构建哈希绑定 Service Worker 杜绝发版新旧缓存混配。
- **双通道传输与链路诊断**：支持通过自建服同源 `/relay` 建立加密 Iroh QUIC 会话，并在网络允许时自动升级至低延迟 WebRTC P2P 通道，断链平滑回退；内置 5 步无感链路诊断与 8 分支白话排障规则导出。
- **硬件解码与多窗操控**：内置 WebCodecs H.264 / HEVC（双向可切换）硬件解码、独立系统弹出窗口 / Document PiP 渲染、多屏切换、64 KiB 流式大文件传输（File System Access API 恒定 < 4 MiB 内存）、拼音搜索启动远端应用、全键盘/鼠标侧键/粘贴防竞态输入与剪贴板同步。
- **端到端安全**：浏览器本地生成 Ed25519 主控身份密钥，支持账号同步白名单自动免密与临时 6 位协助口令，登出时主动解绑白名单并轮换本地密钥。

## 快速部署（配合 nnDesk Server）

1. 从 [GitHub Releases](https://github.com/kongweiguang/nndesk-web/releases) 下载对应版本的 `nndesk-web-vX.Y.Z-dist.tar.gz`（Linux/macOS）或 `nndesk-web-vX.Y.Z-dist.zip`（Windows），并按 `SHA256SUMS.txt` 校验完整性。
2. 解压后将目录路径传给 `nndesk-server`：

```bash
tar -xzf nndesk-web-v0.1.12-dist.tar.gz
nndesk-server --web-dir ./nndesk-web-v0.1.12
```

3. 浏览器访问自建服地址的 `/web/`（或服务端根路径跳转）即可使用。

## 本地开发与构建

前置要求：
- 同级目录检出配套核心仓库 `../nndesk`（提供 `nndesk-domain` 与 `nndesk-protocol` 共享协议 crate）
- Rust `1.98.1`（见 `rust-toolchain.toml`，含 `wasm32-unknown-unknown` 目标）
- `wasm-bindgen-cli` `0.2.130`（与 `Cargo.toml` 锁定版本严格一致）
- Node.js 20+（用于运行前端单元测试）

```bash
# Linux / macOS
./build.sh

# Windows PowerShell
.\build.ps1
```

构建产物输出至 `dist/`，并自动计算内容哈希写入 `dist/sw.js` 与 `dist/transport.js` 防止浏览器缓存错配。

## 本地验证

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -- -D warnings
cargo test --locked
node --test tests/web_media_and_stream_test.mjs
python3 scripts/test-generate-release-notes.py
```

## 配套项目

- 桌面主控 / 被控端：[kongweiguang/nndesk](https://github.com/kongweiguang/nndesk)
- 自建服务端与中继：[kongweiguang/nndesk-server](https://github.com/kongweiguang/nndesk-server)
- 原生移动端（Android / iOS）：[kongweiguang/nndesk-mobile](https://github.com/kongweiguang/nndesk-mobile)

## 开源协议

本项目采用 `GPL-3.0-or-later` 协议，详见 [LICENSE](LICENSE)。
