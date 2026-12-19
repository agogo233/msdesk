//! 会话级音视频媒体管线门面（`SessionMediaEngine`）：
//! - 统一维护 `ParameterSetCache`（`VPS/SPS/PPS` 提取、切屏变更检测与 IDR 参数集前置补齐）、
//!   首帧/重绑渲染器后的关键帧门控自愈状态机，以及 `MobileAudioEngine`；
//! - 在 Android 目标上直接驱动 NDK `AMediaCodec` 零拷贝渲染到 `ANativeWindow`，
//!   在 iOS / 宿主渲染器挂载时先释放互斥锁再向 `MobileVideoFrameSink` 投递补齐参数集的 Annex-B 帧，根绝重入死锁。
//!
//! @author kongweiguang

pub mod android_codec;
pub mod audio_engine;
pub mod audio_ring;
pub mod sps_dims;
mod video_state;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use nndesk_domain::{SessionGeneration, VideoCodecKind};
use nndesk_protocol::{IdrReason, VideoFrameHeader};
use tokio::sync::{Notify, broadcast};

use crate::{
    media::audio_engine::MobileAudioEngine,
    types::{MobileEncodedVideoFrame, MobileVideoCodec, MobileVideoFrameSink},
};
use video_state::VideoPipelineState;
pub use video_state::VideoPushOutcome;
pub(crate) use video_state::{PendingPresentationQueue, RenderedVideoFrame};

/// 单个远控会话持有的音视频媒体核心引擎。
pub struct SessionMediaEngine {
    video: Mutex<VideoPipelineState>,
    sink_generation: AtomicU64,
    idr_notify: Notify,
    audio: Arc<MobileAudioEngine>,
    /// 已确认显示合成的帧事件队列；与下方待呈现队列严格分离。
    rendered_frame_tx: broadcast::Sender<RenderedVideoFrame>,
    /// 已释放但尚未获得 post-composition 确认的帧，禁止在 release 时直接推进 Ownership。
    pending_presentation: Mutex<PendingPresentationQueue>,
    presentation_connection_generation: AtomicU64,
}

impl Default for SessionMediaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionMediaEngine {
    /// 创建初始待命态的会话媒体引擎（尚未挂载渲染输出前不预置 IDR 请求，防止后台空转请求）。
    pub fn new() -> Self {
        let (rendered_frame_tx, _) = broadcast::channel(256);
        Self {
            video: Mutex::new(VideoPipelineState::new()),
            sink_generation: AtomicU64::new(0),
            idr_notify: Notify::new(),
            audio: Arc::new(MobileAudioEngine::new()),
            rendered_frame_tx,
            pending_presentation: Mutex::new(PendingPresentationQueue::default()),
            presentation_connection_generation: AtomicU64::new(0),
        }
    }

    /// 返回低延迟 Opus 音频子引擎借用引用。
    pub fn audio(&self) -> &MobileAudioEngine {
        &self.audio
    }

    /// 克隆音频子引擎强引用，供 C-ABI `nndesk_session_retain_audio_handle` 转换为实时线程零查表句柄。
    pub fn audio_arc(&self) -> Arc<MobileAudioEngine> {
        Arc::clone(&self.audio)
    }

    /// 返回紧急 IDR 需求即时唤醒器（供视频接收泵在 750ms 静止桌面间隙 0ms 响应前后台恢复）。
    pub fn idr_notify(&self) -> &Notify {
        &self.idr_notify
    }

    /// 订阅平台渲染回执；每个连接代次的视频泵持有独立接收游标。
    pub(crate) fn subscribe_rendered_frames(&self) -> broadcast::Receiver<RenderedVideoFrame> {
        self.rendered_frame_tx.subscribe()
    }

    /// 发送已经获得平台呈现确认的帧事件。
    fn emit_rendered_frame(&self, frame: RenderedVideoFrame) {
        let _ = self.rendered_frame_tx.send(frame);
    }

    /// iOS 渲染器在真实显示进度确认后调用的既有 UniFFI 入口。
    pub(crate) fn notify_video_frame_rendered(
        &self,
        display_id: u16,
        frame_seq: u64,
        generation: u64,
    ) {
        self.emit_rendered_frame(RenderedVideoFrame {
            display_id,
            frame_seq,
            generation,
            pts_us: 0,
            surface_generation: None,
        });
    }

    /// 连接代次变化时清空上一代待呈现帧，避免旧 Surface 回调污染新连接。
    fn prepare_presentation_generation(&self, generation: u64) {
        if self
            .presentation_connection_generation
            .swap(generation, Ordering::AcqRel)
            != generation
        {
            self.clear_pending_presentation();
        }
    }

    /// Surface detach、codec flush 或流切换时整队失效。
    fn clear_pending_presentation(&self) {
        self.pending_presentation
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// 只暂存 released-to-surface 帧并返回其单调水位；此方法绝不发送呈现事件。
    #[cfg(any(target_os = "android", test))]
    fn stage_video_frame_for_presentation(&self, frame: RenderedVideoFrame) -> u64 {
        self.pending_presentation
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(frame)
    }

    /// 在 Choreographer doFrame 内同步读取当前代次的 pending 水位；无匹配帧时返回 0。
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn capture_surface_release_watermark(&self, surface_generation: u64) -> u64 {
        if surface_generation != self.sink_generation.load(Ordering::Acquire)
            || !self.is_surface_attached()
        {
            return 0;
        }
        let connection_generation = self
            .presentation_connection_generation
            .load(Ordering::Acquire);
        self.pending_presentation
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .latest_release_watermark(connection_generation, surface_generation)
    }

    /// 只提交不晚于 doFrame 采样 cutoff 的帧；更晚释放的身份必须留到下一次采样。
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn commit_surface_presentation(
        &self,
        surface_generation: u64,
        cutoff_watermark: u64,
    ) -> bool {
        if cutoff_watermark == 0
            || surface_generation != self.sink_generation.load(Ordering::Acquire)
            || !self.is_surface_attached()
        {
            return false;
        }
        let connection_generation = self
            .presentation_connection_generation
            .load(Ordering::Acquire);
        let mut pending = self
            .pending_presentation
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let frames = pending
            .commit_latest(cutoff_watermark)
            .into_iter()
            .filter(|frame| {
                frame.generation == connection_generation
                    && frame.surface_generation == Some(surface_generation)
            })
            .collect::<Vec<_>>();
        // drain 与发送之间若发生 detach/代次切换，宁可丢帧也绝不提前推进。
        if frames.is_empty() || surface_generation != self.sink_generation.load(Ordering::Acquire) {
            return false;
        }
        // broadcast send 不调用接收方代码；持锁发送可保证并发 commit 也按水位顺序发射。
        for frame in frames {
            self.emit_rendered_frame(frame);
        }
        true
    }

    /// 更新协商确认的编码格式与流分辨率；发生切换且存在活跃输出时自动请求新流关键帧。
    pub fn update_stream_params(&self, codec: VideoCodecKind, width: u32, height: u32) {
        let should_notify = {
            let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
            let changed =
                guard.codec != Some(codec) || guard.width != width || guard.height != height;
            guard.codec = Some(codec);
            guard.width = width.max(64);
            guard.height = height.max(64);
            changed && guard.reset_for_stream_switch()
        };
        if should_notify {
            self.clear_pending_presentation();
            self.idr_notify.notify_one();
        }
    }

    /// 切换显示器前预先标记解码器等待新流 IDR（仅在活跃输出已挂载时立即唤醒请求）。
    pub fn notify_display_switching(&self) {
        let should_notify = self
            .video
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reset_for_stream_switch();
        if should_notify {
            self.clear_pending_presentation();
            self.idr_notify.notify_one();
        }
    }

    /// Android JNI 入口：绑定或更新 `SurfaceView` 的 `NativeWindow`，返回本次 Surface 代次。
    #[cfg(target_os = "android")]
    pub fn attach_android_window(
        &self,
        window: ndk::native_window::NativeWindow,
        w: u32,
        h: u32,
    ) -> u64 {
        self.clear_pending_presentation();
        {
            let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
            guard.android_slot.attach_window(window, w, h);
            guard.mark_output_attached(&self.sink_generation);
        }
        self.idr_notify.notify_one();
        self.sink_generation()
    }

    /// 绑定宿主侧视频帧接收器（如 iOS `AVSampleBufferVideoRenderer`），递增代数并立即触发免节流 `DecoderReset` IDR。
    pub fn attach_host_video_sink(&self, sink: Arc<dyn MobileVideoFrameSink>) {
        self.clear_pending_presentation();
        let old_sink = {
            let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
            guard.mark_output_attached(&self.sink_generation);
            guard.video_sink.replace(sink)
        };
        // 在互斥锁外释放旧外层回调引用，严防宿主 deinit 反调 Rust 引发死锁。
        drop(old_sink);
        self.idr_notify.notify_one();
    }

    /// 解绑宿主侧视频帧接收器（退后台或最小化同步调用），递增代数阻断在途旧帧，无原生 Surface 时清空待发 IDR。
    pub fn detach_host_video_sink(&self) {
        self.clear_pending_presentation();
        let old_sink = {
            let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
            guard.bump_sink_generation(&self.sink_generation);
            let removed = guard.video_sink.take();
            #[cfg(target_os = "android")]
            let has_native_surface = guard.android_slot.has_surface();
            #[cfg(not(target_os = "android"))]
            let has_native_surface = false;
            if !has_native_surface {
                guard.mark_all_outputs_detached();
            }
            removed
        };
        drop(old_sink);
    }

    /// 主机测试模拟绑定 Surface 状态（递增代数并触发 `DecoderReset` 前后台自愈状态机）。
    #[cfg(not(target_os = "android"))]
    pub fn simulate_attach_surface_for_host(&self) {
        self.clear_pending_presentation();
        self.video
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .mark_output_attached(&self.sink_generation);
        self.idr_notify.notify_one();
    }

    /// 同步立即解绑并停止硬解（`surfaceDestroyed` / 退后台 / 会话关闭时调用，递增代数并锁外释放回调）。
    pub fn detach_surface(&self) {
        self.clear_pending_presentation();
        let old_sink = {
            let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
            guard.bump_sink_generation(&self.sink_generation);
            #[cfg(target_os = "android")]
            guard.android_slot.detach_window();
            let removed = guard.video_sink.take();
            guard.mark_all_outputs_detached();
            removed
        };
        drop(old_sink);
    }

    /// 返回当前渲染目标绑定代数（每次 `attach` / `detach` 单调递增）。
    pub fn sink_generation(&self) -> u64 {
        self.sink_generation.load(Ordering::Acquire)
    }

    /// 返回当前是否有已绑定的渲染 Surface 或宿主 `video_sink`。
    pub fn is_surface_attached(&self) -> bool {
        self.video
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .has_active_output()
    }

    /// 仅窥视待发送的一次性 `IdrReason` 而不提前消费，防止被节流窗口误吞丢弃。
    pub fn peek_pending_idr(&self) -> Option<IdrReason> {
        self.video
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending_idr
    }

    /// 取出待发送的一次性 `IdrReason`（如重回前台 `attach_surface` / `attach_video_sink` 触发的 `DecoderReset`）。
    pub fn take_pending_idr(&self) -> Option<IdrReason> {
        self.video
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending_idr
            .take()
    }

    /// 当 `IdrReason` 命中节流窗口或底层发送失败时安全回填；若已有更高优先级的紧急原因则不降级覆盖。
    pub fn restore_pending_idr(&self, reason: IdrReason) {
        let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
        match guard.pending_idr {
            None => guard.pending_idr = Some(reason),
            Some(existing)
                if !crate::session::pumps::should_bypass_idr_throttle(existing)
                    && crate::session::pumps::should_bypass_idr_throttle(reason) =>
            {
                guard.pending_idr = Some(reason);
            }
            Some(_) => {}
        }
    }

    /// 读取当前视频遥测元数据 `(width, height, codec, hw_accelerated)`；
    /// 当 Android `AMediaCodec` Surface 已挂载**或**宿主 `video_sink`（如 iOS `VideoToolbox`）已挂载时上报 `hw_accelerated = true`。
    pub fn video_telemetry_meta(&self) -> (u32, u32, Option<VideoCodecKind>, bool) {
        let guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
        #[cfg(target_os = "android")]
        let hw_accelerated = guard.android_slot.has_surface() || guard.video_sink.is_some();
        #[cfg(not(target_os = "android"))]
        let hw_accelerated = guard.video_sink.is_some();
        (guard.width, guard.height, guard.codec, hw_accelerated)
    }

    /// 消费单帧 28B `VideoFrameHeader` + Annex-B 负载：
    /// 锁内完成 `VPS/SPS/PPS` 变更追踪与关键帧参数集前置补齐后，**先显式释放互斥锁**，再向宿主 `video_sink` 回调投递。
    /// 保留给宿主单测及无连接代次的调用方；生产视频泵使用下方代次感知入口。
    pub fn push_video_frame(&self, header: &VideoFrameHeader, payload: &[u8]) -> VideoPushOutcome {
        self.push_video_frame_for_generation(header, payload, SessionGeneration::default())
    }

    /// 按连接代次消费视频帧，确保 Android 输出回执和 iOS 帧身份不会跨重连代次混用。
    pub(crate) fn push_video_frame_for_generation(
        &self,
        header: &VideoFrameHeader,
        payload: &[u8],
        generation: SessionGeneration,
    ) -> VideoPushOutcome {
        self.prepare_presentation_generation(generation.0);
        let started = Instant::now();
        let Ok(frame_codec) = header.codec_kind() else {
            return VideoPushOutcome {
                need_idr: Some(IdrReason::PacketLoss),
                ..Default::default()
            };
        };
        let Ok(flags) = header.frame_flags() else {
            return VideoPushOutcome::default();
        };

        let mut guard = self.video.lock().unwrap_or_else(|p| p.into_inner());
        if guard.codec != Some(frame_codec) {
            guard.codec = Some(frame_codec);
            guard.param_cache.clear();
            guard.awaiting_idr = true;
            guard.rendered_any_frame = false;
            #[cfg(target_os = "android")]
            {
                self.clear_pending_presentation();
                guard.android_slot.reset_decoder();
            }
        }

        let (summary, param_changed) = guard
            .param_cache
            .inspect_and_track_changes(frame_codec, payload);

        if !guard.has_active_output() {
            // 无活跃输出挂载期间仅缓存 VPS/SPS/PPS，绝不返回 InitialSync 触发每 350ms 后台 IDR 风暴。
            self.clear_pending_presentation();
            guard.mark_all_outputs_detached();
            return VideoPushOutcome {
                decode_time_us: started.elapsed().as_micros() as u32,
                need_idr: None,
                format_changed_size: None,
                decoded_or_accepted: false,
            };
        }

        if param_changed && guard.rendered_any_frame {
            guard.awaiting_idr = true;
            guard.rendered_any_frame = false;
            #[cfg(target_os = "android")]
            {
                self.clear_pending_presentation();
                guard.android_slot.reset_decoder();
            }
        }

        let is_key = flags.is_key_frame() || summary.has_idr;
        let pending = guard.pending_idr.take();

        if guard.awaiting_idr && !is_key {
            return VideoPushOutcome {
                decode_time_us: started.elapsed().as_micros() as u32,
                need_idr: Some(pending.unwrap_or(IdrReason::InitialSync)),
                format_changed_size: None,
                decoded_or_accepted: false,
            };
        }

        // iOS / 宿主渲染路径没有 `OutputFormatChanged` 回调：本帧携带 SPS 时直接解析裁剪后的真实宽高，
        // 切屏或自适应虚拟屏改分辨率后立即上报尺寸变化，杜绝画面拉伸与触控坐标失准。
        #[cfg(not(target_os = "android"))]
        let sps_size_changed = if summary.has_sps {
            sps_dims::sps_display_size(frame_codec, &guard.param_cache)
                .filter(|&(w, h)| w != guard.width || h != guard.height)
                .inspect(|&(w, h)| {
                    guard.width = w;
                    guard.height = h;
                })
        } else {
            None
        };

        // 确保 IDR 帧前一定包含完整的 VPS/SPS/PPS，防止被控端编码器省略重复参数集导致硬解黑屏。
        let mut temp_buf = std::mem::take(&mut guard.frames_scratch);
        temp_buf.clear();
        if is_key {
            guard
                .param_cache
                .ensure_parameter_sets_on_idr(frame_codec, summary, &mut temp_buf);
        }
        temp_buf.extend_from_slice(payload);

        let captured_gen = guard.sink_generation;
        let sink_dispatch = guard.video_sink.as_ref().map(|sink| {
            (
                Arc::clone(sink),
                MobileEncodedVideoFrame {
                    codec: MobileVideoCodec::from(frame_codec),
                    width: guard.width,
                    height: guard.height,
                    is_keyframe: is_key,
                    timestamp_us: header.capture_timestamp_us,
                    annex_b_data: temp_buf.clone(),
                    display_id: i32::from(header.display_id),
                    frame_seq: header.frame_seq,
                    connection_generation: generation.0,
                },
            )
        });

        #[cfg(target_os = "android")]
        let mut released_frames = Vec::new();
        #[cfg(target_os = "android")]
        let (mut format_changed_size, mut need_idr, mut accepted, mut accepted_by_native_surface) =
            (None, if is_key { None } else { pending }, false, false);
        #[cfg(not(target_os = "android"))]
        let (format_changed_size, need_idr, mut accepted, accepted_by_native_surface) = (
            sps_size_changed,
            if is_key { None } else { pending },
            true,
            guard.surface_attached && sink_dispatch.is_none(),
        );

        #[cfg(target_os = "android")]
        {
            if guard.android_slot.has_surface() {
                let w = guard.width;
                let h = guard.height;
                let ensure_res = {
                    let VideoPipelineState {
                        param_cache,
                        android_slot,
                        ..
                    } = &mut *guard;
                    android_slot.ensure_started(frame_codec, w, h, param_cache)
                };
                if !matches!(&ensure_res, Ok(false)) {
                    // 解码器重建或启动失败都使旧待呈现帧失效。
                    self.clear_pending_presentation();
                }
                if ensure_res.is_ok() {
                    let eager = !guard.rendered_any_frame || is_key || flags.is_still_keepalive();
                    let step = guard.android_slot.decode_annex_b(
                        &temp_buf,
                        RenderedVideoFrame {
                            display_id: header.display_id,
                            frame_seq: header.frame_seq,
                            generation: generation.0,
                            pts_us: header.capture_timestamp_us,
                            surface_generation: Some(captured_gen),
                        },
                        eager,
                    );
                    if !step.fatal_codec_error {
                        released_frames.extend(step.released_frame_identities.iter().copied());
                    }
                    if step.fatal_codec_error {
                        self.clear_pending_presentation();
                        guard.awaiting_idr = true;
                        guard.rendered_any_frame = false;
                        need_idr = Some(IdrReason::DecoderReset);
                    } else {
                        if step.input_dropped {
                            // 输入队列忙未送入解码器：绝不能清 `awaiting_idr`，丢掉的帧会让后续参考链全部花屏。
                            need_idr = Some(guard.mark_reference_chain_broken(pending));
                        } else {
                            guard.awaiting_idr = false;
                            if is_key {
                                guard.pending_idr = None;
                            }
                            accepted = true;
                            accepted_by_native_surface = true;
                        }
                        if step.released_frames > 0 {
                            guard.rendered_any_frame = true;
                        }
                        if let Some((nw, nh)) = step.output_size
                            && (nw != guard.width || nh != guard.height)
                        {
                            guard.width = nw;
                            guard.height = nh;
                            format_changed_size = Some((nw, nh));
                        }
                    }
                } else {
                    guard.awaiting_idr = true;
                    need_idr = Some(IdrReason::DecoderReset);
                }
            } else if sink_dispatch.is_some() {
                guard.awaiting_idr = false;
                guard.rendered_any_frame = true;
                if is_key {
                    guard.pending_idr = None;
                }
                accepted = true;
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            guard.awaiting_idr = false;
            guard.rendered_any_frame = true;
            if is_key {
                guard.pending_idr = None;
            }
        }

        temp_buf.clear();
        guard.frames_scratch = temp_buf;
        // 铁律：必须先释放 self.video 互斥锁，再跨 FFI 触发宿主回调，严防回调内重入访问会话状态导致死锁！
        drop(guard);

        // release_output_buffer 只暂存身份；必须等待 Kotlin post-composition 确认才可推进 Ownership。
        #[cfg(target_os = "android")]
        for identity in released_frames {
            self.stage_video_frame_for_presentation(identity);
        }

        if let Some((sink, encoded_frame)) = sink_dispatch {
            if self.sink_generation.load(Ordering::Acquire) == captured_gen {
                sink.on_video_frame(encoded_frame);
            } else if !accepted_by_native_surface {
                accepted = false;
            }
        }

        VideoPushOutcome {
            decode_time_us: started.elapsed().as_micros() as u32,
            need_idr,
            format_changed_size,
            decoded_or_accepted: accepted,
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use std::sync::Arc;

    use nndesk_protocol::{FrameFlags, VideoFrameHeader, WireVideoCodec};
    use tokio::sync::broadcast::error::TryRecvError;

    use super::*;

    struct NoopVideoSink;

    impl MobileVideoFrameSink for NoopVideoSink {
        fn on_video_frame(&self, _frame: MobileEncodedVideoFrame) {}
    }

    /// 解码器/宿主 Sink 受理不等于呈现；只有显式渲染回执才进入边界队列。
    #[test]
    fn accepted_sink_frame_waits_for_explicit_rendered_notification() {
        let engine = SessionMediaEngine::new();
        engine.update_stream_params(VideoCodecKind::H264, 1920, 1080);
        engine.attach_host_video_sink(Arc::new(NoopVideoSink));
        let _ = engine.take_pending_idr();
        let mut rendered_rx = engine.subscribe_rendered_frames();

        let p_header =
            VideoFrameHeader::new(1, 1_000, 0, WireVideoCodec::H264, FrameFlags::empty(), 8);
        let p_nal = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x22, 0x11];
        let rejected = engine.push_video_frame(&p_header, &p_nal);
        assert!(!rejected.decoded_or_accepted);
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));

        let idr_nal = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x68, 0xCE,
            0x3C, 0x80, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84,
        ];
        let idr_header = VideoFrameHeader::new(
            2,
            16_000,
            0,
            WireVideoCodec::H264,
            FrameFlags::empty().with(FrameFlags::KEY_FRAME),
            idr_nal.len() as u32,
        );
        let accepted = engine.push_video_frame(&idr_header, &idr_nal);
        assert!(accepted.decoded_or_accepted);
        assert!(
            matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)),
            "sink acceptance must not advance the cursor presentation boundary"
        );

        engine.notify_video_frame_rendered(0, 2, 7);
        let identity = rendered_rx.try_recv().expect("explicit rendered event");
        assert_eq!(
            identity,
            RenderedVideoFrame {
                display_id: 0,
                frame_seq: 2,
                generation: 7,
                pts_us: 0,
                surface_generation: None,
            }
        );
    }

    /// release 只暂存身份；错误代次、detach 都不能把待呈现帧变成 Ownership 事件。
    #[test]
    fn released_frame_waits_for_matching_post_composition_commit() {
        let engine = SessionMediaEngine::new();
        engine.simulate_attach_surface_for_host();
        engine.prepare_presentation_generation(7);
        let surface_generation = engine.sink_generation();
        let mut rendered_rx = engine.subscribe_rendered_frames();
        let watermark = engine.stage_video_frame_for_presentation(RenderedVideoFrame {
            display_id: 0,
            frame_seq: 11,
            generation: 7,
            pts_us: 11_000,
            surface_generation: Some(surface_generation),
        });
        assert_eq!(watermark, 1);
        let cutoff = engine.capture_surface_release_watermark(surface_generation);
        assert_eq!(cutoff, watermark);

        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));
        assert!(!engine.commit_surface_presentation(surface_generation + 1, cutoff));
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));

        engine.detach_surface();
        assert!(!engine.commit_surface_presentation(surface_generation, cutoff));
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));
    }

    /// 同一 commit 批次只提交每 display/generation 最后释放的帧，避免旧帧倒退或重复推进。
    #[test]
    fn post_composition_commit_coalesces_to_latest_released_frame() {
        let engine = SessionMediaEngine::new();
        engine.simulate_attach_surface_for_host();
        engine.prepare_presentation_generation(9);
        let surface_generation = engine.sink_generation();
        let mut rendered_rx = engine.subscribe_rendered_frames();
        for (frame_seq, pts_us) in [(1, 1_000), (2, 2_000), (3, 3_000)] {
            engine.stage_video_frame_for_presentation(RenderedVideoFrame {
                display_id: 0,
                frame_seq,
                generation: 9,
                pts_us,
                surface_generation: Some(surface_generation),
            });
        }

        let cutoff = engine.capture_surface_release_watermark(surface_generation);
        assert_eq!(cutoff, 3);
        assert!(engine.commit_surface_presentation(surface_generation, cutoff));
        let identity = rendered_rx.try_recv().expect("latest presented frame");
        assert_eq!(identity.frame_seq, 3);
        assert_eq!(identity.pts_us, 3_000);
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));
    }

    /// 连接代次变化必须清空上一代队列，旧 commit 不能唤醒新连接的光标门限。
    #[test]
    fn connection_generation_change_drops_pending_presentation() {
        let engine = SessionMediaEngine::new();
        engine.simulate_attach_surface_for_host();
        engine.prepare_presentation_generation(1);
        let surface_generation = engine.sink_generation();
        let mut rendered_rx = engine.subscribe_rendered_frames();
        engine.stage_video_frame_for_presentation(RenderedVideoFrame {
            display_id: 0,
            frame_seq: 4,
            generation: 1,
            pts_us: 4_000,
            surface_generation: Some(surface_generation),
        });

        let cutoff = engine.capture_surface_release_watermark(surface_generation);
        engine.prepare_presentation_generation(2);
        assert!(!engine.commit_surface_presentation(surface_generation, cutoff));
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));
    }

    /// doFrame 采样后新释放的帧必须留队，旧 cutoff 重复提交也不能把它提前排空。
    #[test]
    fn doframe_cutoff_leaves_later_release_pending() {
        let engine = SessionMediaEngine::new();
        engine.simulate_attach_surface_for_host();
        engine.prepare_presentation_generation(11);
        let surface_generation = engine.sink_generation();
        let mut rendered_rx = engine.subscribe_rendered_frames();

        let first_watermark = engine.stage_video_frame_for_presentation(RenderedVideoFrame {
            display_id: 0,
            frame_seq: 1,
            generation: 11,
            pts_us: 1_000,
            surface_generation: Some(surface_generation),
        });
        assert_eq!(first_watermark, 1);
        let captured_cutoff = engine.capture_surface_release_watermark(surface_generation);
        assert_eq!(captured_cutoff, first_watermark);

        let second_watermark = engine.stage_video_frame_for_presentation(RenderedVideoFrame {
            display_id: 0,
            frame_seq: 2,
            generation: 11,
            pts_us: 2_000,
            surface_generation: Some(surface_generation),
        });
        assert_eq!(second_watermark, 2);

        assert!(engine.commit_surface_presentation(surface_generation, captured_cutoff));
        assert_eq!(rendered_rx.try_recv().expect("frame N").frame_seq, 1);
        assert_eq!(
            engine.capture_surface_release_watermark(surface_generation),
            second_watermark,
            "frame N+1 must remain pending after the old cutoff"
        );
        assert!(!engine.commit_surface_presentation(surface_generation, captured_cutoff));
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));

        assert!(engine.commit_surface_presentation(surface_generation, second_watermark));
        assert_eq!(rendered_rx.try_recv().expect("frame N+1").frame_seq, 2);
        assert_eq!(
            engine.capture_surface_release_watermark(surface_generation),
            0
        );
        assert!(matches!(rendered_rx.try_recv(), Err(TryRecvError::Empty)));
    }
}
