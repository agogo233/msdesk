//! 会话视频管线内部状态（`VideoPipelineState`）与单帧推送反馈（`VideoPushOutcome`）。
//! 从 `media/mod.rs` 拆出，保持门面文件精简；字段仅对 `media` 模块可见。
//!
//! @author kongweiguang

#[cfg(any(target_os = "android", test))]
use std::collections::BTreeMap;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use nndesk_domain::VideoCodecKind;
use nndesk_media::codec::annex_b::ParameterSetCache;
use nndesk_protocol::IdrReason;

use crate::types::MobileVideoFrameSink;

/// 已真正送入平台渲染输出的帧身份；代次用于拒绝对重连后的迟到渲染回调。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RenderedVideoFrame {
    pub(crate) display_id: u16,
    pub(crate) frame_seq: u64,
    pub(crate) generation: u64,
    pub(crate) pts_us: u64,
    /// Android Surface 代次；iOS 使用渲染器本地代次，因此这里留空。
    pub(crate) surface_generation: Option<u64>,
}

/// 已释放到 Surface 但尚未获得显示合成确认的单帧呈现身份。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PendingSurfacePresentation {
    pub(crate) identity: RenderedVideoFrame,
    /// 在成功 `release_output_buffer(..., true)` 后由队列单调分配，用于 doFrame cutoff。
    pub(crate) release_watermark: u64,
}

/// 已释放到 Surface 但尚未获得显示合成确认的帧队列。
///
/// 队列只负责暂存与合并，绝不会在 `push` 时发送呈现事件；调用方必须在
/// post-composition 回调中显式执行带 cutoff 的 `commit_latest`。
#[derive(Default)]
pub(crate) struct PendingPresentationQueue {
    frames: VecDeque<PendingSurfacePresentation>,
    /// 跨 flush／detach 保留，避免旧 cutoff 在新 Surface 上提前提交新帧。
    #[cfg(any(target_os = "android", test))]
    next_release_watermark: u64,
}

impl PendingPresentationQueue {
    #[cfg(any(target_os = "android", test))]
    const MAX_PENDING_FRAMES: usize = 256;

    /// 暂存一帧已释放输出并分配水位；超过上限时丢弃最旧帧，且不产生任何所有权推进。
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn push(&mut self, identity: RenderedVideoFrame) -> u64 {
        self.next_release_watermark = self
            .next_release_watermark
            .checked_add(1)
            .expect("surface release watermark exhausted");
        let release_watermark = self.next_release_watermark;
        if self.frames.len() >= Self::MAX_PENDING_FRAMES {
            let _ = self.frames.pop_front();
        }
        self.frames.push_back(PendingSurfacePresentation {
            identity,
            release_watermark,
        });
        release_watermark
    }

    /// Surface detach、codec flush 或代次变化时整队失效，但水位本身不回退。
    pub(crate) fn clear(&mut self) {
        self.frames.clear();
    }

    /// 返回指定连接／Surface 当前仍 pending 的最高水位；没有待提交帧时返回 0。
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn latest_release_watermark(&self, generation: u64, surface_generation: u64) -> u64 {
        self.frames
            .iter()
            .filter(|frame| {
                frame.identity.generation == generation
                    && frame.identity.surface_generation == Some(surface_generation)
            })
            .map(|frame| frame.release_watermark)
            .max()
            .unwrap_or(0)
    }

    /// 只提取 `release_watermark <= cutoff` 的帧，每 display/generation 合并为最新一帧；
    /// 晚于 doFrame 采样的释放原样留队，绝不能被本次 commit 顺带排空。
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn commit_latest(&mut self, cutoff_watermark: u64) -> Vec<RenderedVideoFrame> {
        let mut eligible = Vec::new();
        let mut remaining = VecDeque::new();
        for frame in self.frames.drain(..) {
            if frame.release_watermark <= cutoff_watermark {
                eligible.push(frame);
            } else {
                remaining.push_back(frame);
            }
        }
        self.frames = remaining;

        let mut latest = BTreeMap::new();
        for frame in eligible {
            latest.insert(
                (
                    frame.identity.generation,
                    frame.identity.display_id,
                    frame.identity.surface_generation,
                ),
                frame,
            );
        }
        latest.into_values().map(|frame| frame.identity).collect()
    }
}

/// 单帧视频推入媒体引擎后的反馈结果（供 `run_video_pump` 驱动节流 `RequestIdr` 与尺寸通知）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VideoPushOutcome {
    pub decode_time_us: u32,
    pub need_idr: Option<IdrReason>,
    pub format_changed_size: Option<(u32, u32)>,
    pub decoded_or_accepted: bool,
}

pub(super) struct VideoPipelineState {
    pub(super) codec: Option<VideoCodecKind>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) param_cache: ParameterSetCache,
    pub(super) awaiting_idr: bool,
    pub(super) rendered_any_frame: bool,
    pub(super) surface_attached: bool,
    pub(super) sink_generation: u64,
    pub(super) pending_idr: Option<IdrReason>,
    pub(super) frames_scratch: Vec<u8>,
    pub(super) video_sink: Option<Arc<dyn MobileVideoFrameSink>>,
    #[cfg(target_os = "android")]
    pub(super) android_slot: super::android_codec::imp::AndroidCodecSlot,
}

impl VideoPipelineState {
    /// 创建初始待命态：默认 1920x1080，等待首个 IDR，尚未挂载输出。
    pub(super) fn new() -> Self {
        Self {
            codec: None,
            width: 1920,
            height: 1080,
            param_cache: ParameterSetCache::new(),
            awaiting_idr: true,
            rendered_any_frame: false,
            surface_attached: false,
            sink_generation: 0,
            pending_idr: None,
            frames_scratch: Vec::with_capacity(256 * 1024),
            video_sink: None,
            #[cfg(target_os = "android")]
            android_slot: super::android_codec::imp::AndroidCodecSlot::default(),
        }
    }

    /// 判断当前是否存在活跃的视频渲染输出（Android 原生 `Surface` 或宿主 `video_sink`）。
    pub(super) fn has_active_output(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            self.android_slot.has_surface() || self.video_sink.is_some()
        }
        #[cfg(not(target_os = "android"))]
        {
            self.surface_attached || self.video_sink.is_some()
        }
    }

    /// 每次绑定或解绑渲染目标时递增代数并同步至原子镜像，拦截锁外回调窗口内的晚到旧帧。
    pub(super) fn bump_sink_generation(&mut self, mirror: &AtomicU64) {
        self.sink_generation = self.sink_generation.wrapping_add(1);
        mirror.store(self.sink_generation, Ordering::Release);
    }

    /// 标记渲染输出刚刚绑定就绪：递增代数并置位 `DecoderReset` 待发关键帧请求。
    pub(super) fn mark_output_attached(&mut self, mirror: &AtomicU64) {
        self.bump_sink_generation(mirror);
        self.surface_attached = true;
        self.awaiting_idr = true;
        self.rendered_any_frame = false;
        self.pending_idr = Some(IdrReason::DecoderReset);
    }

    /// 标记全部渲染输出已解绑：置回未挂载态并清空待发 IDR 请求。
    pub(super) fn mark_all_outputs_detached(&mut self) {
        self.surface_attached = false;
        self.awaiting_idr = true;
        self.rendered_any_frame = false;
        self.pending_idr = None;
    }

    /// 重置流参数集缓存与解码状态；若当前已挂载活跃输出则置位 `DisplaySwitch` 待发请求。
    pub(super) fn reset_for_stream_switch(&mut self) -> bool {
        self.param_cache.clear();
        self.awaiting_idr = true;
        self.rendered_any_frame = false;
        #[cfg(target_os = "android")]
        self.android_slot.reset_decoder();
        if self.has_active_output() {
            self.pending_idr = Some(IdrReason::DisplaySwitch);
            true
        } else {
            self.pending_idr = None;
            false
        }
    }

    /// 帧未能送入解码器（输入队列忙或超过输入缓冲上限）时标记参考链断裂。
    ///
    /// 设计原因：丢掉的可能是 IDR 或参考 P 帧，后续 P 帧都会引用它，继续解码只会花屏；
    /// 因此保持/恢复 `awaiting_idr = true`，并优先保留更紧急的已取出原因，否则以 `PacketLoss` 请求新关键帧。
    #[cfg(target_os = "android")]
    pub(super) fn mark_reference_chain_broken(
        &mut self,
        taken_pending: Option<IdrReason>,
    ) -> IdrReason {
        self.awaiting_idr = true;
        super::android_codec::idr_reason_after_input_drop(taken_pending)
    }
}
