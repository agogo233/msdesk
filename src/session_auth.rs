//! `nndesk/1` 浏览器主控端握手鉴权配置、能力矩阵与挑战响应纯逻辑（主机端可单测）。
//!
//! 设计原因：把握手消息构造、凭据选择（临时 6 位 PIN / 无人值守密码 / 同账号免密 `TrustedPeerKey`）
//! 与 `ControlMessage` 容错流解码逻辑独立为纯 Rust 模块，使宿主 `cargo test` 能在不依赖 wasm32
//! 浏览器的前提下完整验证鉴权证明、流协商与未知扩展变体跳过逻辑。
//!
//! @author kongweiguang

use nndesk_domain::{
    AccessMode, ChromaSubsampling, ColorDepth, CursorBackendCapabilities, CursorCaptureMode,
    CursorFallbackReason, CursorMode, CursorPresentation, DeviceOs, QualityPreset, StreamProfile,
    VideoCodecKind,
};
use nndesk_protocol::{
    AuthMethod, AuthProof, CodecCapabilities, ControlMessage, CursorBitmap,
    CursorPresentationUpdate, CursorShapeUpdate, CursorStateUpdate, CursorStreamScope,
    FEAT_APPS_CATALOG_V2, FEAT_CURSOR_PRESENTATION, FEAT_DIAG_PROBE, FEAT_MOBILE_VIEWPORT_FIT,
    FEAT_REMOTE_FILE_OFFER, FEAT_WEBRTC_SIGNAL, HandshakeHello, PROTOCOL_VERSION,
    PeerCapabilitiesExtInfo, compute_auth_proof_digest,
};
use serde::{Deserialize, Serialize};

use crate::codec::u64_decimal;
use crate::keymap_hid::parse_device_os;

/// Plane 0 控制流首字节路由标签（与 `nndesk-transport` `STREAM_TAG_CONTROL` 严格一致）。
pub const STREAM_TAG_CONTROL: u8 = 0x00;

/// 同账号受信任节点直连鉴权时线缆约定的固定凭据字节（与 `DefaultHostAuthVerifier` 一致）。
pub const TRUSTED_PEER_CREDENTIAL: &[u8] = b"trusted-peer";

/// 主机明确拒绝凭据时的线缆理由；其他拒绝原因不得触发自动换方式重试。
pub const CREDENTIAL_AUTH_FAILED_REASON: &str = "凭据错误或临时 PIN 已过期";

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
    #[serde(default = "default_true")]
    pub audio_enabled: bool,
    #[serde(default = "default_max_fps")]
    pub target_fps: u16,
    #[serde(default = "default_max_bitrate_kbps")]
    pub max_bitrate_kbps: u32,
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
    /// 是否协商了现代光标呈现协议；现代主机不使用后端标签猜测采集形态。
    #[serde(default)]
    pub cursor_presentation_supported: bool,
    /// 仅旧版主机根据 `SCK` / `PipeWire` 等后端标签推断的采集形态。
    #[serde(default)]
    pub legacy_cursor_capture_mode: Option<CursorCaptureMode>,
    pub displays: Vec<nndesk_protocol::DisplayDescriptor>,
    pub negotiated: nndesk_protocol::StreamNegotiation,
}

/// JS 版流 Scope；嵌套的 64 位 generation/window_id 也必须避免 Number 序列化。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WebCursorStreamScope {
    Display {
        display_id: u16,
        #[serde(with = "u64_decimal")]
        binding_generation: u64,
    },
    AppWindow {
        #[serde(with = "u64_decimal")]
        window_id: u64,
        stream_slot: u16,
        #[serde(with = "u64_decimal")]
        generation: u64,
    },
}

impl From<&CursorStreamScope> for WebCursorStreamScope {
    fn from(scope: &CursorStreamScope) -> Self {
        match scope {
            CursorStreamScope::Display {
                display_id,
                binding_generation,
            } => Self::Display {
                display_id: *display_id,
                binding_generation: *binding_generation,
            },
            CursorStreamScope::AppWindow {
                window_id,
                stream_slot,
                generation,
            } => Self::AppWindow {
                window_id: *window_id,
                stream_slot: *stream_slot,
                generation: *generation,
            },
        }
    }
}

/// 投影到 JS 的现代光标呈现迁移，显式暴露内嵌标记与显示器绑定代次。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebCursorPresentationEvent {
    pub stream: WebCursorStreamScope,
    pub display_id: Option<u16>,
    #[serde(with = "u64_decimal")]
    pub binding_generation: u64,
    #[serde(with = "u64_decimal")]
    pub epoch: u64,
    pub requested_mode: CursorMode,
    pub capture_mode: CursorCaptureMode,
    pub embedded: bool,
    pub effective_mode: CursorPresentation,
    #[serde(with = "u64_decimal")]
    pub effective_from_frame_seq: u64,
    pub fallback_reason: Option<CursorFallbackReason>,
}

/// 投影到 JS 的光标状态；位置-only 增量保留 `shape_id`，由前端复用已缓存位图。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebCursorStateEvent {
    pub stream: WebCursorStreamScope,
    pub display_id: Option<u16>,
    #[serde(with = "u64_decimal")]
    pub binding_generation: u64,
    #[serde(with = "u64_decimal")]
    pub epoch: u64,
    #[serde(with = "u64_decimal")]
    pub sequence: u64,
    pub visible: bool,
    pub x_norm: u16,
    pub y_norm: u16,
    #[serde(with = "u64_decimal")]
    pub shape_id: u64,
    pub shape: Option<CursorBitmap>,
}

/// 旧版 CursorShape 也使用同一套无损 JS 投影，不能退回原始 u64 serde。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebCursorShapeEvent {
    #[serde(with = "u64_decimal")]
    pub shape_id: u64,
    pub visible: bool,
    pub width: u16,
    pub height: u16,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
    pub rgba_pixels: Vec<u8>,
}

impl From<&CursorShapeUpdate> for WebCursorShapeEvent {
    fn from(update: &CursorShapeUpdate) -> Self {
        Self {
            shape_id: update.shape_id,
            visible: update.visible,
            width: update.width,
            height: update.height,
            hotspot_x: update.hotspot_x,
            hotspot_y: update.hotspot_y,
            rgba_pixels: update.rgba_pixels.clone(),
        }
    }
}

/// 扩展能力的 JS 投影同时保留原字段，并给出现代能力与旧后端推断结果。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebPeerCapabilitiesEvent {
    #[serde(with = "u64_decimal")]
    pub feature_bits: u64,
    pub hw_encode: bool,
    pub capture_backend: String,
    pub capture_backend_label: String,
    pub cursor_presentation_supported: bool,
    pub legacy_capture_mode: Option<CursorCaptureMode>,
}

/// 需要规范化的光标相关控制消息；其他控制消息继续使用协议原生 serde 形态。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WebCursorControlEvent {
    CursorPresentationChanged(WebCursorPresentationEvent),
    CursorState(WebCursorStateEvent),
    CursorShape(WebCursorShapeEvent),
    PeerCapabilitiesExt(WebPeerCapabilitiesEvent),
}

/// 返回现代光标协议能力及旧版后端采集形态，避免新主机的 `SCK` 标签覆盖明确协商结果。
pub fn cursor_negotiation_for_peer(
    peer_ext: Option<&PeerCapabilitiesExtInfo>,
) -> (bool, Option<CursorCaptureMode>) {
    let supported = peer_ext.is_some_and(|ext| ext.supports(FEAT_CURSOR_PRESENTATION));
    let legacy_capture_mode = if supported {
        None
    } else {
        peer_ext.and_then(|ext| {
            CursorBackendCapabilities::legacy_capture_mode_for_backend(ext.capture_backend.trim())
        })
    };
    (supported, legacy_capture_mode)
}

/// 提取显示器流的便捷身份；独立应用流不伪装成桌面显示器，避免污染主画布光标。
fn cursor_scope_identity(scope: &CursorStreamScope) -> (Option<u16>, u64) {
    match scope {
        CursorStreamScope::Display {
            display_id,
            binding_generation,
        } => (Some(*display_id), *binding_generation),
        CursorStreamScope::AppWindow { generation, .. } => (None, *generation),
    }
}

/// 将现代/旧版光标控制消息转换为稳定的 JS 事件，保留位图、热点、可见性与流代次。
pub fn normalize_cursor_control_message(msg: &ControlMessage) -> Option<WebCursorControlEvent> {
    match msg {
        ControlMessage::CursorPresentationChanged(update) => {
            let CursorPresentationUpdate {
                stream,
                epoch,
                requested_mode,
                capture_mode,
                effective_mode,
                effective_from_frame_seq,
                fallback_reason,
            } = update;
            let (display_id, binding_generation) = cursor_scope_identity(stream);
            Some(WebCursorControlEvent::CursorPresentationChanged(
                WebCursorPresentationEvent {
                    stream: WebCursorStreamScope::from(stream),
                    display_id,
                    binding_generation,
                    epoch: *epoch,
                    requested_mode: *requested_mode,
                    capture_mode: *capture_mode,
                    embedded: *capture_mode == CursorCaptureMode::Embedded,
                    effective_mode: *effective_mode,
                    effective_from_frame_seq: *effective_from_frame_seq,
                    fallback_reason: *fallback_reason,
                },
            ))
        }
        ControlMessage::CursorState(update) => {
            let CursorStateUpdate {
                stream,
                epoch,
                sequence,
                visible,
                x_norm,
                y_norm,
                shape_id,
                shape,
            } = update;
            let (display_id, binding_generation) = cursor_scope_identity(stream);
            Some(WebCursorControlEvent::CursorState(WebCursorStateEvent {
                stream: WebCursorStreamScope::from(stream),
                display_id,
                binding_generation,
                epoch: *epoch,
                sequence: *sequence,
                visible: *visible,
                x_norm: *x_norm,
                y_norm: *y_norm,
                shape_id: *shape_id,
                shape: shape.clone(),
            }))
        }
        ControlMessage::CursorShape(update) => Some(WebCursorControlEvent::CursorShape(
            WebCursorShapeEvent::from(update),
        )),
        ControlMessage::PeerCapabilitiesExt {
            feature_bits,
            hw_encode,
            capture_backend,
        } => {
            let info = PeerCapabilitiesExtInfo {
                feature_bits: *feature_bits,
                hw_encode: *hw_encode,
                capture_backend: capture_backend.clone(),
            };
            let (supported, legacy_capture_mode) = cursor_negotiation_for_peer(Some(&info));
            Some(WebCursorControlEvent::PeerCapabilitiesExt(
                WebPeerCapabilitiesEvent {
                    feature_bits: *feature_bits,
                    hw_encode: *hw_encode,
                    capture_backend: capture_backend.clone(),
                    capture_backend_label: capture_backend.clone(),
                    cursor_presentation_supported: supported,
                    legacy_capture_mode,
                },
            ))
        }
        _ => None,
    }
}

/// 将光标控制消息转为主机端可测试的 JSON；所有 64 位身份均已转为十进制字符串。
pub fn cursor_control_message_to_json(
    msg: &ControlMessage,
) -> Result<Option<serde_json::Value>, String> {
    normalize_cursor_control_message(msg)
        .map(|event| {
            serde_json::to_value(event)
                .map_err(|err| format!("转换光标控制事件到 JSON 失败：{err}"))
        })
        .transpose()
}

/// Iroh 与 WebRTC 共用的 JS 转换入口，避免两条传输路径的 u64 序列化行为不一致。
/// 直接序列化 DTO，不能经过 JSON Value（默认 serializer 会把对象变成 ES Map）。
#[cfg(target_arch = "wasm32")]
pub fn control_message_to_js(msg: &ControlMessage) -> Result<wasm_bindgen::JsValue, String> {
    if let Some(event) = normalize_cursor_control_message(msg) {
        serde_wasm_bindgen::to_value(&event)
            .map_err(|err| format!("转换光标控制事件到 JS 对象失败：{err}"))
    } else {
        serde_wasm_bindgen::to_value(msg)
            .map_err(|err| format!("转换控制消息到 JS 对象失败：{err}"))
    }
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

    /// 构造浏览器端扩展能力声明；光标位在现代呈现/状态事件及旧端推断接线后显式宣告。
    pub fn build_peer_capabilities_ext(&self) -> ControlMessage {
        ControlMessage::PeerCapabilitiesExt {
            feature_bits: FEAT_DIAG_PROBE
                | FEAT_REMOTE_FILE_OFFER
                | FEAT_MOBILE_VIEWPORT_FIT
                | FEAT_APPS_CATALOG_V2
                | FEAT_WEBRTC_SIGNAL
                | FEAT_CURSOR_PRESENTATION,
            hw_encode: false,
            capture_backend: "webcodecs".to_owned(),
        }
    }
}
