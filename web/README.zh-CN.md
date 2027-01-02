<!-- @author kongweiguang -->

<div align="center">
  <img src="web/assets/nndesk-logo.svg" width="76" height="76" alt="nnDesk Web 图标" />
  <h1>nnDesk Web</h1>
  <p><strong><a href="https://github.com/kongweiguang/nndesk">nnDesk</a> 官方零安装浏览器远程桌面主控端</strong></p>
  <p>纯 Rust/WASM（零 C 依赖）· Iroh 1.5 中继 QUIC + WebRTC P2P 升级 · WebCodecs 硬解 · 64 KiB 流式大文件传输</p>
  <p><a href="README.md">English</a> · <strong>简体中文</strong></p>
  <p>
    <a href="#界面一览">界面一览</a> ·
    <a href="#核心亮点">核心亮点</a> ·
    <a href="#快速开始">快速开始</a> ·
    <a href="#浏览器支持">浏览器支持</a> ·
    <a href="#nndesk-产品生态">产品生态</a> ·
    <a href="#开源协议">开源协议</a>
  </p>
</div>

![nnDesk Web 远程桌面会话窗口：多屏超薄顶栏、356px Apple HIG 三分段控制中心与右下角双列磨砂性能浮窗](docs/assets/readme/session-control-center.png)

**nnDesk Web** 是开源远程桌面软件 [**nnDesk**](https://github.com/kongweiguang/nndesk) 的官方零安装浏览器主控端。基于**纯 Rust/WASM** 核心构建（无需 C/clang 工具链），通过 **Iroh 1.5 Relay QUIC** 建立端到端 TLS 1.3 加密通道，在网络允许时自动无感升级至 **WebRTC P2P** 直连，并借助浏览器原生 **WebCodecs 硬件解码**呈现低延迟高清桌面。

将静态构建产物直接交给 [**nnDesk Server**](https://github.com/kongweiguang/nndesk-server) 的 `--web-dir` 挂载，即可在同一域名下同源提供 `/web/`、`/relay` 与 `/api/v1/*`，无需跨域配置、打开浏览器即用。

<sub>Chromium 实窗截图（浅色 / 深色双主题，演示与本机回环数据）。</sub>

## 界面一览

![nnDesk Web 浅色主控制台：顶栏主题/账号/设置入口、侧栏「我的设备」与只读「更多」分组、Apple HIG 设备指挥卡、设备管理（收藏/重命名/WoL/删除）与 2×2 快捷工具网格](docs/assets/readme/console-light.png)

<details>
<summary>查看更多界面截图（深色控制台 / 快速连接）</summary>

<br />

![nnDesk Web 深色主控制台](docs/assets/readme/console-dark.png)

![nnDesk Web 快速连接页：分享口令与 6 位 PIN 自动拆填、持久化 Ed25519 浏览器节点与解码/传输能力一览](docs/assets/readme/quick-assist.png)

</details>

## 核心亮点

- **Apple HIG 极简工作台（与桌面端 1:1 视觉同源）**：40px 品牌顶栏收敛 `[主题][账号][设置]`（再点返回原视图），228px 纯净侧栏聚焦「快速连接」、可折叠「我的设备」（配原创几何 OS 图标）与只读「更多」主控节点分组（本机浏览器 + 移动端/网页端信息页）；设备页采用顶部设备指挥卡 + `2×2` 快捷工具网格，补齐**服务端优先主机管理闭环**（重命名、收藏、WoL 配置与删除）与**窄屏自适应**；会话窗配备 `356px` 三分段控制中心（`画质 / 视图 / 工具` + `1~3/←/→` 快捷键 + 固定底栏）与右下角双列磨砂性能 HUD（垂直对齐零重叠）。
- **零安装静态部署与原子缓存更新**：纯静态 HTML / ES 模块 / CSS + WASM，配合 `nndesk-server --web-dir` 开箱同源托管；构建脚本自动计算内容哈希注入 `sw.js` 与 `transport.js`（`?v=<BUILD_ID>`），彻底杜绝发版新旧缓存混配。
- **Scheme B 双通道传输、QUIC `video_epoch` 过滤与无感链路诊断**：先经同源 `/relay` 建立加密 Iroh QUIC 会话，Plane 2 在读帧头/载荷前后双检 `NNDeskEpoch1` 路由代次前导并即时丢弃慢旧流尾帧；后台并发竞速 **WebRTC P2P** 零中继直连并在断链时无缝热回退；内置 5 步无感链路诊断与 8 分支白话排障，一键复制 Clash / Surge 分流规则。
- **WebCodecs 硬解、原始像素 1:1 与 64 KiB 流式大文件**：支持 **HEVC / H.264** 双向自由切换与可持久化**清晰文字模式**（`≤1440p / H.264 / 30 fps`）、防卡死 `lastAcceptedSeq` 与单槽流重启回绕状态机、基于真实呈现时刻的 **HUD 帧率统计**、**原始像素 1:1** 拖动平移视图、macOS 平滑高分辨率滚轮累积与 4 档速度（`25% / 50% / 75% / 100%`）、独立的 `48 kHz` Opus 音频引擎（`media_audio.js`）、现代单一光标所有权无损同步（`CursorPresentationChanged` / `CursorState`）、1:1 独立系统弹窗（校验 `origin + source`，绕过后台标签 rAF 冻结）与 Document 画中画、多屏切换、拼音搜索启动远端应用（`AppsCatalogV2`），以及恒定 `< 4 MiB` 内存的 **64 KiB** 流式上传/下载（兼容 `AcceptWithPath` 与增量 `BLAKE3` 完整性校验）。
- **端到端安全、同账号显式接管与零卡键防护**：HTML 启用严格 CSP 元标签、全量 DOM 安全渲染（零 `innerHTML` 拼接）与弹窗 `postMessage` 来源+源窗口双校验；浏览器本地持久化 Ed25519 身份密钥（`EndpointId`），支持同账号免密信任（`role = "controller"`）、**同账号显式接管二次确认弹窗与被接管断连横幅**（禁自动重连防互踢）、6 位无人值守/临时协助口令智能协商，以及服务端注册策略感知与 `429` 冷却倒计时；通过 **Web Locks** 串行保护跨标签页会话所有权与 30s 轮询恢复，登出主动解绑白名单并轮换本地密钥；弹层/抽屉打开自动阻断键盘透传并释放修饰键，跨屏/失焦绝不卡键卡拖拽。

## 快速开始

### 方式一：配合 nnDesk Server 一键部署预编译包

1. 前往 [**GitHub Releases**](https://github.com/kongweiguang/nndesk-web/releases) 下载对应版本的 `nndesk-web-vX.Y.Z-dist.tar.gz`（Linux/macOS）或 `nndesk-web-vX.Y.Z-dist.zip`（Windows），并按 `SHA256SUMS.txt` 校验完整性。
2. 解压后将目录路径传给 [**nnDesk Server**](https://github.com/kongweiguang/nndesk-server)：

```bash
tar -xzf nndesk-web-v0.1.33-dist.tar.gz
nndesk-server --web-dir ./nndesk-web-v0.1.33
```

3. 浏览器访问自建服地址 `https://<your-server>/web/`（本机调试访问 `http://localhost:18080/web/`）即可使用。

### 方式二：从源码本地构建

#### 前置要求

- 同级目录检出配套核心仓库 `../nndesk`（提供 `nndesk-domain` 与 `nndesk-protocol` 共享协议 crate）
- 安装 [rust-toolchain.toml](rust-toolchain.toml) 锁定的 Rust 工具链（`1.100.0`，含 `wasm32-unknown-unknown` 目标）
- `wasm-bindgen-cli` `0.2.130`（与 `Cargo.toml` 锁定版本严格一致）
- Node.js 20+（用于运行前端单元测试）

```bash
# Linux / macOS
./build.sh

# Windows PowerShell
.\build.ps1
```

构建产物输出至 `dist/`，并自动计算内容哈希写入 `dist/sw.js` 与 `dist/transport.js`。

#### 本地验证

```bash
cargo fmt -p nndesk-web -- --check
cargo --locked clippy --all-targets -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo --locked clippy --target wasm32-unknown-unknown -- -D warnings
cargo --locked test
node --test tests/*.mjs
python3 -B scripts/test-generate-release-notes.py
```

## 浏览器支持

| 浏览器 | 视频硬解 | P2P 直连 | 大文件直写磁盘 |
| --- | --- | --- | --- |
| **Chrome / Edge（桌面端 116+）** | WebCodecs H.264 + HEVC 硬件解码 | WebRTC P2P + 加密中继兜底 | 支持 File System Access API（`< 4 MiB` 内存）与 Document PiP |
| **Safari / Firefox（现代版）** | WebCodecs H.264 / HEVC（随浏览器支持） | WebRTC P2P + 加密中继兜底 | 64 KiB 分块流式 Blob 回退 |
| **手机浏览器（iOS / Android）** | WebCodecs（需 HTTPS 安全上下文） | WebRTC P2P + 加密中继兜底 | 内置紧凑触控快捷栏、软键盘哨兵与惯性滚屏 |

## nnDesk 产品生态

| 仓库 | 定位 |
| --- | --- |
| [**kongweiguang/nndesk**](https://github.com/kongweiguang/nndesk) | 桌面客户端（主控 + 被控）与无头被控服务 `nndesk-host`（Windows / macOS / Linux） |
| [**kongweiguang/nndesk-web**](https://github.com/kongweiguang/nndesk-web) | 官方零安装浏览器纯主控端（纯 Rust/WASM + WebRTC P2P + WebCodecs 硬解） |
| [**kongweiguang/nndesk-mobile**](https://github.com/kongweiguang/nndesk-mobile) | 官方原生移动端纯主控客户端（Android Jetpack Compose / iOS &amp; iPadOS SwiftUI） |
| [**kongweiguang/nndesk-server**](https://github.com/kongweiguang/nndesk-server) | 单二进制自建服务端（SQLite 账号/多端设备簿、内置 Iroh 1.5 加密中继、UDP QAD 与 `/web` 静态托管） |

## 开源协议

nnDesk Web 使用 **GPL-3.0-or-later** 协议开源。详见 [LICENSE](LICENSE)、桌面端 [nnDesk](https://github.com/kongweiguang/nndesk)、移动端 [nnDesk Mobile](https://github.com/kongweiguang/nndesk-mobile) 与自建服务端 [nnDesk Server](https://github.com/kongweiguang/nndesk-server)。
