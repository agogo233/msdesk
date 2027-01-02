//! 面向浏览器 JS 的 `wasm-bindgen` 控制/输入/媒体/诊断导出层（批量流导出见 `wasm_bulk_exports.rs`）。
//!
//! @author kongweiguang

use js_sys::{Object, Reflect, Uint8Array};
use nndesk_domain::{LinkDiagReport, PeerNetEnvSnapshot, matches_app_query};
use nndesk_protocol::{
    ControlMessage, DatagramPacket, IdrReason, MobileViewportFitParams, WebRtcSignalKind,
};
use wasm_bindgen::prelude::*;

use crate::codec::{
    decode_control_frame_tolerant, default_browser_net_env, encode_control_message,
    encode_diag_probe_request, encode_mouse_button_frame, encode_mouse_move_datagram,
    encode_mouse_relative_datagram, encode_mouse_wheel_frame, encode_pong_frame,
    encode_release_all_modifiers_frame, encode_telemetry_ping_datagram, encode_unicode_text_frame,
    evaluate_web_diagnosis, evaluate_web_local_diagnosis, parse_video_header,
};
use crate::control_projection::control_message_to_js;
use crate::keymap_hid::{build_key_event, parse_device_os};
use crate::session::{
    IDENTITY_KEY_STORAGE, clear_browser_secret_hex, load_or_create_browser_secret_hex,
};
use crate::ticket::{
    WebShareTicket, generate_secret_key_hex, parse_assist_share_input,
    public_endpoint_id_from_secret,
};

/// WASM 模块加载时自动安装 panic hook，将 Rust panic 栈可读地输出到浏览器控制台。
#[wasm_bindgen(start)]
pub fn wasm_init() {
    console_error_panic_hook::set_once();
}

fn js_err(msg: impl Into<String>) -> JsValue {
    JsValue::from_str(&msg.into())
}

/// 加载或创建并持久化在 `localStorage` 的浏览器 Ed25519 身份，返回 `{ secret_key_hex, endpoint_id }`。
#[wasm_bindgen]
pub fn get_or_create_browser_identity() -> Result<JsValue, JsValue> {
    let secret_key_hex = load_or_create_browser_secret_hex();
    let endpoint_id = public_endpoint_id_from_secret(&secret_key_hex).map_err(js_err)?;
    let obj = Object::new();
    let _ = Reflect::set(&obj, &"secret_key_hex".into(), &secret_key_hex.into());
    let _ = Reflect::set(&obj, &"endpoint_id".into(), &endpoint_id.into());
    Ok(obj.into())
}

/// 返回浏览器持久化 Ed25519 私钥的 `localStorage` 键名（单点真值，供前端登出与测试复用）。
#[wasm_bindgen]
pub fn wasm_browser_identity_storage_key() -> String {
    IDENTITY_KEY_STORAGE.to_owned()
}

/// 清除浏览器本地持久化的 Ed25519 私钥（登出轮换身份的 WASM 单点入口）。
#[wasm_bindgen]
pub fn wasm_clear_browser_identity() {
    clear_browser_secret_hex();
}

/// 生成新的 32 字节 Ed25519 私钥十六进制串。
#[wasm_bindgen]
pub fn wasm_generate_secret_key_hex() -> String {
    generate_secret_key_hex()
}

/// 从 Ed25519 私钥十六进制串派生 `EndpointId`。
#[wasm_bindgen]
pub fn wasm_public_endpoint_id(secret_hex: &str) -> Result<String, JsValue> {
    public_endpoint_id_from_secret(secret_hex).map_err(js_err)
}

/// 智能解析粘贴的协助口令（`nnd1:` 票据 + 6 位 PIN 或裸 `EndpointId`）。
#[wasm_bindgen]
pub fn wasm_parse_share_input(raw: &str) -> Result<JsValue, JsValue> {
    let parsed = parse_assist_share_input(raw);
    serde_wasm_bindgen::to_value(&parsed).map_err(|e| js_err(e.to_string()))
}

/// 解码 `nnd1:` 分享票据为结构化 JS 对象。
#[wasm_bindgen]
pub fn wasm_decode_ticket(raw: &str) -> Result<JsValue, JsValue> {
    let ticket = WebShareTicket::decode(raw).map_err(js_err)?;
    serde_wasm_bindgen::to_value(&ticket).map_err(|e| js_err(e.to_string()))
}

/// 将 JS 结构化 `ControlMessage` 对象直接编码为 4 字节长度前缀 + `postcard` 帧。
#[wasm_bindgen]
pub fn wasm_encode_control_msg(msg_js: JsValue) -> Result<Uint8Array, JsValue> {
    let msg: ControlMessage = serde_wasm_bindgen::from_value(msg_js)
        .map_err(|e| js_err(format!("控制消息结构无效：{e}")))?;
    let bytes = encode_control_message(&msg).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 容错解码单条 Plane 0 控制帧（未知新版枚举返回 `undefined`，绝不抛错断连）。
#[wasm_bindgen]
pub fn wasm_decode_control_frame(framed: &[u8]) -> Result<JsValue, JsValue> {
    match decode_control_frame_tolerant(framed).map_err(js_err)? {
        // 与 Iroh 共用同一转换器，CursorPresentationChanged/CursorState 的 u64 不会在 WebRTC 路径丢失。
        Some(msg) => control_message_to_js(&msg).map_err(js_err),
        None => Ok(JsValue::UNDEFINED),
    }
}

/// 热路径编码：构造 `WebRtcSignal` 控制帧。
#[wasm_bindgen]
pub fn wasm_encode_webrtc_signal(
    kind_str: &str,
    payload: String,
    mid: Option<String>,
    mline_index: Option<u16>,
) -> Result<Uint8Array, JsValue> {
    let kind = match kind_str {
        "Offer" => WebRtcSignalKind::Offer,
        "Answer" => WebRtcSignalKind::Answer,
        "IceCandidate" => WebRtcSignalKind::IceCandidate,
        "EndOfCandidates" => WebRtcSignalKind::EndOfCandidates,
        "UpgradeReady" => WebRtcSignalKind::UpgradeReady,
        "FallbackRelay" => WebRtcSignalKind::FallbackRelay,
        other => return Err(js_err(format!("未知 WebRtcSignalKind：{other}"))),
    };
    let bytes = encode_control_message(&ControlMessage::WebRtcSignal {
        kind,
        payload,
        mid,
        mline_index,
    })
    .map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：构造 `RequestIdr` 控制帧。
#[wasm_bindgen]
pub fn wasm_encode_request_idr(display_id: u16, reason_code: u8) -> Result<Uint8Array, JsValue> {
    let reason = match reason_code {
        0 => IdrReason::InitialSync,
        1 => IdrReason::PacketLoss,
        2 => IdrReason::DisplaySwitch,
        3 => IdrReason::ManualRefresh,
        _ => IdrReason::DecoderReset,
    };
    let bytes = encode_control_message(&ControlMessage::RequestIdr { display_id, reason })
        .map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：W3C `KeyboardEvent.code` → `ReliableInputEvent::Key` 完整控制帧。
#[wasm_bindgen]
pub fn wasm_encode_key_frame(
    dom_code: &str,
    pressed: bool,
    modifier_bits: u8,
    local_os: &str,
    remote_os: &str,
    swap_ctrl_cmd: bool,
) -> Result<JsValue, JsValue> {
    let Some(ev) = build_key_event(
        dom_code,
        pressed,
        modifier_bits,
        parse_device_os(local_os),
        parse_device_os(remote_os),
        swap_ctrl_cmd,
    ) else {
        return Ok(JsValue::UNDEFINED);
    };
    let bytes = encode_control_message(&ControlMessage::InputReliable(ev)).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()).into())
}

/// 热路径编码：鼠标按键可靠控制帧。
#[wasm_bindgen]
pub fn wasm_encode_mouse_button(
    button_code: u8,
    pressed: bool,
    display_id: u16,
    x_unit: f32,
    y_unit: f32,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_mouse_button_frame(button_code, pressed, display_id, x_unit, y_unit)
        .map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：滚轮/触控惯性滚动可靠控制帧。
#[wasm_bindgen]
pub fn wasm_encode_mouse_wheel(
    delta_x: i16,
    delta_y: i16,
    high_resolution: bool,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_mouse_wheel_frame(delta_x, delta_y, high_resolution).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：中文 IME 整句提交控制帧。
#[wasm_bindgen]
pub fn wasm_encode_unicode_text(text: String) -> Result<Uint8Array, JsValue> {
    let bytes = encode_unicode_text_frame(text).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：`ReleaseAllModifiers` 防卡键控制帧。
#[wasm_bindgen]
pub fn wasm_encode_release_modifiers() -> Result<Uint8Array, JsValue> {
    let bytes = encode_release_all_modifiers_frame().map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：Plane 0 控制面 `ControlMessage::Pong` 回执帧（响应被控端 900ms P2P RTT 心跳）。
#[wasm_bindgen]
pub fn wasm_encode_pong(
    seq: f64,
    client_ts_us: f64,
    host_rx_us: f64,
) -> Result<Uint8Array, JsValue> {
    let bytes =
        encode_pong_frame(seq as u64, client_ts_us as u64, host_rx_us as u64).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：高频鼠标移动 Plane 1 Datagram（11 字节）。
#[wasm_bindgen]
pub fn wasm_encode_mouse_move_dg(
    seq: u32,
    display_id: u16,
    x_unit: f32,
    y_unit: f32,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_mouse_move_datagram(seq, display_id, x_unit, y_unit).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：游戏相对鼠标位移 Plane 1 Datagram（9 字节）。
#[wasm_bindgen]
pub fn wasm_encode_mouse_relative_dg(seq: u32, dx: i16, dy: i16) -> Result<Uint8Array, JsValue> {
    let bytes = encode_mouse_relative_datagram(seq, dx, dy).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 热路径编码：RTT 探测 Plane 1 Datagram。
#[wasm_bindgen]
pub fn wasm_encode_telemetry_ping_dg(seq: f64, client_ts_us: f64) -> Result<Uint8Array, JsValue> {
    let bytes = encode_telemetry_ping_datagram(seq as u64, client_ts_us as u64).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 解析 28 字节大端视频帧头。
#[wasm_bindgen]
pub fn wasm_parse_video_header(bytes: &[u8]) -> Result<JsValue, JsValue> {
    let parsed = parse_video_header(bytes).map_err(js_err)?;
    serde_wasm_bindgen::to_value(&parsed).map_err(|e| js_err(e.to_string()))
}

/// 解析 Plane 1 Datagram（返回 `{ kind, ... }`，音频载荷以 `Uint8Array` 零 base64 交付）。
#[wasm_bindgen]
pub fn wasm_parse_datagram(bytes: &[u8]) -> Result<JsValue, JsValue> {
    let pkt = DatagramPacket::decode(bytes).map_err(|e| js_err(e.to_string()))?;
    let obj = Object::new();
    match pkt {
        DatagramPacket::OpusAudio {
            seq,
            timestamp_us,
            channels,
            frame_ms,
            payload,
        } => {
            let _ = Reflect::set(&obj, &"kind".into(), &"opus_audio".into());
            let _ = Reflect::set(&obj, &"seq".into(), &JsValue::from(seq));
            let _ = Reflect::set(
                &obj,
                &"timestamp_us".into(),
                &JsValue::from(timestamp_us as f64),
            );
            let _ = Reflect::set(&obj, &"channels".into(), &JsValue::from(channels));
            let _ = Reflect::set(&obj, &"frame_ms".into(), &JsValue::from(frame_ms));
            let _ = Reflect::set(
                &obj,
                &"payload".into(),
                &Uint8Array::from(payload.as_slice()).into(),
            );
        }
        DatagramPacket::TelemetryPong {
            seq,
            client_ts_us,
            host_rx_us,
            host_encode_us,
        } => {
            let _ = Reflect::set(&obj, &"kind".into(), &"telemetry_pong".into());
            let _ = Reflect::set(&obj, &"seq".into(), &JsValue::from(seq as f64));
            let _ = Reflect::set(
                &obj,
                &"client_ts_us".into(),
                &JsValue::from(client_ts_us as f64),
            );
            let _ = Reflect::set(
                &obj,
                &"host_rx_us".into(),
                &JsValue::from(host_rx_us as f64),
            );
            let _ = Reflect::set(
                &obj,
                &"host_encode_us".into(),
                &JsValue::from(host_encode_us),
            );
        }
        DatagramPacket::TelemetryPing { seq, client_ts_us } => {
            let _ = Reflect::set(&obj, &"kind".into(), &"telemetry_ping".into());
            let _ = Reflect::set(&obj, &"seq".into(), &JsValue::from(seq as f64));
            let _ = Reflect::set(
                &obj,
                &"client_ts_us".into(),
                &JsValue::from(client_ts_us as f64),
            );
        }
        _ => {
            let _ = Reflect::set(&obj, &"kind".into(), &"other".into());
        }
    }
    Ok(obj.into())
}

/// 构造无感链路诊断请求控制帧 `DiagProbeRequest`（含 `xorshift64` 抗压缩填充）。
#[wasm_bindgen]
pub fn wasm_encode_diag_probe_request(
    probe_id: f64,
    client_send_us: f64,
    uplink_bytes: usize,
    echo_bytes: u32,
) -> Result<Uint8Array, JsValue> {
    let bytes = encode_diag_probe_request(
        probe_id as u64,
        client_send_us as u64,
        uplink_bytes,
        echo_bytes,
    )
    .map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 构造移动端单窗就地自适应请求 `MobileViewportFitRequest`。
#[wasm_bindgen]
pub fn wasm_encode_mobile_viewport_fit(params_js: JsValue) -> Result<Uint8Array, JsValue> {
    let params: MobileViewportFitParams =
        serde_wasm_bindgen::from_value(params_js).map_err(|e| js_err(e.to_string()))?;
    let bytes = encode_control_message(&params.to_message()).map_err(js_err)?;
    Ok(Uint8Array::from(bytes.as_slice()))
}

/// 调用领域层 8 分支白话归因树并生成 Clash/Surge/sing-box 直连规则与双角色 AI 提示词。
#[wasm_bindgen]
pub fn wasm_evaluate_diagnosis(
    report_js: JsValue,
    endpoints_js: JsValue,
) -> Result<JsValue, JsValue> {
    let report: LinkDiagReport =
        serde_wasm_bindgen::from_value(report_js).map_err(|e| js_err(e.to_string()))?;
    let endpoints: Vec<String> = serde_wasm_bindgen::from_value(endpoints_js).unwrap_or_default();
    let bundle = evaluate_web_diagnosis(&report, &endpoints);
    serde_wasm_bindgen::to_value(&bundle).map_err(|e| js_err(e.to_string()))
}

/// 调用领域层单机本机预检真值与单端 AI 排障提示词（未连接远端时使用，绝不伪造对端数据）。
#[wasm_bindgen]
pub fn wasm_evaluate_local_diagnosis(
    env_js: JsValue,
    probed: bool,
    endpoints_js: JsValue,
) -> Result<JsValue, JsValue> {
    let env: PeerNetEnvSnapshot = if env_js.is_null() || env_js.is_undefined() {
        default_browser_net_env()
    } else {
        serde_wasm_bindgen::from_value(env_js).map_err(|e| js_err(e.to_string()))?
    };
    let endpoints: Vec<String> = serde_wasm_bindgen::from_value(endpoints_js).unwrap_or_default();
    let bundle = evaluate_web_local_diagnosis(&env, probed, &endpoints);
    serde_wasm_bindgen::to_value(&bundle).map_err(|e| js_err(e.to_string()))
}

/// 调用领域层纯 Rust 拼音/首字母/英文名/窗口标题联合搜索。
#[wasm_bindgen]
pub fn wasm_matches_app_query(
    query: &str,
    name: &str,
    english_name: Option<String>,
    window_titles_js: JsValue,
) -> bool {
    let titles: Vec<String> = serde_wasm_bindgen::from_value(window_titles_js).unwrap_or_default();
    matches_app_query(query, name, english_name.as_deref(), &titles)
}
