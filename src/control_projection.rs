//! Plane 0 光标呈现、光标状态与扩展能力的 JS 无损投影（跨平台纯逻辑，宿主端可单测）。
//!
//! 设计原因：从 `session_auth.rs` 拆分以控制单文件规模；所有 64 位流代次与形状 ID
//! 在跨 JS/WASM 边界时统一序列化为十进制字符串，避免 IEEE-754 Number 精度截断。
//! 本模块仅保留现代 `CursorPresentationChanged` / `CursorState` 协议投影，移除旧版
//! `CursorShape` 与基于 `capture_backend` 字符串猜测采集形态的历史兼容分支。
//!
//! @author kongweiguang

use nndesk_domain::{CursorCaptureMode, CursorFallbackReason, CursorMode, CursorPresentation};
use nndesk_protocol::{
    ControlMessage, CursorBitmap, CursorPresentationUpdate, CursorStateUpdate, CursorStreamScope,
    FEAT_CURSOR_PRESENTATION, PeerCapabilitiesExtInfo,
};
use serde::{Deserialize, Serialize};

use crate::codec::u64_decimal;

/// JS 版流 Scope；嵌套的 64 位 `generation` / `window_id` 使用十进制字符串防止精度丢失。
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
    /// 将协议流作用域转换为无损 JS DTO。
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

/// 扩展能力的 JS 投影：仅暴露显式协商的现代光标能力位与后端展示标签。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebPeerCapabilitiesEvent {
    #[serde(with = "u64_decimal")]
    pub feature_bits: u64,
    pub hw_encode: bool,
    pub capture_backend: String,
    pub capture_backend_label: String,
    pub cursor_presentation_supported: bool,
}

/// 需要规范化的现代光标控制消息；其他控制消息继续使用协议原生 serde 形态。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WebCursorControlEvent {
    CursorPresentationChanged(WebCursorPresentationEvent),
    CursorState(WebCursorStateEvent),
    PeerCapabilitiesExt(WebPeerCapabilitiesEvent),
}

/// 返回对端是否显式宣告现代 `FEAT_CURSOR_PRESENTATION` 能力位，不猜测旧后端形态。
pub fn cursor_negotiation_for_peer(peer_ext: Option<&PeerCapabilitiesExtInfo>) -> bool {
    peer_ext.is_some_and(|ext| ext.supports(FEAT_CURSOR_PRESENTATION))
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

/// 将现代光标控制消息转换为稳定的 JS 事件，保留位图、热点、可见性与流代次。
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
            Some(WebCursorControlEvent::PeerCapabilitiesExt(
                WebPeerCapabilitiesEvent {
                    feature_bits: *feature_bits,
                    hw_encode: *hw_encode,
                    capture_backend: capture_backend.clone(),
                    capture_backend_label: capture_backend.clone(),
                    cursor_presentation_supported: cursor_negotiation_for_peer(Some(&info)),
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
