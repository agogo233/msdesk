//! 远控会话实时遥测聚合（真实路径、同子网本机出口 IP、一阶差分抖动、上行码率与被控端硬编状态）及服务接管回执识别。
//!
//! @author kongweiguang

use std::sync::{Arc, atomic::Ordering};

use nndesk_application::ports::transport::{PeerConnectionStats, PeerTransport, TransportEndpoint};
use nndesk_domain::{SessionGeneration, TelemetrySnapshot, VideoCodecKind};
use nndesk_protocol::{SystemControlKind, compute_frame_delay_ms};

use crate::session::MobileRemoteSession;

/// 判定一条 `SystemControlAck` 是否表示被控端即将退出桌面进程并由高权限系统服务接管托管。
pub fn is_service_takeover_ack(
    action: SystemControlKind,
    accepted: bool,
    detail: Option<&str>,
) -> bool {
    if !accepted {
        return false;
    }
    action == SystemControlKind::HostServiceTakeover
        || (action == SystemControlKind::InputElevationRequired
            && detail.is_some_and(|text| text.contains("自动切换至服务托管")))
}

/// 遥测扩展字段包（补充本机出口 IP、RTT 抖动、被控端真实硬编状态与采集后端）。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TelemetryExtFields {
    pub local_addr: Option<String>,
    pub jitter_ms: u32,
    pub host_hw_encode: Option<bool>,
    pub capture_backend: Option<String>,
}

/// 单帧编解码与帧率码率基础指标（收敛参数个数，零 `#[allow]`）。
#[derive(Clone, Copy, Debug)]
pub struct TelemetryMediaSample {
    pub rtt_ms: u32,
    pub encode_us: u32,
    pub decode_us: u32,
    pub fps: f32,
    pub bitrate_kbps: u32,
    pub video_meta: (u32, u32, Option<VideoCodecKind>, bool),
}

/// 构造诚实的会话遥测快照（保持既有 7 参数签名向后兼容外置单测）。
pub fn build_telemetry_snapshot(
    stats: &PeerConnectionStats,
    rtt_ms: u32,
    encode_us: u32,
    decode_us: u32,
    fps: f32,
    bitrate_kbps: u32,
    video_meta: (u32, u32, Option<VideoCodecKind>, bool),
) -> TelemetrySnapshot {
    build_telemetry_snapshot_with_ext(
        stats,
        TelemetryMediaSample {
            rtt_ms,
            encode_us,
            decode_us,
            fps,
            bitrate_kbps,
            video_meta,
        },
        TelemetryExtFields::default(),
    )
}

/// 构造携带完整地址、抖动与被控端硬编扩展状态的会话遥测快照。
/// 升级阶段与脱敏诊断沿用传输层采样，因为当前路径无法区分探测、冷却及失败原因。
/// 基础构造无帧级色深观测，`color_depth` 缺省为 `None`，由会话采样层在协商结果可用时补齐。
pub fn build_telemetry_snapshot_with_ext(
    stats: &PeerConnectionStats,
    sample: TelemetryMediaSample,
    ext: TelemetryExtFields,
) -> TelemetrySnapshot {
    let effective_rtt = if sample.rtt_ms > 0 {
        sample.rtt_ms
    } else {
        stats.rtt_ms
    };
    let (w, h, codec, hw_accel) = sample.video_meta;
    TelemetrySnapshot {
        path_kind: stats.path_kind,
        p2p_upgrade_phase: stats.p2p_upgrade_phase,
        p2p_diagnostics: stats.p2p_diagnostics.clone(),
        rtt_ms: effective_rtt,
        encode_ms: sample.encode_us as f32 / 1_000.0,
        decode_ms: sample.decode_us as f32 / 1_000.0,
        e2e_est_ms: effective_rtt / 2
            + compute_frame_delay_ms(sample.encode_us, sample.decode_us) as u32,
        fps: sample.fps,
        bitrate_kbps: sample.bitrate_kbps,
        packet_loss_pct: stats.packet_loss_pct,
        width: w,
        height: h,
        codec,
        hw_accelerated: hw_accel,
        chroma: None,
        color_depth: None,
        remote_addr: stats.remote_addr.clone(),
        local_addr: ext.local_addr,
        tx_bitrate_kbps: stats.tx_bitrate_kbps,
        jitter_ms: ext.jitter_ms,
        host_hw_encode: ext.host_hw_encode,
        capture_backend: ext.capture_backend,
    }
}

/// 从活跃传输与会话媒体引擎采样并刷新当前代次遥测快照。
pub(crate) fn refresh_session_telemetry(
    session: &Arc<MobileRemoteSession>,
    transport: &Arc<dyn PeerTransport>,
    generation: SessionGeneration,
) {
    let stats = transport.stats();
    let sample = TelemetryMediaSample {
        rtt_ms: session.latest_rtt_ms.load(Ordering::Relaxed),
        encode_us: session.latest_encode_us.load(Ordering::Relaxed),
        decode_us: session.latest_decode_us.load(Ordering::Relaxed),
        fps: session.latest_fps_x10.load(Ordering::Relaxed) as f32 / 10.0,
        bitrate_kbps: session.latest_bitrate_kbps.load(Ordering::Relaxed),
        video_meta: session.media_engine.video_telemetry_meta(),
    };
    let local_addrs = session.runtime.transport_hub.local_direct_addrs();
    let local_addr = nndesk_transport::stats::select_local_display_ip_for_remote(
        stats.path_kind,
        &local_addrs,
        stats.remote_addr.as_deref(),
    );
    let peer_ext = session
        .orchestrator
        .remote_capabilities_ext()
        .or_else(|| session.rpc_hub.remote_capabilities_ext());
    let ext = TelemetryExtFields {
        local_addr,
        jitter_ms: session.latest_jitter_ms.load(Ordering::Relaxed),
        host_hw_encode: peer_ext.as_ref().map(|e| e.hw_encode),
        capture_backend: peer_ext
            .map(|e| e.capture_backend)
            .filter(|s| !s.trim().is_empty()),
    };

    let negotiated_color_depth = session
        .orchestrator
        .snapshot()
        .negotiated
        .map(|negotiated| negotiated.color_depth);
    let mut snap = build_telemetry_snapshot_with_ext(&stats, sample, ext);
    snap.color_depth = negotiated_color_depth;
    let _ = session.orchestrator.record_telemetry(generation, snap);
    session.emit_snapshot_changed();
}
