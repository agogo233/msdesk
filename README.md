<!-- @author kongweiguang -->

<div align="center">
  <img src="web/assets/nndesk-logo.svg" width="76" height="76" alt="nnDesk Web logo" />
  <h1>nnDesk Web</h1>
  <p><strong>Official Zero-Install Browser Remote Desktop Client for <a href="https://github.com/kongweiguang/nndesk">nnDesk</a></strong></p>
  <p>Pure Rust/WASM (zero C deps) · Iroh 1.5 Relay QUIC + WebRTC P2P upgrade · WebCodecs hardware decode · 64 KiB streaming files</p>
  <p><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a></p>
  <p>
    <a href="#screenshots">Screenshots</a> ·
    <a href="#key-highlights">Key Highlights</a> ·
    <a href="#quick-start">Quick Start</a> ·
    <a href="#browser-support">Browser Support</a> ·
    <a href="#ecosystem">Ecosystem</a> ·
    <a href="#license">License</a>
  </p>
</div>

![nnDesk Web remote desktop session window: multi-display topbar, 356px Apple HIG 3-tab Control Center, and right-aligned dual-column frosted performance HUD](docs/assets/readme/session-control-center.png)

**nnDesk Web** is the official zero-install browser controller for the open-source remote desktop application [**nnDesk**](https://github.com/kongweiguang/nndesk). Powered by a **pure Rust/WASM** core (zero C/clang toolchain required), it connects over **Iroh 1.5 Relay QUIC** with end-to-end TLS 1.3 encryption, automatically upgrades to direct **WebRTC P2P** when the network allows, and renders remote desktops via **WebCodecs hardware decoding**.

Deploy the static bundle directly on [**nnDesk Server**](https://github.com/kongweiguang/nndesk-server) with `--web-dir` for single-domain, same-origin hosting (`/web/` + `/relay` + `/api/v1/*`) — zero CORS setup, zero client installation.

<sub>Captured from nnDesk Web running in Chromium (Light / Dark themes, demo &amp; loopback display data).</sub>

## Screenshots

![nnDesk Web light console: minimal topbar with Theme, Account & Settings, sidebar with My Devices & collapsible More group, Apple HIG Device Command Card, host management (favorite/rename/WoL/delete), and 2x2 quick tools](docs/assets/readme/console-light.png)

<details>
<summary>View more screenshots (Dark Console / Quick Connect)</summary>

<br />

![nnDesk Web dark console](docs/assets/readme/console-dark.png)

![nnDesk Web Quick Connect: automatic share-ticket & PIN parsing, persistent Ed25519 browser node, and WebCodecs/WebRTC/File System Access capability overview](docs/assets/readme/quick-assist.png)

</details>

## Key Highlights

- **Apple HIG Workbench Aligned with nnDesk Desktop**: 40px brand topbar with `[Theme][Account][Settings]` toggle-back, clean 228px sidebar (`Quick Connect`, collapsible `My Devices` with original geometric OS badges, and a collapsible read-only `More` group for local browser &amp; mobile/web controller info), Device Command Card + `2×2` quick tools grid with **server-first host management** (rename, favorite, WoL config, delete) and **narrow-viewport responsiveness**, `356px` 3-tab segmented Control Center (`Quality / View / Tools` with `1–3` / `←` / `→` shortcuts and pinned footer), and bottom-right dual-column frosted HUD aligned with zero overlap.
- **Zero-Install Static Bundle &amp; Atomic Cache Hygiene**: Pure static HTML / ES Modules / CSS + WASM hosted directly by `nndesk-server --web-dir`. Content-hash build IDs atomically bind the Service Worker (`sw.js`) and WASM binary (`?v=<BUILD_ID>`) so upgrades never mix stale JS glue with new WASM.
- **Scheme B Hybrid Transport, QUIC `video_epoch` Filtering &amp; Link Diagnostics**: Connects immediately through encrypted Iroh 1.5 QUIC over same-origin `/relay`, filters Plane 2 `NNDeskEpoch1` route-epoch prefixes (double-checked before and after payload read) to drop stale tail frames on path switches, races background **WebRTC P2P** upgrade for zero-relay direct media/input/bulk transport, and falls back seamlessly on disconnect. Includes a 5-step non-disruptive link probe and 8-branch plain-language diagnosis with one-click Clash/Surge rule export.
- **WebCodecs Hardware Decode, 1:1 Native Pixels &amp; 64 KiB Streaming Files**: Supports reversible **HEVC / H.264** WebCodecs hardware decoding with persisted **Text Clarity** mode (`≤1440p / H.264 / 30 fps`), freeze-proof `lastAcceptedSeq` + single-slot stream-restart rewind state machine, actual rendered FPS HUD sampling, **1:1 native pixel view** with drag-pan tools, macOS smooth high-resolution wheel accumulation with 4-tier speed (`25% / 50% / 75% / 100%`), `48 kHz` Opus WebAudio playback (`media_audio.js`), modern single-owner lossless cursor sync (`CursorPresentationChanged` / `CursorState`), 1:1 detached system popup windows (origin+source verified, bypassing background-tab rAF throttling) &amp; Document Picture-in-Picture, multi-display switching, pinyin-searchable remote app launcher (`AppsCatalogV2`), and constant-memory (`< 4 MiB`) **64 KiB** streaming uploads/downloads (`AcceptWithPath` compatible with incremental `BLAKE3` verification).
- **End-to-End Security, Explicit Same-Account Takeover &amp; Zero Stuck Keys**: Enforces strict CSP meta + DOM-only rendering (zero `innerHTML` HTML injection) and `postMessage` origin+source checks across popup windows. Generates a local Ed25519 controller identity (`EndpointId`), supports same-account passwordless trust (`role = "controller"`), **explicit same-account takeover confirmation modal** with evicted-session banner (no auto-reconnect ping-pong), 6-digit unattended/temporary PIN negotiation, registration-policy awareness with `429` cooldown countdowns, **Web Locks** serialized cross-tab session ownership with 30s polling recovery, and automatic trust revocation + key rotation on sign-out. Isolates local popovers/drawers from remote key capture and symmetrically releases all modifiers and mouse buttons on blur/display switch.

## Quick Start

### Option 1: Deploy Prebuilt Static Bundle with nnDesk Server

1. Download `nndesk-web-vX.Y.Z-dist.tar.gz` (Linux/macOS) or `nndesk-web-vX.Y.Z-dist.zip` (Windows) from [**GitHub Releases**](https://github.com/kongweiguang/nndesk-web/releases) and verify integrity against `SHA256SUMS.txt`.
2. Extract and pass the directory to [**nnDesk Server**](https://github.com/kongweiguang/nndesk-server):

```bash
tar -xzf nndesk-web-v0.1.33-dist.tar.gz
nndesk-server --web-dir ./nndesk-web-v0.1.33
```

3. Open `https://<your-server>/web/` in any modern Chromium/WebCodecs-capable browser (or `http://localhost:21116/web/` locally).

### Option 2: Build from Source

#### Prerequisites

- Clone sibling core repository `../nndesk` (provides shared `nndesk-domain` and `nndesk-protocol` crates)
- Rust toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`, with `wasm32-unknown-unknown` target)
- `wasm-bindgen-cli` `0.2.130` (strictly matching `Cargo.toml`)
- Node.js 20+ (for frontend unit tests)

```bash
# Linux / macOS
./build.sh

# Windows PowerShell
.\build.ps1
```

Build artifacts are output to `dist/` with content-hash cache IDs automatically injected into `dist/sw.js` and `dist/transport.js`.

#### Local Verification

```bash
cargo fmt -p nndesk-web -- --check
cargo --locked clippy --all-targets -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo --locked clippy --target wasm32-unknown-unknown -- -D warnings
cargo --locked test
node --test tests/*.mjs
python3 -B scripts/test-generate-release-notes.py
```

## Browser Support

| Browser | Video Decode | Direct P2P | Large File Direct Disk Write |
| --- | --- | --- | --- |
| **Chrome / Edge (Desktop, 116+)** | WebCodecs H.264 + HEVC (hardware) | WebRTC P2P + Relay fallback | File System Access API (`< 4 MiB` RAM) + Document PiP |
| **Safari / Firefox (Modern)** | WebCodecs H.264 / HEVC (where supported) | WebRTC P2P + Relay fallback | 64 KiB streaming Blob fallback |
| **Mobile Browsers (iOS / Android)** | WebCodecs (HTTPS secure context) | WebRTC P2P + Relay fallback | Built-in compact touch bar, IME sentinel &amp; inertia scroll |

## Ecosystem

| Repository | Description |
| --- | --- |
| [**kongweiguang/nndesk**](https://github.com/kongweiguang/nndesk) | Desktop client (controller + host) and headless service `nndesk-host` (Windows / macOS / Linux) |
| [**kongweiguang/nndesk-web**](https://github.com/kongweiguang/nndesk-web) | Official zero-install browser controller (pure Rust/WASM + WebRTC P2P + WebCodecs hardware decode) |
| [**kongweiguang/nndesk-mobile**](https://github.com/kongweiguang/nndesk-mobile) | Official native mobile controller client for Android (Jetpack Compose) &amp; iOS / iPadOS (SwiftUI) |
| [**kongweiguang/nndesk-server**](https://github.com/kongweiguang/nndesk-server) | Single-binary self-hosted server with SQLite account/device sync, embedded Iroh 1.5 relay, UDP QAD &amp; `/web` hosting |

## License

nnDesk Web is licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE), [nnDesk](https://github.com/kongweiguang/nndesk), [nnDesk Mobile](https://github.com/kongweiguang/nndesk-mobile), and [nnDesk Server](https://github.com/kongweiguang/nndesk-server).
