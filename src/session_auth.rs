//! `nndesk/1` 浏览器主控端握手鉴权配置、能力矩阵与挑战响应纯逻辑（主机端可单测）。
//!
//! 设计原因：把握手消息构造、凭据选择（临时 6 位 PIN / 无人值守密码 / 同账号免密 `TrustedPeerKey`）
//! 与准入冲突投影独立为纯 Rust 模块，使宿主 `cargo test` 能在不依赖 wasm32 浏览器的前提下
//! 完整验证鉴权证明、流协商与接管冲突脱敏规则；光标/能力 JS 投影已拆至 `control_projection.rs`。
//!
//! @author kongweiguang

use nndesk_domain::{
    AccessMode, BitrateMode, ChromaSubsampling, ColorDepth, CursorMode, DeviceOs, QualityPreset,
    StreamProfile, VideoCodecKind,
};
use nndesk_protocol::{
    AuthMethod, AuthProof, CodecCapabilities, ControlMessage, FEAT_APPS_CATALOG_V2,
    FEAT_CURSOR_PRESENTATION, FEAT_DIAG_PROBE, FEAT_MOBILE_VIEWPORT_FIT, FEAT_REMOTE_FILE_OFFER,
    FEAT_SAME_ACCOUNT_TAKEOVER, FEAT_WEBRTC_SIGNAL, HandshakeHello, PROTOCOL_VERSION,
    PeerCapabilitiesExtInfo, SessionTakeoverConflict, compute_auth_proof_digest,
};
use serde::{Deserialize, Serialize};

use crate::keymap_hid::parse_device_os;

/// Plane 0 控制流首字节路由标签（与 `nndesk-transport` `STREAM_TAG_CONTROL` 严格一致）。
pub const STREAM_TAG_CONTROL: u8 = 0x00;

/// 同账号受信任节点直连鉴权时线缆约定的固定凭据字节（与 `DefaultHostAuthVerifier` 一致）。
pub const TRUSTED_PEER_CREDENTIAL: &[u8] = b"trusted-peer";

/// 主机明确拒绝凭据时的线缆理由；其他拒绝原因不得触发自动换方式重试。
pub const CREDENTIAL_AUTH_FAILED_REASON: &str = "凭据错误或临时 PIN 已过期";

const DESKTOP_BUSY_MESSAGE: &str = "远端桌面正被其他会话占用，请稍后再试";

/// 鉴权通过后，主机仍可能在分配桌面时拒绝会话；提取面向用户的拒绝原因且不自动重试凭据。
///
/// 约束：结构化 `SessionTakeoverConflict` 已由握手主循环优先拦截并走显式接管弹窗路径，
/// 本函数仅处理 `AuthResult { accepted: false, .. }` 拒绝消息。
pub fn negotiation_rejection(message: &ControlMessage) -> Option<&str> {
    match message {
        ControlMessage::AuthResult {
            accepted: false,
            reason,
            ..
        } => {
            let reason = reason.as_deref().unwrap_or_default().trim();
            if reason.is_empty() {
                Some("对端拒绝流协商")
            } else {
                Some(reason)
            }
        }
        _ => None,
    }
}

/// 面向浏览器的结构化同账号接管冲突载荷（camelCase 与前端 JS 字段直接对齐）。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebTakeoverConflictPayload {
    pub code: String,
    pub holder_name: String,
    pub takeover_allowed: bool,
    pub reason: String,
    pub message: String,
}

/// 清洗冲突说明文案，空值统一回退通用占用提示。
fn sanitize_takeover_reason(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        DESKTOP_BUSY_MESSAGE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 将协议 `SessionTakeoverConflict` 转换为浏览器结构化冲突对象。
///
/// 约束：仅当 `takeover_allowed == true` 时保留 `holder_name` 供二次确认弹窗展示；
/// 禁止接管时清空 `holder_name` 并返回通用占用文案，避免向非同账号对端泄露设备名称。
pub fn takeover_conflict_payload(conflict: &SessionTakeoverConflict) -> WebTakeoverConflictPayload {
    let allowed = conflict.takeover_allowed;
    let holder_name = if allowed {
        conflict.holder_name.trim().to_owned()
    } else {
        String::new()
    };
    let reason = if allowed {
        sanitize_takeover_reason(&conflict.reason)
    } else {
        DESKTOP_BUSY_MESSAGE.to_owned()
    };
    let message = if allowed && !holder_name.is_empty() {
        format!("远端桌面正由「{holder_name}」使用，是否接管？")
    } else if allowed {
        "远端桌面正由您的另一台设备使用，是否接管？".to_owned()
    } else {
        DESKTOP_BUSY_MESSAGE.to_owned()
    };
    WebTakeoverConflictPayload {
        code: "takeover_conflict".to_owned(),
        holder_name,
        takeover_allowed: allowed,
        reason,
        message,
    }
}

/// 将结构化接管冲突编码为 JS 异常对象，失败时退回可读错误文本。
#[cfg(target_arch = "wasm32")]
pub fn takeover_conflict_to_js(conflict: &SessionTakeoverConflict) -> wasm_bindgen::JsValue {
    let payload = takeover_conflict_payload(conflict);
    serde_wasm_bindgen::to_value(&payload)
        .unwrap_or_else(|_| wasm_bindgen::JsValue::from_str(&payload.message))
}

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
    /// 鉴权方式：`"pin"` / `"unattended"` / `"trusted"`（缺省时自动推断；非空值禁止自动回退）。
    /// 无凭据自动走 `trusted`，用户输入的 6 位纯数字优先 `pin` 并允许单次无人值守回退。
    #[serde(default)]
    pub auth_method: String,
    #[serde(default)]
    pub credential: String,
    #[serde(default)]
    pub view_only: bool,
    #[serde(default = "default_true")]
    pub supports_hevc: bool,
    /// 本次会话主动选择文字模式时限制协商分辨率，旧调用方保持原来的上限。
    #[serde(default)]
    pub text_mode: bool,
    #[serde(default = "default_true")]
    pub audio_enabled: bool,
    #[serde(default = "default_max_fps")]
    pub target_fps: u16,
    #[serde(default = "default_max_bitrate_kbps")]
    pub max_bitrate_kbps: u32,
    /// 用户确认同账号接管弹窗后置 `true`，握手在 `UpdateProfile` 前显式发送接管请求。
    #[serde(default)]
    pub force_takeover: bool,
}

/// 单次用户连接的鉴权状态；集中保存自动/显式凭据判定与唯一回退预算。
#[derive(Clone, Debug)]
pub struct WebAuthRetryState {
    config: WebConnectConfig,
    fallback_attempted: bool,
}

impl WebAuthRetryState {
    /// 以原始连接配置启动状态，首次尝试尚未消耗回退预算。
    pub fn new(config: WebConnectConfig) -> Self {
        Self {
            config,
            fallback_attempted: false,
        }
    }

    /// 返回当前尝试应使用的配置；回退后同一配置会显式钉为 `unattended`。
    pub fn config(&self) -> &WebConnectConfig {
        &self.config
    }

    /// 仅给自动推断的 6 位凭据安排双方法挑战下的单次无人值守回退。
    ///
    /// 线缆 `AuthResult` 没有结构化错误类型，因此只认主机明确的凭据错误理由；
    /// 锁定、取消、主机用户拒绝及未知原因均失败关闭，显式 PIN 也绝不被改写。
    pub fn fallback_auth_method_after_failure(
        &self,
        allowed_methods: &[AuthMethod],
        attempted_method: AuthMethod,
        failure_reason: Option<&str>,
    ) -> Option<AuthMethod> {
        if self.fallback_attempted
            || !self.config.auth_method.trim().is_empty()
            || attempted_method != AuthMethod::TemporaryPin
            || !is_six_digit_numeric(self.config.credential.trim())
            || failure_reason != Some(CREDENTIAL_AUTH_FAILED_REASON)
            || !allowed_methods.contains(&AuthMethod::TemporaryPin)
            || !allowed_methods.contains(&AuthMethod::UnattendedPassword)
        {
            return None;
        }
        Some(AuthMethod::UnattendedPassword)
    }

    /// 消耗唯一回退预算并显式切换方法；返回 `false` 时调用方必须终止连接尝试。
    pub fn retry_with_fallback(&mut self, fallback_method: Option<AuthMethod>) -> bool {
        if self.fallback_attempted
            || fallback_method != Some(AuthMethod::UnattendedPassword)
            || !self.config.auth_method.trim().is_empty()
            || !is_six_digit_numeric(self.config.credential.trim())
        {
            return false;
        }
        self.fallback_attempted = true;
        self.config.auth_method = "unattended".to_owned();
        true
    }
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
    /// 是否显式协商了现代 `FEAT_CURSOR_PRESENTATION` 光标呈现协议。
    #[serde(default)]
    pub cursor_presentation_supported: bool,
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

/// 按 ASCII 字节判断 6 位数字凭据，避免 Unicode 数字或多字节字符被误判为 PIN。
fn is_six_digit_numeric(credential: &str) -> bool {
    credential.len() == 6 && credential.bytes().all(|b| b.is_ascii_digit())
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
                } else if is_six_digit_numeric(trimmed_cred) {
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
        let supported_codecs = if self.supports_hevc && !self.text_mode {
            vec![VideoCodecKind::Hevc, VideoCodecKind::H264]
        } else {
            vec![VideoCodecKind::H264]
        };
        let capabilities = CodecCapabilities {
            supported_codecs,
            supports_yuv444: false,
            supports_hdr10: false,
            yuv444_hdr_mutually_exclusive: true,
            max_width: if self.text_mode { 2560 } else { 3840 },
            max_height: if self.text_mode { 1440 } else { 2160 },
            // 文字模式起步 30 帧，仍允许会话内切到 60 帧。
            max_fps: if self.text_mode {
                60
            } else {
                self.target_fps.clamp(15, 144)
            },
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
    /// 6 位无人值守密码场景下对端仅开放 `UnattendedPassword`）；双方均开放时仍先尝试
    /// `TemporaryPin`，认证失败后的单次换方式重试由握手调用方在全新连接上执行。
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
            target_fps: if self.text_mode {
                30
            } else {
                self.target_fps.clamp(15, 144)
            },
            min_bitrate_kbps: 1_500.min(max_kbps),
            max_bitrate_kbps: max_kbps,
            bitrate_mode: BitrateMode::Auto,
            preferred_codec: if self.supports_hevc && !self.text_mode {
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

    /// 构造同账号显式接管请求；仅在用户确认接管弹窗后的重试路径调用，绝不影响常规建链。
    pub fn build_takeover_request(&self) -> ControlMessage {
        ControlMessage::SessionTakeoverRequest {
            force_replace_desktop: true,
        }
    }

    /// 构造浏览器端扩展能力声明；光标位与同账号接管位在对应接线完成后显式宣告。
    pub fn build_peer_capabilities_ext(&self) -> ControlMessage {
        ControlMessage::PeerCapabilitiesExt {
            feature_bits: FEAT_DIAG_PROBE
                | FEAT_REMOTE_FILE_OFFER
                | FEAT_MOBILE_VIEWPORT_FIT
                | FEAT_APPS_CATALOG_V2
                | FEAT_WEBRTC_SIGNAL
                | FEAT_CURSOR_PRESENTATION
                | FEAT_SAME_ACCOUNT_TAKEOVER,
            hw_encode: false,
            capture_backend: "webcodecs".to_owned(),
        }
    }
}
