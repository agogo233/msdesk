//! 浏览器端 `iroh` WebSocket 中继 QUIC 四平面会话（`nndesk/1` Plane 0~3）。
//!
//! 握手序列实现见 `session_handshake.rs`；本模块负责端点绑定、后台控制/Datagram/视频泵
//! 以及 Plane 3 64 KiB 流式批量双向子流（`NnDeskBulkStream`）。
//!
//! @author kongweiguang

use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;

use bytes::Bytes;
use iroh::endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, VarInt, presets};
use iroh::{
    Endpoint, EndpointAddr, PublicKey, RelayConfig, RelayMap, RelayMode, RelayUrl, TransportAddr,
};
use js_sys::{Array, Function, Uint8Array};
use nndesk_protocol::{
    BulkChannelKind, DatagramPacket, MAX_BULK_FRAME_BYTES, MAX_CONTROL_FRAME_BYTES, PROTOCOL_ALPN,
    VIDEO_FRAME_HEADER_SIZE, VideoFrameHeader, try_decode_control_frame_tolerant,
};
use tokio::sync::{Mutex, mpsc};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::control_projection::control_message_to_js;
use crate::quic_crypto;
use crate::session_auth::WebConnectConfig;
use crate::session_dial::{DialAbort, dial_and_handshake};
use crate::session_handshake::read_length_prefixed_frame;
use crate::ticket::{generate_secret_key_hex, secret_key_from_hex};
use crate::video_epoch_gate::{VideoEpochGate, VideoStreamPrefixOutcome};

/// 浏览器本地持久化 Ed25519 私钥的 `localStorage` 键名（供 WASM 导出清理函数与加载共享）。
pub const IDENTITY_KEY_STORAGE: &str = "nndesk_web_ed25519_sk_v1";

/// 清除浏览器本地持久化的 Ed25519 私钥，使下次连接或登录生成全新节点身份。
pub fn clear_browser_secret_hex() {
    if let Some(storage) = web_sys::window()
        .and_then(|w| w.local_storage().ok())
        .flatten()
    {
        let _ = storage.remove_item(IDENTITY_KEY_STORAGE);
    }
}

/// 从浏览器 `localStorage` 加载或首次生成并持久化 32 字节 Ed25519 私钥（64 位十六进制）。
///
/// 约束：隐私模式下 `localStorage` 可能抛安全异常，降级为当前页面生命周期内的临时密钥而不阻断连接。
pub fn load_or_create_browser_secret_hex() -> String {
    if let Some(storage) = web_sys::window()
        .and_then(|w| w.local_storage().ok())
        .flatten()
    {
        if let Ok(Some(saved)) = storage.get_item(IDENTITY_KEY_STORAGE)
            && secret_key_from_hex(&saved).is_ok()
        {
            return saved.trim().to_owned();
        }
        let fresh = generate_secret_key_hex();
        let _ = storage.set_item(IDENTITY_KEY_STORAGE, &fresh);
        return fresh;
    }
    generate_secret_key_hex()
}

/// 判断当前浏览器页面是否处于 `https:` 安全上下文（用于剔除必被 Mixed Content 拦截的非环回 `http://` 中继）。
fn is_https_page() -> bool {
    web_sys::window()
        .and_then(|w| w.location().protocol().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https:"))
}

/// 判断中继主机名是否属于环回地址（Chromium 允许在 `https:` 下连接本地环回 WebSocket）。
fn is_loopback_relay_host(url: &RelayUrl) -> bool {
    matches!(
        url.host_str().map(|h| h.trim_matches(['[', ']'])),
        Some("localhost" | "127.0.0.1" | "::1")
    )
}

/// 将任意错误文本转为 `JsValue`。
pub(crate) fn js_err(msg: impl Into<String>) -> JsValue {
    JsValue::from_str(&msg.into())
}

/// 向 JS 回调上报会话状态变迁。
pub(crate) fn emit_status(cb: &Function, state: &str, detail: &str) {
    let _ = cb.call2(
        &JsValue::NULL,
        &JsValue::from_str(state),
        &JsValue::from_str(detail),
    );
}

/// Plane 3 批量双向子流句柄：支持 JS 按 `64 KiB` 逐块读写 `BulkFrame`，绝不把整文件缓存在内存。
#[wasm_bindgen]
pub struct NnDeskBulkStream {
    send: Arc<Mutex<Option<SendStream>>>,
    recv: Arc<Mutex<Option<RecvStream>>>,
}

#[wasm_bindgen]
impl NnDeskBulkStream {
    /// 异步写入一条已编码的 `BulkFrame`（带 4 字节大端长度前缀）并自然遵循 QUIC 流控背压。
    pub async fn send_frame(&self, framed_bytes: Uint8Array) -> Result<(), JsValue> {
        let data = framed_bytes.to_vec();
        let mut guard = self.send.lock().await;
        let send = guard.as_mut().ok_or_else(|| js_err("批量发送流已关闭"))?;
        send.write_all(&data)
            .await
            .map_err(|err| js_err(format!("写入批量帧失败：{err}")))
    }

    /// 异步读取下一条 `BulkFrame` 原始线缆字节；流正常结束返回 `undefined`。
    pub async fn recv_frame(&self) -> Result<JsValue, JsValue> {
        let mut guard = self.recv.lock().await;
        let Some(recv) = guard.as_mut() else {
            return Ok(JsValue::UNDEFINED);
        };
        match read_length_prefixed_frame(recv, MAX_BULK_FRAME_BYTES).await {
            Ok(Some(framed)) => Ok(Uint8Array::from(framed.as_slice()).into()),
            Ok(None) => Ok(JsValue::UNDEFINED),
            Err(err) => Err(js_err(err)),
        }
    }

    /// 优雅结束发送半流，通知对端本次批量子流数据已发送完毕。
    pub async fn finish(&self) {
        let mut guard = self.send.lock().await;
        if let Some(mut send) = guard.take() {
            let _ = send.finish();
        }
    }
}

/// 后台四平面事件回调聚合结构，避免跨函数传递冗长参数列表。
struct SessionCallbacks {
    on_control: Function,
    on_video: Function,
    on_datagram: Function,
    on_status: Function,
}

/// 浏览器 `iroh` QUIC 四平面主会话句柄。
#[wasm_bindgen]
pub struct NnDeskIrohSession {
    endpoint: Option<Endpoint>,
    conn: Option<Connection>,
    ctrl_tx: mpsc::UnboundedSender<Vec<u8>>,
    bootstrap_json: String,
    local_endpoint_id: String,
}

#[wasm_bindgen]
impl NnDeskIrohSession {
    /// 连接远端被控端并完成握手与流协商，同时拉起四平面后台读取循环。
    ///
    /// 可选取消信号覆盖绑定、拨号和握手，旧版 JS 不传该参数时仍正常连接。
    /// 自动推断的 6 位凭据最多回退一次；主机失败会关闭连接，因此重试必须新建 QUIC 连接，
    /// 且第二次尝试使用显式 `unattended`，防止显式 PIN 或错误凭据触发循环重试。
    pub async fn connect(
        config_json: String,
        on_control: Function,
        on_video: Function,
        on_datagram: Function,
        on_status: Function,
        signal: Option<web_sys::AbortSignal>,
    ) -> Result<NnDeskIrohSession, JsValue> {
        let abort = DialAbort::new(signal)?;
        let cfg: WebConnectConfig = serde_json::from_str(&config_json)
            .map_err(|err| js_err(format!("连接配置 JSON 无效：{err}")))?;

        let secret_hex = if cfg.secret_key_hex.trim().is_empty() {
            load_or_create_browser_secret_hex()
        } else {
            cfg.secret_key_hex.trim().to_owned()
        };
        let secret = secret_key_from_hex(&secret_hex).map_err(js_err)?;
        let local_endpoint_id = secret.public().to_string();

        let target_pk = PublicKey::from_str(cfg.endpoint_id.trim())
            .map_err(|err| js_err(format!("目标 EndpointId 无效：{err}")))?;

        let https_page = is_https_page();
        let mut parsed_relays: Vec<RelayUrl> = Vec::new();
        for raw in &cfg.relay_urls {
            if let Ok(url) = RelayUrl::from_str(raw.trim())
                && (!https_page || url.scheme() == "https" || is_loopback_relay_host(&url))
                && !parsed_relays.contains(&url)
            {
                parsed_relays.push(url);
            }
        }

        let quic_cfg = QuicTransportConfig::builder()
            .initial_mtu(1200)
            .min_mtu(1200)
            .stream_receive_window(VarInt::from_u32(2 * 1024 * 1024))
            .receive_window(VarInt::from_u32(4 * 1024 * 1024))
            .send_window(2 * 1024 * 1024)
            .build();

        let builder = if !parsed_relays.is_empty() {
            let cfgs: Vec<RelayConfig> = parsed_relays
                .iter()
                .cloned()
                .map(|url| RelayConfig::new(url, None))
                .collect();
            Endpoint::builder(presets::Empty)
                .clear_address_lookup()
                .relay_mode(RelayMode::Custom(RelayMap::from_iter(cfgs)))
        } else {
            Endpoint::builder(presets::Empty).relay_mode(RelayMode::Default)
        };

        emit_status(
            &on_status,
            "connecting_relay",
            "正在通过加密中继寻址远端主机...",
        );

        let builder = builder
            .crypto_provider(Arc::new(quic_crypto::provider()))
            .secret_key(secret)
            .alpns(vec![PROTOCOL_ALPN.to_vec()])
            .transport_config(quic_cfg);
        let endpoint = abort
            .run(async {
                builder
                    .bind()
                    .await
                    .map_err(|err| js_err(format!("初始化浏览器 QUIC 端点失败：{err:#}")))
            })
            .await?;

        let addrs: Vec<TransportAddr> = parsed_relays
            .into_iter()
            .map(TransportAddr::Relay)
            .collect();
        let target_addr = EndpointAddr::from_parts(target_pk, addrs);

        let handshake =
            dial_and_handshake(&endpoint, target_addr, cfg, &local_endpoint_id, &on_status);
        let (conn, ctrl_send, ctrl_recv, bootstrap) = match abort.run(handshake).await {
            Ok(session) => session,
            Err(err) => {
                endpoint.close().await;
                return Err(err);
            }
        };
        drop(abort);

        let bootstrap_json = serde_json::to_string(&bootstrap).unwrap_or_else(|_| "{}".to_owned());
        let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        spawn_background_pumps(
            conn.clone(),
            ctrl_send,
            ctrl_recv,
            ctrl_rx,
            SessionCallbacks {
                on_control,
                on_video,
                on_datagram,
                on_status: on_status.clone(),
            },
        );

        emit_status(
            &on_status,
            "iroh_connected",
            "加密中继隧道已就绪，后台竞速 WebRTC P2P 直连...",
        );

        Ok(NnDeskIrohSession {
            endpoint: Some(endpoint),
            conn: Some(conn),
            ctrl_tx,
            bootstrap_json,
            local_endpoint_id,
        })
    }

    /// 返回握手协商结果的 JSON 摘要（显示器拓扑、协商画质、主机信息与扩展能力）。
    pub fn bootstrap_json(&self) -> String {
        self.bootstrap_json.clone()
    }

    /// 返回当前浏览器节点的 `EndpointId`。
    pub fn local_endpoint_id(&self) -> String {
        self.local_endpoint_id.clone()
    }

    /// 发送一条已编码的 Plane 0 控制帧（4B 长度前缀 + postcard 字节）。
    pub fn send_control_bytes(&self, framed: &[u8]) -> Result<(), JsValue> {
        self.ctrl_tx
            .send(framed.to_vec())
            .map_err(|_| js_err("Plane 0 控制通道已关闭"))
    }

    /// 发送一条已编码的 Plane 1 QUIC Datagram（鼠标移动 / RTT 探测）。
    pub fn send_datagram_bytes(&self, packet: &[u8]) -> Result<(), JsValue> {
        let Some(conn) = &self.conn else {
            return Err(js_err("会话已关闭"));
        };
        conn.send_datagram(Bytes::copy_from_slice(packet))
            .map_err(|err| js_err(format!("发送 Plane 1 Datagram 失败：{err}")))
    }

    /// 打开一条 Plane 3 批量双向子流（写入首字节 `BulkChannelKind`：1=FileTransfer / 4=FileBrowser）。
    pub async fn open_bulk_stream(&self, channel_kind: u8) -> Result<NnDeskBulkStream, JsValue> {
        let kind = BulkChannelKind::from_byte(channel_kind).map_err(|e| js_err(e.to_string()))?;
        let Some(conn) = &self.conn else {
            return Err(js_err("会话已关闭"));
        };
        let (mut send, recv) = conn
            .open_bi()
            .await
            .map_err(|err| js_err(format!("打开 Plane 3 批量流失败：{err}")))?;
        send.write_all(&[kind as u8])
            .await
            .map_err(|err| js_err(format!("写入 Plane 3 子通道标签失败：{err}")))?;
        Ok(NnDeskBulkStream {
            send: Arc::new(Mutex::new(Some(send))),
            recv: Arc::new(Mutex::new(Some(recv))),
        })
    }

    /// 关闭当前 QUIC 会话与底层端点，释放全部后台协程与中继连接。
    pub fn close(&mut self) {
        if let Some(conn) = self.conn.take() {
            conn.close(VarInt::from_u32(0), b"nndesk web closed");
        }
        if let Some(ep) = self.endpoint.take() {
            spawn_local(async move {
                ep.close().await;
            });
        }
    }
}

/// 启动 Plane 0 控制收发、Plane 1 Datagram 接收与 Plane 2 视频 GoP Uni-Stream 接收四个后台任务。
fn spawn_background_pumps(
    conn: Connection,
    mut ctrl_send: SendStream,
    mut ctrl_recv: RecvStream,
    mut ctrl_rx: mpsc::UnboundedReceiver<Vec<u8>>,
    callbacks: SessionCallbacks,
) {
    let SessionCallbacks {
        on_control,
        on_video,
        on_datagram,
        on_status,
    } = callbacks;
    spawn_local(async move {
        while let Some(framed) = ctrl_rx.recv().await {
            if ctrl_send.write_all(&framed).await.is_err() {
                break;
            }
        }
    });

    spawn_local(async move {
        loop {
            match read_length_prefixed_frame(&mut ctrl_recv, MAX_CONTROL_FRAME_BYTES).await {
                Ok(Some(framed)) => {
                    if let Ok(Some((Some(msg), _))) = try_decode_control_frame_tolerant(&framed)
                        && let Ok(js_msg) = control_message_to_js(&msg)
                    {
                        let raw = Uint8Array::from(framed.as_slice());
                        let _ = on_control.call2(&JsValue::NULL, &js_msg, &raw.into());
                    }
                }
                Ok(None) => {
                    emit_status(&on_status, "disconnected", "远端已关闭会话");
                    break;
                }
                Err(err) => {
                    emit_status(&on_status, "disconnected", &err);
                    break;
                }
            }
        }
    });

    let conn_dg = conn.clone();
    spawn_local(async move {
        while let Ok(raw) = conn_dg.read_datagram().await {
            if DatagramPacket::decode(&raw).is_ok() {
                let arr = Uint8Array::from(raw.as_ref());
                let _ = on_datagram.call1(&JsValue::NULL, &arr.into());
            }
        }
    });

    let on_vid_cb = Arc::new(on_video);
    let epoch_gate = Rc::new(RefCell::new(VideoEpochGate::new()));
    spawn_local(async move {
        while let Ok(mut stream) = conn.accept_uni().await {
            let vid_cb = Arc::clone(&on_vid_cb);
            let gate = Rc::clone(&epoch_gate);
            spawn_local(async move {
                let mut hdr_buf = [0u8; VIDEO_FRAME_HEADER_SIZE];
                if stream.read_exact(&mut hdr_buf).await.is_err() {
                    return;
                }
                let mut stream_gen = gate.borrow().current();
                let mut have_header = match gate.borrow_mut().on_stream_first_block(&hdr_buf) {
                    VideoStreamPrefixOutcome::AcceptedEpoch(next_gen) => {
                        stream_gen = next_gen;
                        false
                    }
                    VideoStreamPrefixOutcome::DropStaleEpoch => return,
                    VideoStreamPrefixOutcome::NotEpochPrefix => true,
                };
                loop {
                    if !gate.borrow().is_current(stream_gen) {
                        break;
                    }
                    if !have_header && stream.read_exact(&mut hdr_buf).await.is_err() {
                        break;
                    }
                    have_header = false;
                    let Ok(header) = VideoFrameHeader::decode(&hdr_buf) else {
                        break;
                    };
                    // 读取载荷前后双检路由代际，既省去旧流内存分配也避免慢尾帧覆盖新路径画面。
                    if !gate.borrow().is_current(stream_gen) {
                        break;
                    }
                    let mut payload = vec![0u8; header.payload_len as usize];
                    if header.payload_len > 0 && stream.read_exact(&mut payload).await.is_err() {
                        break;
                    }
                    if !gate.borrow().is_current(stream_gen) {
                        break;
                    }
                    let args = Array::new();
                    // 帧序号和采集时间戳跨 JS 时保持十进制字符串，避免 u64 精度丢失。
                    args.push(&JsValue::from_str(&header.frame_seq.to_string()));
                    args.push(&JsValue::from_str(&header.capture_timestamp_us.to_string()));
                    args.push(&JsValue::from(header.display_id));
                    args.push(&JsValue::from(header.codec));
                    args.push(&JsValue::from(header.flags));
                    args.push(&JsValue::from(header.encode_time_us));
                    args.push(&Uint8Array::from(payload.as_slice()).into());
                    let _ = vid_cb.apply(&JsValue::NULL, &args);
                }
            });
        }
    });
}
