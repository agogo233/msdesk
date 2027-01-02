//! nnDesk 零安装浏览器主控端 WASM 核心（`nndesk-web`）。
//!
//! 本 crate 通过相对路径仅依赖 `nndesk-domain` 与 `nndesk-protocol`（零 `nndesk-application` 依赖），
//! 在 `wasm32-unknown-unknown` 上使用纯 Rust RFC 9001 QUIC `CryptoProvider` 驱动 `iroh` 1.x 中继会话，
//! 并在宿主平台上提供全量纯 Rust 协议/加解密/分片单元测试能力。
//!
//! @author kongweiguang

pub mod codec;
pub mod control_projection;
pub mod keymap_hid;
pub mod path_sanitize;
pub mod quic_crypto;
pub mod session_auth;
pub mod ticket;
pub mod video_epoch_gate;

#[cfg(target_arch = "wasm32")]
pub mod session;
#[cfg(target_arch = "wasm32")]
mod session_dial;
#[cfg(target_arch = "wasm32")]
mod session_handshake;
#[cfg(target_arch = "wasm32")]
pub mod wasm_bulk_exports;
#[cfg(target_arch = "wasm32")]
pub mod wasm_exports;
