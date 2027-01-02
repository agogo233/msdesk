//! `nndesk/1` Plane 0 握手执行与流帧读写（`wasm32` `iroh` 传输子模块）。
//!
//! 关键时序约束（严格对齐被控端 `incoming_handshake.rs`）：
//! 1. 收到 `AuthResult { accepted: true }` 后，被控端仅读取紧随其后的首条帧作为 `UpdateProfile`；
//! 2. 待被控端依次下发 `HostInfo` → `DisplayTopology` → `NegotiateStream` 并完成会话登记后，
//!    主控端再发送 `PeerCapabilitiesExt` 声明 `FEAT_WEBRTC_SIGNAL` 等扩展能力位，
//!    彻底避免提前发送导致被控端首帧匹配时丢弃扩展能力或丢失浏览器 `UpdateProfile`。
//!
//! @author kongweiguang

use iroh::endpoint::{Connection, RecvStream, SendStream};
use nndesk_domain::AccessMode;
use nndesk_protocol::{
    AuthMethod, ControlMessage, MAX_CONTROL_FRAME_BYTES, PeerCapabilitiesExtInfo,
    SessionTakeoverConflict, encode_control_frame, try_decode_control_frame_tolerant,
};

use crate::control_projection::cursor_negotiation_for_peer;
use crate::session_auth::{
    SessionBootstrapSummary, WebAuthRetryState, negotiation_rejection, takeover_conflict_payload,
};

/// 握手失败及是否允许调用方在全新 QUIC 连接上执行唯一的无人值守回退或弹出接管确认。
#[derive(Debug)]
pub(crate) struct HandshakeError {
    pub message: String,
    pub fallback_method: Option<AuthMethod>,
    pub takeover_conflict: Option<SessionTakeoverConflict>,
}

impl HandshakeError {
    /// 普通握手错误默认不可重试，只有凭据拒绝路径可显式附带回退方式。
    fn new(message: String) -> Self {
        Self {
            message,
            fallback_method: None,
            takeover_conflict: None,
        }
    }

    /// 结构化接管冲突绝不触发凭据回退重试，交由前端决定是否弹出二次确认。
    fn takeover_conflict(conflict: SessionTakeoverConflict) -> Self {
        let message = takeover_conflict_payload(&conflict).message;
        Self {
            message,
            fallback_method: None,
            takeover_conflict: Some(conflict),
        }
    }
}

impl From<String> for HandshakeError {
    fn from(message: String) -> Self {
        // 传输、编码和协商错误不能复用凭据回退，避免断连后放大重试。
        Self::new(message)
    }
}

/// 从 QUIC 接收流精确读取一条 4 字节大端长度前缀帧（返回包含 4B 前缀的完整帧字节）。
///
/// 约束：超出 `max_payload` 立刻报错拦截，防止畸形长度字段引发浏览器内存分配溢出。
pub(crate) async fn read_length_prefixed_frame(
    recv: &mut RecvStream,
    max_payload: usize,
) -> Result<Option<Vec<u8>>, String> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(err) => return Err(format!("读取帧长度前缀失败：{err}")),
    }
    let payload_len = u32::from_be_bytes(len_buf) as usize;
    if payload_len > max_payload {
        return Err(format!("入站帧长度超上限：{payload_len} > {max_payload}"));
    }
    let mut framed = vec![0u8; 4 + payload_len];
    framed[..4].copy_from_slice(&len_buf);
    if payload_len > 0 {
        recv.read_exact(&mut framed[4..])
            .await
            .map_err(|err| format!("读取帧载荷失败：{err}"))?;
    }
    Ok(Some(framed))
}

/// 在握手阶段读取下一条可识别控制帧，自动跳过新版对端末尾追加的未知变体。
pub(crate) async fn read_handshake_control(
    recv: &mut RecvStream,
) -> Result<ControlMessage, String> {
    loop {
        let Some(framed) = read_length_prefixed_frame(recv, MAX_CONTROL_FRAME_BYTES).await? else {
            return Err("对端在握手期间提前关闭控制通道".to_owned());
        };
        match try_decode_control_frame_tolerant(&framed).map_err(|e| e.to_string())? {
            Some((Some(msg), _)) => return Ok(msg),
            Some((None, _)) => continue,
            None => return Err("握手控制帧截断".to_owned()),
        }
    }
}

/// 执行单次 `nndesk/1` Plane 0 握手与流协商，绝不在同一控制流提交第二个 `AuthProof`。
///
/// 主机在认证失败后会关闭传输；符合条件的回退由调用方根据返回错误在全新 QUIC 连接上执行，
/// 成功后再按 `UpdateProfile` → 主机信息/拓扑/流协商 → `PeerCapabilitiesExt` 的顺序收尾。
pub(crate) async fn perform_handshake(
    auth_state: &WebAuthRetryState,
    ctrl_send: &mut SendStream,
    ctrl_recv: &mut RecvStream,
    local_endpoint_id: &str,
    conn: &Connection,
) -> Result<SessionBootstrapSummary, HandshakeError> {
    let cfg = auth_state.config();
    let hello_bytes = encode_control_frame(&cfg.build_hello()).map_err(|e| e.to_string())?;
    ctrl_send
        .write_all(&hello_bytes)
        .await
        .map_err(|err| format!("发送 Hello 失败：{err}"))?;

    let (nonce, allowed_methods) = match read_handshake_control(ctrl_recv).await? {
        ControlMessage::AuthChallenge { nonce, methods } => (nonce, methods),
        ControlMessage::AuthResult {
            accepted: false,
            reason,
            ..
        } => {
            return Err(HandshakeError::new(
                reason.unwrap_or_else(|| "对端拒绝接入".to_owned()),
            ));
        }
        other => {
            return Err(HandshakeError::new(format!(
                "握手阶段收到非预期消息：{other:?}"
            )));
        }
    };

    let client_nonce = *uuid::Uuid::new_v4().as_bytes();
    let auth_resp = cfg.build_auth_response(&nonce, &allowed_methods, client_nonce)?;
    let attempted_method = match &auth_resp {
        ControlMessage::AuthResponse(proof) => proof.method,
        other => {
            return Err(HandshakeError::new(format!("构造鉴权响应失败：{other:?}")));
        }
    };
    let auth_bytes = encode_control_frame(&auth_resp).map_err(|e| e.to_string())?;
    ctrl_send
        .write_all(&auth_bytes)
        .await
        .map_err(|err| format!("发送鉴权响应失败：{err}"))?;

    let granted_mode: AccessMode = match read_handshake_control(ctrl_recv).await? {
        ControlMessage::AuthResult {
            accepted: true,
            granted_mode,
            ..
        } => granted_mode,
        ControlMessage::AuthResult {
            accepted: false,
            reason,
            ..
        } => {
            let fallback_method = auth_state.fallback_auth_method_after_failure(
                &allowed_methods,
                attempted_method,
                reason.as_deref(),
            );
            return Err(HandshakeError {
                message: reason.unwrap_or_else(|| "验证码或密码错误，对端拒绝认证".to_owned()),
                fallback_method,
                takeover_conflict: None,
            });
        }
        other => {
            return Err(HandshakeError::new(format!(
                "鉴权阶段收到非预期消息：{other:?}"
            )));
        }
    };

    // 用户确认同账号接管后，先发 SessionTakeoverRequest，再发 UpdateProfile（严格对齐 incoming_handshake）。
    if cfg.force_takeover {
        let takeover_bytes =
            encode_control_frame(&cfg.build_takeover_request()).map_err(|e| e.to_string())?;
        ctrl_send
            .write_all(&takeover_bytes)
            .await
            .map_err(|err| format!("发送接管请求失败：{err}"))?;
    }

    // 关键约束：鉴权通过后发送 `UpdateProfile`，确保被控端 `incoming_handshake` 精确匹配
    let profile_bytes =
        encode_control_frame(&cfg.build_initial_profile()).map_err(|e| e.to_string())?;
    ctrl_send
        .write_all(&profile_bytes)
        .await
        .map_err(|err| format!("发送流配置失败：{err}"))?;

    let mut displays = Vec::new();
    let mut remote_os = None;
    let mut remote_host_name = None;
    let mut remote_capabilities = None;
    let mut peer_ext = None;

    let negotiated = loop {
        let message = read_handshake_control(ctrl_recv).await?;
        if let ControlMessage::SessionTakeoverConflict(conflict) = message {
            return Err(HandshakeError::takeover_conflict(conflict));
        }
        if let Some(reason) = negotiation_rejection(&message) {
            return Err(HandshakeError::new(reason.to_owned()));
        }
        match message {
            ControlMessage::HostInfo {
                host_os,
                host_name,
                capabilities,
            } => {
                remote_os = Some(host_os);
                let trimmed = host_name.trim();
                if !trimmed.is_empty() {
                    remote_host_name = Some(trimmed.chars().take(64).collect());
                }
                remote_capabilities = Some(capabilities);
            }
            ControlMessage::PeerCapabilitiesExt {
                feature_bits,
                hw_encode,
                capture_backend,
            } => {
                peer_ext = Some(PeerCapabilitiesExtInfo {
                    feature_bits,
                    hw_encode,
                    capture_backend,
                });
            }
            ControlMessage::DisplayTopology(list) => displays = list,
            ControlMessage::NegotiateStream(negotiation) => break negotiation,
            ControlMessage::SessionClosing { reason } => {
                return Err(HandshakeError::new(format!("对端关闭协商：{reason}")));
            }
            _ => {}
        }
    };

    // 协商完成并进入主控制路由后，立即上报浏览器扩展特性位（`FEAT_WEBRTC_SIGNAL` 等）
    let ext_bytes =
        encode_control_frame(&cfg.build_peer_capabilities_ext()).map_err(|e| e.to_string())?;
    ctrl_send
        .write_all(&ext_bytes)
        .await
        .map_err(|err| format!("发送扩展能力声明失败：{err}"))?;

    let cursor_presentation_supported = cursor_negotiation_for_peer(peer_ext.as_ref());

    Ok(SessionBootstrapSummary {
        local_endpoint_id: local_endpoint_id.to_owned(),
        remote_endpoint_id: conn.remote_id().to_string(),
        granted_mode,
        remote_os,
        remote_host_name,
        remote_capabilities,
        peer_ext,
        cursor_presentation_supported,
        displays,
        negotiated,
    })
}
