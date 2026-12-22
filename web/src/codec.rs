//! `nndesk/1` 原生二进制线缆编解码、WebRTC DataChannel 分片/复用与增量 BLAKE3 引擎。
//!
//! 设计原因：彻底摒弃 OpenUU 旧版全量 JSON-FFI（大图/热路径反复 JSON 序列化 + Base64 膨胀）
//! 与 `file.arrayBuffer()` 全量读入内存导致 OOM 的缺陷：
//! - 热路径视频帧头（28B）、音频/鼠标 Datagram 与 64 KiB 文件分块全部走原生定长二进制 / `postcard`；
//! - `StreamingBlake3` 随 `file.stream().getReader()` 每 64 KiB 增量更新，内存占用恒定 O(1)；
//! - WebRTC DataChannel 9 字节头 15 KiB 分片/重组 100% 直接复用 `nndesk_protocol::webrtc_chunk`；
//! - `nndesk-bulk` 多路复用采用与 `@transport-net` (#23) 约定的 `[1B BulkChannelKind][4B BE stream_id]` + `encode_bulk_frame`。
//!
//! @author kongweiguang

use nndesk_domain::{
    AiPromptRole, LinkDiagReport, LinkDiagnosis, LocalEnvDiagnosis, PeerNetEnvSnapshot,
    ProxyRuleFlavor, TransferId, build_ai_troubleshoot_prompt, build_local_ai_troubleshoot_prompt,
    build_proxy_direct_rules, diagnose_link, diagnose_local_env,
};
use nndesk_protocol::{
    BulkChannelKind, BulkFrame, ControlMessage, DatagramPacket, FileBrowserFrame,
    FileTransferFrame, KeyState, MouseButton, NormalizedCoord, ReliableInputEvent,
    VideoFrameHeader, WebRtcChannelKind, WebRtcReassembler, decode_bulk_frame, encode_bulk_frame,
    encode_control_frame, split_webrtc_message, try_decode_control_frame_tolerant,
    xorshift64_payload,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 跨 WASM 边界时将 u64 编码为十进制字符串，避免 JS Number 丢失 64 位身份。
/// 反序列化同时接受字符串和数字，便于旧调用方及主机端测试平滑迁移。
pub mod u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            String(String),
            Number(u64),
        }

        match Repr::deserialize(deserializer)? {
            Repr::String(value) => value.parse().map_err(serde::de::Error::custom),
            Repr::Number(value) => Ok(value),
        }
    }
}

/// 浏览器流式文件传输默认分块大小（64 KiB），确保大文件上传/下载内存恒定 < 4 MiB。
pub const STREAMING_FILE_CHUNK_BYTES: usize = 64 * 1024;

/// WebRTC `nndesk-bulk` 复用前缀长度：`[1B BulkChannelKind][4B BE stream_id]`。
pub const WEBRTC_BULK_MUX_HEADER_LEN: usize = 5;

/// 供 JS 使用的定长视频帧头解析结果（避免任何 JSON 包装）。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ParsedVideoHeader {
    #[serde(with = "u64_decimal")]
    pub frame_seq: u64,
    #[serde(with = "u64_decimal")]
    pub capture_timestamp_us: u64,
    pub display_id: u16,
    pub codec: u8,
    pub flags: u8,
    pub payload_len: u32,
    pub encode_time_us: u32,
    pub header_len: usize,
}

impl From<VideoFrameHeader> for ParsedVideoHeader {
    /// 将协议层 28 字节 `VideoFrameHeader` 投影为含固定头长字段的跨语言结构。
    fn from(h: VideoFrameHeader) -> Self {
        Self {
            frame_seq: h.frame_seq,
            capture_timestamp_us: h.capture_timestamp_us,
            display_id: h.display_id,
            codec: h.codec,
            flags: h.flags,
            payload_len: h.payload_len,
            encode_time_us: h.encode_time_us,
            header_len: nndesk_protocol::VIDEO_FRAME_HEADER_SIZE,
        }
    }
}

/// 供前端无损流式计算大文件校验和的增量 BLAKE3 哈希器（单实例仅占数 KB 状态）。
pub struct StreamingBlake3 {
    hasher: blake3::Hasher,
    total_bytes: u64,
}

impl Default for StreamingBlake3 {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingBlake3 {
    /// 创建全新的增量 BLAKE3 哈希器。
    pub fn new() -> Self {
        Self {
            hasher: blake3::Hasher::new(),
            total_bytes: 0,
        }
    }

    /// 喂入单个分块（如 64 KiB），更新内部状态与累计字节数。
    pub fn update(&mut self, chunk: &[u8]) {
        self.hasher.update(chunk);
        self.total_bytes = self.total_bytes.saturating_add(chunk.len() as u64);
    }

    /// 返回当前已喂入的累计字节数。
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// 计算最终 32 字节摘要（可重复调用且不破坏内部状态，便于断点校验）。
    pub fn finalize_bytes(&self) -> [u8; 32] {
        *self.hasher.finalize().as_bytes()
    }

    /// 计算最终 64 字符小写十六进制摘要。
    pub fn finalize_hex(&self) -> String {
        hex::encode(self.finalize_bytes())
    }
}

/// 编码 `ControlMessage` 为 4 字节大端长度前缀 + `postcard` 线缆帧。
pub fn encode_control_message(msg: &ControlMessage) -> Result<Vec<u8>, String> {
    encode_control_frame(msg).map_err(|err| err.to_string())
}

/// 容错解码单条 4 字节长度前缀 + `postcard` 控制帧：遇到对端新版未知枚举返回 `Ok(None)` 不断连。
pub fn decode_control_frame_tolerant(bytes: &[u8]) -> Result<Option<ControlMessage>, String> {
    match try_decode_control_frame_tolerant(bytes).map_err(|err| err.to_string())? {
        Some((maybe_msg, consumed)) if consumed == bytes.len() => Ok(maybe_msg),
        Some((_, consumed)) => Err(format!(
            "控制帧存在尾随字节：已消费 {consumed}，总长 {}",
            bytes.len()
        )),
        None => Err("控制帧字节不完整".to_owned()),
    }
}

/// 解析 28 字节大端 `VideoFrameHeader`。
pub fn parse_video_header(bytes: &[u8]) -> Result<ParsedVideoHeader, String> {
    VideoFrameHeader::decode(bytes)
        .map(ParsedVideoHeader::from)
        .map_err(|err| err.to_string())
}

/// 构造高频鼠标移动 Plane 1 Datagram（11 字节定长紧凑二进制，零 serde）。
pub fn encode_mouse_move_datagram(
    seq: u32,
    display_id: u16,
    x_unit: f32,
    y_unit: f32,
) -> Result<Vec<u8>, String> {
    let coord = NormalizedCoord::from_unit_f32(x_unit, y_unit);
    DatagramPacket::MouseMove {
        seq,
        display_id,
        x_norm: coord.x,
        y_norm: coord.y,
    }
    .to_bytes()
    .map_err(|err| err.to_string())
}

/// 构造游戏相对位移 Plane 1 Datagram（9 字节定长紧凑二进制）。
pub fn encode_mouse_relative_datagram(seq: u32, dx: i16, dy: i16) -> Result<Vec<u8>, String> {
    DatagramPacket::MouseRelative { seq, dx, dy }
        .to_bytes()
        .map_err(|err| err.to_string())
}

/// 构造 Plane 1 RTT 探测包 `DatagramPacket::TelemetryPing`。
pub fn encode_telemetry_ping_datagram(seq: u64, client_ts_us: u64) -> Result<Vec<u8>, String> {
    DatagramPacket::TelemetryPing { seq, client_ts_us }
        .to_bytes()
        .map_err(|err| err.to_string())
}

/// 构造鼠标按键可靠事件控制帧（走 Plane 0，杜绝抬起丢失导致卡拖拽）。
pub fn encode_mouse_button_frame(
    button_code: u8,
    pressed: bool,
    display_id: u16,
    x_unit: f32,
    y_unit: f32,
) -> Result<Vec<u8>, String> {
    let button = match button_code {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        2 => MouseButton::Right,
        3 => MouseButton::Back,
        4 => MouseButton::Forward,
        _ => MouseButton::Left,
    };
    let msg = ControlMessage::InputReliable(ReliableInputEvent::MouseButton {
        button,
        state: if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        },
        display_id,
        pos: Some(NormalizedCoord::from_unit_f32(x_unit, y_unit)),
    });
    encode_control_message(&msg)
}

/// 构造滚轮/触控惯性滚动可靠事件控制帧（`high_resolution = true` 时按 `1/120` 微步直达远端）。
pub fn encode_mouse_wheel_frame(
    delta_x: i16,
    delta_y: i16,
    high_resolution: bool,
) -> Result<Vec<u8>, String> {
    let msg = ControlMessage::InputReliable(ReliableInputEvent::MouseWheel {
        delta_x,
        delta_y,
        high_resolution,
    });
    encode_control_message(&msg)
}

/// 构造中文 IME `compositionend` 整句 Unicode 文本提交控制帧。
pub fn encode_unicode_text_frame(text: String) -> Result<Vec<u8>, String> {
    let msg = ControlMessage::InputReliable(ReliableInputEvent::UnicodeText { text });
    encode_control_message(&msg)
}

/// 构造 `ReleaseAllModifiers` 防卡键控制帧。
pub fn encode_release_all_modifiers_frame() -> Result<Vec<u8>, String> {
    encode_control_message(&ControlMessage::InputReliable(
        ReliableInputEvent::ReleaseAllModifiers,
    ))
}

/// 构造 Plane 0 控制面 `ControlMessage::Pong` 心跳回执帧，配合被控端 `WebRtcHostBridge` 精准测算 P2P RTT 与抖动。
pub fn encode_pong_frame(seq: u64, client_ts_us: u64, host_rx_us: u64) -> Result<Vec<u8>, String> {
    encode_control_message(&ControlMessage::Pong {
        seq,
        client_ts_us,
        host_rx_us,
    })
}

/// 构造带 `xorshift64` 抗压缩伪随机填充的无感诊断请求 `DiagProbeRequest`。
pub fn encode_diag_probe_request(
    probe_id: u64,
    client_send_us: u64,
    uplink_bytes: usize,
    echo_bytes: u32,
) -> Result<Vec<u8>, String> {
    let uplink_payload = xorshift64_payload(probe_id ^ 0x51A7_E9C3_1029_3847, uplink_bytes);
    encode_control_message(&ControlMessage::DiagProbeRequest {
        probe_id,
        client_send_us,
        echo_bytes,
        uplink_payload,
    })
}

/// 编码 WebRTC `nndesk-bulk` 多路复用载荷：`[1B BulkChannelKind][4B BE stream_id]` + `encode_bulk_frame`。
///
/// 设计原因：单条 WebRTC `nndesk-bulk` DataChannel 需同时承载文件传输与文件浏览子流，
/// 与 `@transport-net` (#23) 约定浏览器使用奇数 `stream_id`、被控端使用偶数 `stream_id`，彻底避免碰撞。
pub fn encode_webrtc_bulk_mux(
    kind: BulkChannelKind,
    stream_id: u32,
    frame: &BulkFrame,
) -> Result<Vec<u8>, String> {
    let framed = encode_bulk_frame(frame).map_err(|err| err.to_string())?;
    let mut out = Vec::with_capacity(WEBRTC_BULK_MUX_HEADER_LEN + framed.len());
    out.push(kind as u8);
    out.extend_from_slice(&stream_id.to_be_bytes());
    out.extend_from_slice(&framed);
    Ok(out)
}

/// 解码 WebRTC `nndesk-bulk` 多路复用载荷，返回 `(BulkChannelKind, stream_id, BulkFrame)`。
pub fn decode_webrtc_bulk_mux(bytes: &[u8]) -> Result<(BulkChannelKind, u32, BulkFrame), String> {
    if bytes.len() < WEBRTC_BULK_MUX_HEADER_LEN {
        return Err("WebRTC bulk 复用头不足 5 字节".to_owned());
    }
    let kind = BulkChannelKind::from_byte(bytes[0]).map_err(|err| err.to_string())?;
    let stream_id = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let frame =
        decode_bulk_frame(&bytes[WEBRTC_BULK_MUX_HEADER_LEN..]).map_err(|err| err.to_string())?;
    Ok((kind, stream_id, frame))
}

/// 便捷构造单个 64 KiB 文件上传分块 `BulkFrame::FileTransfer(FileTransferFrame::Chunk)` 线缆帧。
pub fn encode_file_chunk_bulk_frame(
    transfer_id_str: &str,
    offset: u64,
    data: &[u8],
) -> Result<Vec<u8>, String> {
    let id = parse_transfer_id(transfer_id_str)?;
    let frame = BulkFrame::FileTransfer(FileTransferFrame::Chunk {
        transfer_id: id,
        offset,
        data: data.to_vec(),
    });
    encode_bulk_frame(&frame).map_err(|err| err.to_string())
}

/// 便捷构造文件上传 `Offer` 帧（流式上传传 `[0u8; 32]` 占位，在 `Complete` 时提交真实增量 BLAKE3）。
pub fn encode_file_offer_bulk_frame(
    transfer_id_str: &str,
    file_name: String,
    remote_path: String,
    total_bytes: u64,
    chunk_size: u32,
    blake3_hex: &str,
) -> Result<Vec<u8>, String> {
    let id = parse_transfer_id(transfer_id_str)?;
    let blake3_hash = parse_optional_blake3_hex(blake3_hex)?;
    let frame = BulkFrame::FileTransfer(FileTransferFrame::Offer {
        transfer_id: id,
        file_name,
        remote_path,
        total_bytes,
        chunk_size,
        blake3_hash,
    });
    encode_bulk_frame(&frame).map_err(|err| err.to_string())
}

/// 便捷构造文件传输 `Complete` 帧（附带流式增量算出的 32 字节 BLAKE3 校验摘要）。
pub fn encode_file_complete_bulk_frame(
    transfer_id_str: &str,
    blake3_hex: &str,
) -> Result<Vec<u8>, String> {
    let id = parse_transfer_id(transfer_id_str)?;
    let blake3_hash = parse_optional_blake3_hex(blake3_hex)?;
    let frame = BulkFrame::FileTransfer(FileTransferFrame::Complete {
        transfer_id: id,
        blake3_hash,
    });
    encode_bulk_frame(&frame).map_err(|err| err.to_string())
}

/// 便捷构造文件传输 `Accept` / `Ack` / `Reject` / `Cancel` / `DownloadRequest` 线缆帧。
pub fn encode_file_transfer_ctrl_frame(frame: FileTransferFrame) -> Result<Vec<u8>, String> {
    encode_bulk_frame(&BulkFrame::FileTransfer(frame)).map_err(|err| err.to_string())
}

/// 便捷构造远端文件浏览器请求帧（`ListRoots` / `ListDir` / `CreateDir`）。
pub fn encode_file_browser_bulk_frame(frame: FileBrowserFrame) -> Result<Vec<u8>, String> {
    encode_bulk_frame(&BulkFrame::FileBrowser(frame)).map_err(|err| err.to_string())
}

/// 解析 UUID 字符串为 `TransferId`。
pub fn parse_transfer_id(raw: &str) -> Result<TransferId, String> {
    let uuid =
        Uuid::parse_str(raw.trim()).map_err(|err| format!("无效 transfer_id UUID：{err}"))?;
    Ok(TransferId(uuid))
}

/// 解析 64 字符十六进制 BLAKE3 摘要；空串按全零占位符处理（供流式 `Offer` 使用）。
pub fn parse_optional_blake3_hex(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok([0u8; 32]);
    }
    let bytes = hex::decode(trimmed).map_err(|err| format!("无效 BLAKE3 十六进制：{err}"))?;
    bytes
        .try_into()
        .map_err(|_| "BLAKE3 摘要长度必须为 32 字节".to_owned())
}

/// 使用领域层 8 分支白话归因树评估链路诊断报告，并同步生成代理规则与双角色 AI 排障提示词。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebDiagnosisBundle {
    pub diagnosis: LinkDiagnosis,
    pub clash_rules: String,
    pub surge_rules: String,
    pub sing_box_rules: String,
    pub ai_prompt_agent: String,
    pub ai_prompt_chat: String,
}

/// 基于 `LinkDiagReport` 与服务器/中继列表一次性生成完整白话诊断与排障包，供 Web 网络详情浮层展示。
pub fn evaluate_web_diagnosis(report: &LinkDiagReport, endpoints: &[String]) -> WebDiagnosisBundle {
    let diagnosis = diagnose_link(report);
    let clash_rules = build_proxy_direct_rules(ProxyRuleFlavor::ClashMihomo, endpoints);
    let surge_rules = build_proxy_direct_rules(ProxyRuleFlavor::Surge, endpoints);
    let sing_box_rules = build_proxy_direct_rules(ProxyRuleFlavor::SingBox, endpoints);
    let ai_prompt_agent = build_ai_troubleshoot_prompt(
        AiPromptRole::Agent,
        report,
        &diagnosis,
        endpoints,
        "Web 浏览器",
    );
    let ai_prompt_chat = build_ai_troubleshoot_prompt(
        AiPromptRole::Chat,
        report,
        &diagnosis,
        endpoints,
        "Web 浏览器",
    );
    WebDiagnosisBundle {
        diagnosis,
        clash_rules,
        surge_rules,
        sing_box_rules,
        ai_prompt_agent,
        ai_prompt_chat,
    }
}

/// 浏览器单机网络预检包（未连接远端被控主机时使用领域层单机真值，零伪造对端结论）。
#[derive(Clone, Debug, Serialize)]
pub struct WebLocalDiagnosisBundle {
    pub diagnosis: LocalEnvDiagnosis,
    pub clash_rules: String,
    pub surge_rules: String,
    pub sing_box_rules: String,
    pub ai_prompt_agent: String,
    pub ai_prompt_chat: String,
}

/// 基于本机网络快照与探测态生成单机预检结论与单端 AI 排障提示词，严禁套用双端 `diagnose_link` 伪造对端故障。
pub fn evaluate_web_local_diagnosis(
    env: &PeerNetEnvSnapshot,
    probed: bool,
    endpoints: &[String],
) -> WebLocalDiagnosisBundle {
    let diagnosis = diagnose_local_env(env, probed);
    let clash_rules = build_proxy_direct_rules(ProxyRuleFlavor::ClashMihomo, endpoints);
    let surge_rules = build_proxy_direct_rules(ProxyRuleFlavor::Surge, endpoints);
    let sing_box_rules = build_proxy_direct_rules(ProxyRuleFlavor::SingBox, endpoints);
    let ai_prompt_agent = build_local_ai_troubleshoot_prompt(
        AiPromptRole::Agent,
        env,
        &diagnosis,
        endpoints,
        "Web 浏览器",
    );
    let ai_prompt_chat = build_local_ai_troubleshoot_prompt(
        AiPromptRole::Chat,
        env,
        &diagnosis,
        endpoints,
        "Web 浏览器",
    );
    WebLocalDiagnosisBundle {
        diagnosis,
        clash_rules,
        surge_rules,
        sing_box_rules,
        ai_prompt_agent,
        ai_prompt_chat,
    }
}

/// 浏览器本地环境快照构造函数（浏览器沙箱不直接接触网卡/TUN，固定标注为 Web 环境）。
pub fn default_browser_net_env() -> PeerNetEnvSnapshot {
    PeerNetEnvSnapshot {
        nat_kind: nndesk_domain::NatTopologyKind::Unknown,
        has_global_ipv6: false,
        tun_interface: None,
        proxy_detected: false,
        hw_encode: false,
        capture_backend: "browser".to_owned(),
        missing_permissions: Vec::new(),
    }
}

/// 直接透传 `nndesk-protocol` 的 9 字节头 15 KiB WebRTC DataChannel 分片纯函数。
pub fn split_dc_chunks(kind_byte: u8, msg_id: u32, payload: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let kind = WebRtcChannelKind::from_u8(kind_byte).map_err(|err| err.to_string())?;
    split_webrtc_message(kind, msg_id, payload).map_err(|err| err.to_string())
}

/// 单次喂入分片后的重组步进结果：附带可能拼齐的消息及本次新淘汰的残缺消息增量。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReassembleStep {
    pub completed: Option<(u8, Vec<u8>)>,
    pub dropped_delta: u64,
}

/// 包装 `WebRtcReassembler`，暴露单条消息重组与丢片计数增量，供浏览器视频通道断链锁 P 帧使用。
pub struct WebDcReassembler {
    inner: WebRtcReassembler,
}

impl Default for WebDcReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl WebDcReassembler {
    /// 创建默认容量（64 挂起消息 / 64 MiB）的 DataChannel 分片重组器。
    pub fn new() -> Self {
        Self {
            inner: WebRtcReassembler::default(),
        }
    }

    /// 喂入一个分片；返回拼齐结果与本次调用新产生的丢弃计数。
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<ReassembleStep, String> {
        let before = self.inner.dropped_messages();
        let res = self.inner.push(chunk).map_err(|err| err.to_string())?;
        let dropped_delta = self.inner.dropped_messages().saturating_sub(before);
        Ok(ReassembleStep {
            completed: res.map(|(k, data)| (k as u8, data)),
            dropped_delta,
        })
    }

    /// 清空全部挂起分片（ICE 回退中继时调用）。
    pub fn reset(&mut self) {
        self.inner.reset();
    }
}
