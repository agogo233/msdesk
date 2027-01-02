//! 浏览器 QUIC Plane 2 视频路由代次前导过滤器（复用 `nndesk-protocol` 共享编解码与半环判定）。
//!
//! 设计原因：宿主机在 QUIC 路径切换时会在新 GoP 流首块发送 28B `NNDeskEpoch1` 前导
//! （第 18 字节 `codec = 0xff`），旧实现直接交给 `VideoFrameHeader::decode` 会误断整条流；
//! 跨 `accept_uni` 共享本门控并在读载荷前后双检代次，可即时丢弃慢旧流尾帧防止污染解码器。
//!
//! @author kongweiguang

use nndesk_protocol::VIDEO_FRAME_HEADER_SIZE;
use nndesk_protocol::frame::{decode_video_epoch_prefix, video_generation_from_prefix};

/// 单条 QUIC Plane 2 视频流首 28 字节块的解析判定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoStreamPrefixOutcome {
    /// 命中有效 `NNDeskEpoch1` 前导并返回对应的内部单调代际，调用方需继续读取真实帧头。
    AcceptedEpoch(u64),
    /// 命中前导但属于迟到旧代次，调用方应立即丢弃整条流。
    DropStaleEpoch,
    /// 非前导块，调用方应将当前 28 字节直接按 `VideoFrameHeader` 解码。
    NotEpochPrefix,
}

/// 跨 `accept_uni` 共享的视频路由代次门控（纯逻辑，原生 `cargo test` 与 `wasm32` 共用）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VideoEpochGate {
    current_generation: u64,
}

impl VideoEpochGate {
    /// 构造初始代际为 `0` 的门控（未携带前导的普通流归属代际 `0`）。
    pub const fn new() -> Self {
        Self {
            current_generation: 0,
        }
    }

    /// 返回当前活跃的内部单调视频路由代际。
    pub const fn current(&self) -> u64 {
        self.current_generation
    }

    /// 校验流首 28 字节块是否为 `NNDeskEpoch1` 前导并按半环顺序推进代际水位。
    pub fn on_stream_first_block(
        &mut self,
        bytes: &[u8; VIDEO_FRAME_HEADER_SIZE],
    ) -> VideoStreamPrefixOutcome {
        let Some(wire_epoch) = decode_video_epoch_prefix(bytes) else {
            return VideoStreamPrefixOutcome::NotEpochPrefix;
        };
        let Some(next) = video_generation_from_prefix(self.current_generation, wire_epoch) else {
            return VideoStreamPrefixOutcome::DropStaleEpoch;
        };
        if next > self.current_generation {
            self.current_generation = next;
        }
        VideoStreamPrefixOutcome::AcceptedEpoch(next)
    }

    /// 判断指定流的代际是否仍为当前活跃代际（读取载荷前后双检，防止慢旧流尾帧回灌）。
    pub const fn is_current(&self, stream_generation: u64) -> bool {
        stream_generation == self.current_generation
    }
}
