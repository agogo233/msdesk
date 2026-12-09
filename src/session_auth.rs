//! `nndesk/1` 浏览器主控端握手鉴权配置、能力矩阵与挑战响应纯逻辑（主机端可单测）。
//!
//! 设计原因：把握手消息构造、凭据选择（临时 6 位 PIN / 无人值守密码 / 同账号免密 `TrustedPeerKey`）
//! 与 `ControlMessage` 容错流解码逻辑独立为纯 Rust 模块，使宿主 `cargo test` 能在不依赖 wasm32
//! 浏览器的前提下完整验证鉴权证明、流协商与未知扩展变体跳过逻辑。
//!
//! @author kongweiguang

use nndesk_domain::{
    AccessMode, ChromaSubsampling, ColorDepth, CursorMode, DeviceOs, QualityPreset, StreamProfile,
    VideoCodecKind,
};
use nndesk_protocol::{
    AuthMethod, AuthProof, CodecCapabilities, ControlMessage, FEAT_APPS_CATALOG_V2,
    FEAT_DIAG_PROBE, FEAT_MOBILE_VIEWPORT_FIT, FEAT_REMOTE_FILE_OFFER, FEAT_WEBRTC_SIGNAL,
    HandshakeHello, PROTOCOL_VERSION, PeerCapabilitiesExtInfo, compute_auth_proof_digest,
};
use serde::{Deserialize, Serialize};

use crate::keymap_hid::parse_device_os;

/// Plane 0 控制流首字节路由标签（与 `nndesk-transport` `STREAM_TAG_CONTROL` 严格一致）。
pub const STREAM_TAG_CONTROL: u8 = 0x00;

/// 同账号受信任节点直连鉴权时线缆约定的固定凭据字节（与 `DefaultHostAuthVerifier` 一致）。
pub const TRUSTED_PEER_CREDENTIAL: &[u8] = b"trusted-peer";

/// 浏览器端发起连接时的配置参数（支持协助票据/PIN、无人值守密码与同账号免密直连）。
#[derive(Clone, Debug, Deserialize)]
pub struct WebConnectConfig {
    pub endpoint_id: String,
    #[serde(default)]
    pub relay_urls: Vec<String>,
    #[serde(default)]
    pub secret_key_hex: String,
    #[serde(default = "default_client_name")]
    pub client_name: String,
    #[serde(default)]
    pub client_os: String,
    /// 鉴权方式：`"pin"` / `"unattended"` / `"trusted"`（缺省时：无凭据自动走 `trusted`，6 位纯数字优先 `pin`）。
    #[serde(default)]
    pub auth_method: String,
    #[serde(default)]
    pub credential: String,
    #[serde(default)]
    pub view_only: bool,
    #[serde(default = "default_true")]
    pub supports_hevc: bool,
    #[serde(default = "default_true")]
    pub audio_enabled: bool,
    #[serde(default = "default_max_fps")]
    pub target_fps: u16,
    #[serde(default = "default_max_bitrate_kbps")]
    pub max_bitrate_kbps: u32,
}

/// 握手与流协商完成后返回给前端 UI 的结构化会话引导摘要。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionBootstrapSummary {
    pub local_endpoint_id: String,
    pub remote_endpoint_id: String,
    pub granted_mode: AccessMode,
    pub remote_os: Option<DeviceOs>,
    pub remote_host_name: Option<String>,
    pub remote_capabilities: Option<nndesk_protocol::HostPlatformCapabilities>,
    pub peer_ext: Option<PeerCapabilitiesExtInfo>,
    pub displays: Vec<nndesk_protocol::DisplayDescriptor>,
    pub negotiated: nndesk_protocol::StreamNegotiation,
}

fn default_client_name() -> String {
    "nnDesk Web".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_max_fps() -> u16 {
    60
}

fn default_max_bitrate_kbps() -> u32 {
    20_000
}

impl WebConnectConfig {
    /// 解析目标鉴权方式与实际参与 BLAKE3 挑战摘要的凭据字节。
    ///
    /// 约束：当选择同账号免密直连（`TrustedPeerKey`）时，凭据固定为 `b"trusted-peer"`，
    /// 真正身份由 QUIC TLS 1.3 Ed25519 Raw Public Key 在传输层密码学绑定。
    pub fn resolve_auth(&self) -> (AuthMethod, Vec<u8>) {
        let trimmed_cred = self.credential.trim();
        let method = match self.auth_method.trim().to_ascii_lowercase().as_str() {
            "trusted" | "trusted_peer" | "trusted_peer_key" | "account" => {
                AuthMethod::TrustedPeerKey
            }
            "unattended" | "password" | "unattended_password" => AuthMethod::UnattendedPassword,
            "pin" | "temporary_pin" => AuthMethod::TemporaryPin,
            _ => {
                if trimmed_cred.is_empty() {
                    AuthMethod::TrustedPeerKey
                } else if trimmed_cred.len() == 6
                    && trimmed_cred.bytes().all(|b| b.is_ascii_digit())
                {
                    AuthMethod::TemporaryPin
                } else {
                    AuthMethod::UnattendedPassword
                }
            }
        };
        let cred_bytes = match method {
            AuthMethod::TrustedPeerKey => TRUSTED_PEER_CREDENTIAL.to_vec(),
            AuthMethod::TemporaryPin | AuthMethod::UnattendedPassword => {
                trimmed_cred.as_bytes().to_vec()
            }
        };
        (method, cred_bytes)
    }

    /// 构造标准 `nndesk/1` Plane 0 握手首包 `ControlMessage::Hello`。
    pub fn build_hello(&self) -> ControlMessage {
        let supported_codecs = if self.supports_hevc {
            vec![VideoCodecKind::Hevc, VideoCodecKind::H264]
        } else {
            vec![VideoCodecKind::H264]
        };
        let capabilities = CodecCapabilities {
            supported_codecs,
            supports_yuv444: false,
            supports_hdr10: false,
            yuv444_hdr_mutually_exclusive: true,
            max_width: 3840,
            max_height: 2160,
            max_fps: self.target_fps.clamp(15, 144),
            supports_virtual_display: true,
            supports_opus_audio: self.audio_enabled,
            supports_true_opus: self.audio_enabled,
            prefers_constrained_baseline: false,
            audio_output_devices: Vec::new(),
            audio_input_devices: Vec::new(),
        };
        ControlMessage::Hello(HandshakeHello {
            protocol_version: PROTOCOL_VERSION,
            client_name: self.client_name.trim().to_owned(),
            os: parse_device_os(&self.client_os),
            capabilities,
            requested_mode: if self.view_only {
                AccessMode::ViewOnly
            } else {
                AccessMode::FullControl
            },
        })
    }

    /// 根据服务端挑战 `nonce` 与被控端允许的鉴权列表构造 `ControlMessage::AuthResponse`。
    ///
    /// 约束：若用户未显式指定且默认推断的方式未被对端允许，自动在可匹配集合中兜底匹配（如
    /// 6 位无人值守密码场景下对端仅开放 `UnattendedPassword`）。
    pub fn build_auth_response(
        &self,
        server_nonce: &[u8; 32],
        allowed_methods: &[AuthMethod],
        client_nonce: [u8; 16],
    ) -> Result<ControlMessage, String> {
        let (preferred_method, preferred_cred) = self.resolve_auth();
        let (method, cred) = if allowed_methods.contains(&preferred_method) {
            (preferred_method, preferred_cred)
        } else if self.auth_method.trim().is_empty()
            && preferred_method == AuthMethod::TemporaryPin
            && allowed_methods.contains(&AuthMethod::UnattendedPassword)
        {
            (
                AuthMethod::UnattendedPassword,
                self.credential.trim().as_bytes().to_vec(),
            )
        } else {
            return Err(format!("被控端未启用所选鉴权方式：{preferred_method:?}"));
        };

        let proof_bytes = compute_auth_proof_digest(server_nonce, &client_nonce, &cred);
        Ok(ControlMessage::AuthResponse(AuthProof {
            method,
            proof_bytes,
            client_nonce,
        }))
    }

    /// 构造初始流画质配置 `ControlMessage::UpdateProfile`。
    pub fn build_initial_profile(&self) -> ControlMessage {
        let max_kbps = self.max_bitrate_kbps.clamp(1_000, 150_000);
        ControlMessage::UpdateProfile(StreamProfile {
            quality_preset: QualityPreset::Balanced,
            target_fps: self.target_fps.clamp(15, 144),
            min_bitrate_kbps: 1_500.min(max_kbps),
            max_bitrate_kbps: max_kbps,
            preferred_codec: if self.supports_hevc {
                VideoCodecKind::Hevc
            } else {
                VideoCodecKind::H264
            },
            chroma: ChromaSubsampling::Yuv420,
            color_depth: ColorDepth::Bit8,
            cursor_mode: CursorMode::DesktopLocal,
            audio_enabled: self.audio_enabled,
            clipboard_sync: true,
        })
    }

    /// 构造浏览器端声明支持的扩展特性位（含 WebRTC、诊断探针、远端文件、移动视口适配与目录 V2）。
    pub fn build_peer_capabilities_ext(&self) -> ControlMessage {
        ControlMessage::PeerCapabilitiesExt {
            feature_bits: FEAT_DIAG_PROBE
                | FEAT_REMOTE_FILE_OFFER
                | FEAT_MOBILE_VIEWPORT_FIT
                | FEAT_APPS_CATALOG_V2
                | FEAT_WEBRTC_SIGNAL,
            hw_encode: false,
            capture_backend: "webcodecs".to_owned(),
        }
    }
}
