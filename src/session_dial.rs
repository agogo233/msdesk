//! 浏览器建连期间的取消与握手重试。仅成功的连接会把端点交给长期会话。
//!
//! @author kongweiguang

use std::rc::Rc;

use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointAddr};
use js_sys::Function;
use nndesk_protocol::PROTOCOL_ALPN;
use tokio::sync::Notify;
use wasm_bindgen::prelude::*;
use web_sys::AbortSignal;

use crate::session::{emit_status, js_err};
use crate::session_auth::{
    STREAM_TAG_CONTROL, SessionBootstrapSummary, WebAuthRetryState, WebConnectConfig,
    takeover_conflict_to_js,
};
use crate::session_handshake::{HandshakeError, perform_handshake};

/// 绑定与握手串行共用一个唤醒槽。只在建连期间订阅，不覆盖页面已有的 onabort。
pub(super) struct DialAbort {
    cancelled: Rc<Notify>,
    listener: Option<(AbortSignal, Closure<dyn FnMut()>)>,
}

impl DialAbort {
    /// 兼容未传信号的旧调用方；已取消时连端点都不创建。
    pub(super) fn new(signal: Option<AbortSignal>) -> Result<Self, JsValue> {
        let cancelled = Rc::new(Notify::new());
        let listener = if let Some(signal) = signal {
            if signal.aborted() {
                return Err(js_err("连接已取消"));
            }
            let wake = Rc::clone(&cancelled);
            let callback = Closure::<dyn FnMut()>::new(move || wake.notify_one());
            signal.add_event_listener_with_callback("abort", callback.as_ref().unchecked_ref())?;
            Some((signal, callback))
        } else {
            None
        };
        Ok(Self {
            cancelled,
            listener,
        })
    }

    /// 取消与响应同时就绪时先取消；丢弃整个拨号 future 也会停止其中的握手重试。
    pub(super) async fn run<T>(
        &self,
        operation: impl Future<Output = Result<T, JsValue>>,
    ) -> Result<T, JsValue> {
        tokio::select! {
            biased;
            _ = self.cancelled.notified() => Err(js_err("连接已取消")),
            result = operation => result,
        }
    }
}

impl Drop for DialAbort {
    /// 所有提前返回与成功路径都要解除 JS 回调，避免信号持有已释放的 WASM 闭包。
    fn drop(&mut self) {
        if let Some((signal, callback)) = &self.listener {
            let _ = signal
                .remove_event_listener_with_callback("abort", callback.as_ref().unchecked_ref());
        }
    }
}

/// 每次重试创建独立 QUIC 连接；端点由外层统一关闭，取消时不会再进入凭据回退。
pub(super) async fn dial_and_handshake(
    endpoint: &Endpoint,
    target_addr: EndpointAddr,
    cfg: WebConnectConfig,
    local_endpoint_id: &str,
    on_status: &Function,
) -> Result<(Connection, SendStream, RecvStream, SessionBootstrapSummary), JsValue> {
    let mut auth_state = WebAuthRetryState::new(cfg);
    loop {
        let conn = match endpoint.connect(target_addr.clone(), PROTOCOL_ALPN).await {
            Ok(conn) => conn,
            Err(err) => {
                return Err(js_err(format!("连接远端主机失败：{err:#}")));
            }
        };

        emit_status(
            on_status,
            "authenticating",
            "隧道已建立，正在执行挑战响应鉴权...",
        );

        let attempt: Result<(SendStream, RecvStream, SessionBootstrapSummary), HandshakeError> =
            async {
                let (mut ctrl_send, mut ctrl_recv) = conn
                    .open_bi()
                    .await
                    .map_err(|err| format!("打开 Plane 0 控制流失败：{err}"))?;
                ctrl_send
                    .write_all(&[STREAM_TAG_CONTROL])
                    .await
                    .map_err(|err| format!("写入 Plane 0 路由标签失败：{err}"))?;
                let bootstrap = perform_handshake(
                    &auth_state,
                    &mut ctrl_send,
                    &mut ctrl_recv,
                    local_endpoint_id,
                    &conn,
                )
                .await?;
                Ok((ctrl_send, ctrl_recv, bootstrap))
            }
            .await;

        match attempt {
            Ok((ctrl_send, ctrl_recv, bootstrap)) => {
                return Ok((conn, ctrl_send, ctrl_recv, bootstrap));
            }
            Err(err) => {
                conn.close(VarInt::from_u32(1), b"handshake_failed");
                if let Some(conflict) = err.takeover_conflict {
                    return Err(takeover_conflict_to_js(&conflict));
                }
                if auth_state.retry_with_fallback(err.fallback_method) {
                    // 与 Desktop 一致：旧连接已经被主机关闭，只能携带同一凭据发起全新握手。
                    continue;
                }
                return Err(js_err(err.message));
            }
        }
    }
}
