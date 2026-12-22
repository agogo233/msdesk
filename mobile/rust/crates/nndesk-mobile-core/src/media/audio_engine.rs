//! 移动端超低延迟纯 Rust Opus 双向音频管线（`MobileAudioEngine`）：
//! - 下行播放：复用 `nndesk_media::audio::{OpusAudioDecoder, AdaptiveJitterBuffer}` 与零分配 `LockFreeStereoRingBuffer`，
//!   在收到 QUIC Datagram `OpusAudio` 时执行乱序重排、In-band FEC / PLC 补偿与 5ms Declick 防爆音，
//!   同时向 Android JNI 提供双声道交错 `i16` 拉取、向 iOS CoreAudio 提供零锁零分配平面 `f32` 拉取；
//! - 上行麦克风：接收 48kHz 单声道 PCM16 样本，满 10ms（480 样本）即时编码为 `RestrictedLowDelay` Opus 帧并推入有界队列。
//!
//! @author kongweiguang

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nndesk_media::audio::{
    AdaptiveJitterBuffer, OPUS_AUDIO_FRAME_MS, OPUS_FRAME_SAMPLES_PER_CHANNEL, OpusAudioDecoder,
    OpusAudioEncoder, STREAM_AUDIO_SAMPLE_RATE,
};
use nndesk_protocol::DatagramPacket;
use tokio::sync::Notify;

use crate::media::audio_ring::LockFreeStereoRingBuffer;

/// 播放环形缓冲最小容量（48kHz 双声道约 160ms = 15,360 样本，向上取 2 次幂为 16,384）。
const PLAYBACK_RING_MIN_SAMPLES: usize = 16_384;
/// 实时音频拉取循环栈上分块样本数（256 立体声帧 = 512 个 `f32`，仅占 2KiB 栈空间）。
const REALTIME_PULL_STACK_SAMPLES: usize = 512;
/// 麦克风上行待发包最大积压上限（16 包 = 160ms），避免断网期间积压旧语音延迟。
const MAX_OUTBOUND_MIC_PACKETS: usize = 16;
/// 欠载淡出与恢复淡入的 5ms 帧数（48kHz 下 240 帧），避免播放环边界硬阶跃爆音。
const PLAYBACK_FADE_FRAMES: usize = 240;

/// 单个音频消费线程独占的播放渐变游标（纯值类型，便于在硬实时回调内零锁批量处理）。
#[derive(Clone, Copy)]
struct PlaybackFadeCursor {
    last_l: f32,
    last_r: f32,
    underrun_initial_l: f32,
    underrun_initial_r: f32,
    underrun_remaining: u32,
    in_underrun: bool,
    resume_initial_l: f32,
    resume_initial_r: f32,
    resume_remaining: u32,
}

impl PlaybackFadeCursor {
    fn new() -> Self {
        Self {
            last_l: 0.0,
            last_r: 0.0,
            underrun_initial_l: 0.0,
            underrun_initial_r: 0.0,
            underrun_remaining: 0,
            in_underrun: false,
            resume_initial_l: 0.0,
            resume_initial_r: 0.0,
            resume_remaining: 0,
        }
    }

    /// 写入一帧有效数据：若刚脱离欠载则执行 5ms 线性淡入，保证恢复播放无阶跃。
    fn write_data(&mut self, raw_l: f32, raw_r: f32) -> (f32, f32) {
        if self.in_underrun {
            self.in_underrun = false;
            self.underrun_remaining = 0;
            self.resume_initial_l = self.last_l;
            self.resume_initial_r = self.last_r;
            self.resume_remaining = PLAYBACK_FADE_FRAMES as u32;
        }
        let (mut l, mut r) = (raw_l, raw_r);
        if self.resume_remaining > 0 {
            self.resume_remaining -= 1;
            let alpha = (PLAYBACK_FADE_FRAMES as u32 - self.resume_remaining) as f32
                / PLAYBACK_FADE_FRAMES as f32;
            l = self.resume_initial_l * (1.0 - alpha) + raw_l * alpha;
            r = self.resume_initial_r * (1.0 - alpha) + raw_r * alpha;
        }
        self.last_l = l;
        self.last_r = r;
        (l, r)
    }

    /// 欠载时输出一帧 5ms 线性淡出至零，持续欠载则保持零值等待恢复淡入。
    fn write_underrun(&mut self) -> (f32, f32) {
        if !self.in_underrun {
            self.in_underrun = true;
            self.resume_remaining = 0;
            self.underrun_initial_l = self.last_l;
            self.underrun_initial_r = self.last_r;
            self.underrun_remaining = PLAYBACK_FADE_FRAMES as u32;
        }
        let (l, r) = if self.underrun_remaining > 0 {
            self.underrun_remaining -= 1;
            let gain = self.underrun_remaining as f32 / PLAYBACK_FADE_FRAMES as f32;
            (
                self.underrun_initial_l * gain,
                self.underrun_initial_r * gain,
            )
        } else {
            (0.0, 0.0)
        };
        self.last_l = l;
        self.last_r = r;
        (l, r)
    }
}

/// 跨硬实时拉取调用持久化渐变游标的无锁原子容器（单消费者读写，避免音频回调内争锁）。
struct PlaybackFadeAtomics {
    last_l: AtomicU32,
    last_r: AtomicU32,
    underrun_initial_l: AtomicU32,
    underrun_initial_r: AtomicU32,
    underrun_remaining: AtomicU32,
    in_underrun: AtomicBool,
    resume_initial_l: AtomicU32,
    resume_initial_r: AtomicU32,
    resume_remaining: AtomicU32,
}

impl PlaybackFadeAtomics {
    fn new() -> Self {
        Self {
            last_l: AtomicU32::new(0.0_f32.to_bits()),
            last_r: AtomicU32::new(0.0_f32.to_bits()),
            underrun_initial_l: AtomicU32::new(0.0_f32.to_bits()),
            underrun_initial_r: AtomicU32::new(0.0_f32.to_bits()),
            underrun_remaining: AtomicU32::new(0),
            in_underrun: AtomicBool::new(false),
            resume_initial_l: AtomicU32::new(0.0_f32.to_bits()),
            resume_initial_r: AtomicU32::new(0.0_f32.to_bits()),
            resume_remaining: AtomicU32::new(0),
        }
    }

    fn load(&self) -> PlaybackFadeCursor {
        PlaybackFadeCursor {
            last_l: f32::from_bits(self.last_l.load(Ordering::Relaxed)),
            last_r: f32::from_bits(self.last_r.load(Ordering::Relaxed)),
            underrun_initial_l: f32::from_bits(self.underrun_initial_l.load(Ordering::Relaxed)),
            underrun_initial_r: f32::from_bits(self.underrun_initial_r.load(Ordering::Relaxed)),
            underrun_remaining: self.underrun_remaining.load(Ordering::Relaxed),
            in_underrun: self.in_underrun.load(Ordering::Relaxed),
            resume_initial_l: f32::from_bits(self.resume_initial_l.load(Ordering::Relaxed)),
            resume_initial_r: f32::from_bits(self.resume_initial_r.load(Ordering::Relaxed)),
            resume_remaining: self.resume_remaining.load(Ordering::Relaxed),
        }
    }

    fn store(&self, cursor: &PlaybackFadeCursor) {
        self.last_l
            .store(cursor.last_l.to_bits(), Ordering::Relaxed);
        self.last_r
            .store(cursor.last_r.to_bits(), Ordering::Relaxed);
        self.underrun_initial_l
            .store(cursor.underrun_initial_l.to_bits(), Ordering::Relaxed);
        self.underrun_initial_r
            .store(cursor.underrun_initial_r.to_bits(), Ordering::Relaxed);
        self.underrun_remaining
            .store(cursor.underrun_remaining, Ordering::Relaxed);
        self.in_underrun
            .store(cursor.in_underrun, Ordering::Relaxed);
        self.resume_initial_l
            .store(cursor.resume_initial_l.to_bits(), Ordering::Relaxed);
        self.resume_initial_r
            .store(cursor.resume_initial_r.to_bits(), Ordering::Relaxed);
        self.resume_remaining
            .store(cursor.resume_remaining, Ordering::Relaxed);
    }

    fn reset(&self) {
        self.store(&PlaybackFadeCursor::new());
    }
}

/// 网络接收线程只负责把压缩包放入有界队列；解码、重排、FEC/PLC 和 PCM 分配全部在独立 playout worker 完成。
struct PendingOpusPacket {
    id: u64,
    seq: u32,
    channels: u8,
    frame_ms: u8,
    payload: Vec<u8>,
    arrival_us: u64,
    mute_generation: u64,
}

struct PlaybackJitterPipeline {
    decoder_stereo: OpusAudioDecoder,
    decoder_mono: OpusAudioDecoder,
    jitter_stereo: AdaptiveJitterBuffer,
    jitter_mono: AdaptiveJitterBuffer,
    active_channels: u8,
    callback_quantum_frames: usize,
    pop_scratch: Vec<f32>,
    upmix_scratch: Vec<f32>,
}

/// RT 回调只读取这里的无锁环、原子渐变游标和 playout 时钟；Mutex 仅供 worker/控制线程使用。
struct PlaybackShared {
    pipeline: Mutex<Option<PlaybackJitterPipeline>>,
    producer: Mutex<()>,
    queue: Mutex<VecDeque<PendingOpusPacket>>,
    queue_changed: Condvar,
    completed_id: Mutex<u64>,
    completion_changed: Condvar,
    next_packet_id: AtomicU64,
    shutdown: AtomicBool,
    playback_ring: LockFreeStereoRingBuffer,
    playback_fade: PlaybackFadeAtomics,
    /// 与渐变快照配对的 mute 代次；RT 发现代次变化时丢弃跨静音的旧斜坡。
    fade_generation: AtomicU64,
    local_muted: AtomicBool,
    mute_generation: AtomicU64,
    /// 由 RT 消费线程按实际上屏帧数推进；worker绝不根据网络到达跳变它。
    playout_cursor_us: AtomicU64,
    callback_quantum_frames: AtomicUsize,
}

impl PlaybackShared {
    fn complete(&self, id: u64) {
        let mut completed = self.completed_id.lock().unwrap_or_else(|p| p.into_inner());
        *completed = (*completed).max(id);
        drop(completed);
        self.completion_changed.notify_all();
    }
}

struct MicEncoderPipeline {
    encoder: OpusAudioEncoder,
    pcm_accum: Vec<f32>,
    encoded_scratch: Vec<u8>,
    seq: u32,
}

/// 移动端会话级双向音频引擎（线程安全，支持硬实时无锁 CoreAudio 与 JNI 音频线程调用）。
pub struct MobileAudioEngine {
    playback: Arc<PlaybackShared>,
    mic_enabled: AtomicBool,
    mic: Mutex<Option<MicEncoderPipeline>>,
    outbound_mic_queue: Mutex<VecDeque<DatagramPacket>>,
    outbound_mic_notify: Notify,
    playback_worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for MobileAudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MobileAudioEngine {
    /// 创建初始化好 48kHz 双声道/单声道 Opus 解码器与无锁播放环的音频引擎。
    pub fn new() -> Self {
        let pipeline = match (OpusAudioDecoder::new(2), OpusAudioDecoder::new(1)) {
            (Ok(decoder_stereo), Ok(decoder_mono)) => Some(PlaybackJitterPipeline {
                decoder_stereo,
                decoder_mono,
                jitter_stereo: AdaptiveJitterBuffer::new(STREAM_AUDIO_SAMPLE_RATE, 2),
                jitter_mono: AdaptiveJitterBuffer::new(STREAM_AUDIO_SAMPLE_RATE, 1),
                active_channels: 2,
                callback_quantum_frames: OPUS_FRAME_SAMPLES_PER_CHANNEL,
                pop_scratch: vec![0.0; PLAYBACK_RING_MIN_SAMPLES * 2],
                upmix_scratch: Vec::with_capacity(PLAYBACK_RING_MIN_SAMPLES * 2),
            }),
            _ => None,
        };
        let mic = OpusAudioEncoder::new_microphone_mono()
            .ok()
            .map(|encoder| MicEncoderPipeline {
                encoder,
                pcm_accum: Vec::with_capacity(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2),
                encoded_scratch: Vec::with_capacity(256),
                seq: 1,
            });
        let playback = Arc::new(PlaybackShared {
            pipeline: Mutex::new(pipeline),
            producer: Mutex::new(()),
            queue: Mutex::new(VecDeque::with_capacity(64)),
            queue_changed: Condvar::new(),
            completed_id: Mutex::new(0),
            completion_changed: Condvar::new(),
            next_packet_id: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            playback_ring: LockFreeStereoRingBuffer::with_min_capacity(PLAYBACK_RING_MIN_SAMPLES),
            playback_fade: PlaybackFadeAtomics::new(),
            fade_generation: AtomicU64::new(0),
            local_muted: AtomicBool::new(false),
            mute_generation: AtomicU64::new(0),
            playout_cursor_us: AtomicU64::new(0),
            callback_quantum_frames: AtomicUsize::new(OPUS_FRAME_SAMPLES_PER_CHANNEL),
        });
        let worker_shared = Arc::clone(&playback);
        let worker = std::thread::Builder::new()
            .name("nndesk-audio-playout".to_owned())
            .spawn(move || playback_worker_main(worker_shared))
            .ok();
        Self {
            playback,
            mic_enabled: AtomicBool::new(false),
            mic: Mutex::new(mic),
            outbound_mic_queue: Mutex::new(VecDeque::with_capacity(MAX_OUTBOUND_MIC_PACKETS)),
            outbound_mic_notify: Notify::new(),
            playback_worker: Mutex::new(worker),
        }
    }

    /// 设置手机本地播放静音状态：静音时重置抖动缓冲并清空 `playback_ring` 残留的静音前 PCM 样本，
    /// 同时在 `push_opus_packet` 短路跳过 Opus 解码；既节省移动设备 CPU/电量，
    /// 又确保后续解除静音瞬间以新序号平滑锚定，绝不爆出最多 160ms 的静音前陈旧残音。
    pub fn set_local_muted(&self, muted: bool) {
        let was_muted = self.playback.local_muted.swap(muted, Ordering::AcqRel);
        if was_muted == muted {
            return;
        }
        self.playback.mute_generation.fetch_add(1, Ordering::AcqRel);
        if muted {
            // 与 worker 共用 producer 锁，清环不会与唯一 PCM 生产者并发写；RT 线程不参与此锁。
            let _producer = self
                .playback
                .producer
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            self.playback.playback_ring.clear();
            self.playback.playout_cursor_us.store(0, Ordering::Release);
            self.playback.playback_fade.reset();
            let mut guard = self
                .playback
                .pipeline
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(pipe) = guard.as_mut() {
                pipe.jitter_stereo = AdaptiveJitterBuffer::new(STREAM_AUDIO_SAMPLE_RATE, 2);
                pipe.jitter_mono = AdaptiveJitterBuffer::new(STREAM_AUDIO_SAMPLE_RATE, 1);
            }
        }
    }

    /// 返回当前本地静音状态。
    pub fn is_local_muted(&self) -> bool {
        self.playback.local_muted.load(Ordering::Acquire)
    }

    /// 设置手机麦克风上行开关（关闭时自动清空未满 10ms 的残余采集缓冲与待发队列）。
    pub fn set_mic_enabled(&self, enabled: bool) {
        self.mic_enabled.store(enabled, Ordering::Release);
        if !enabled {
            if let Some(m) = self.mic.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                m.pcm_accum.clear();
            }
            self.outbound_mic_queue
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
    }

    /// 返回麦克风上行是否已启用。
    pub fn is_mic_enabled(&self) -> bool {
        self.mic_enabled.load(Ordering::Acquire)
    }

    /// 兼容调用/确定性测试的同步入口；生产 Datagram pump 使用不等待的 `enqueue_opus_packet`。
    pub fn push_opus_packet(&self, seq: u32, channels: u8, frame_ms: u8, payload: &[u8]) {
        self.push_opus_packet_at(seq, channels, frame_ms, payload, monotonic_now_us());
    }

    /// 生产网络入口：只做有界入队，不等待解码，避免 Datagram pump 被音频 worker 反压。
    pub fn enqueue_opus_packet(&self, seq: u32, channels: u8, frame_ms: u8, payload: &[u8]) {
        self.enqueue_opus_packet_at(seq, channels, frame_ms, payload, monotonic_now_us());
    }

    /// 与 `enqueue_opus_packet` 相同但显式指定到达时间；不等待 worker。
    pub fn enqueue_opus_packet_at(
        &self,
        seq: u32,
        channels: u8,
        frame_ms: u8,
        payload: &[u8],
        arrival_us: u64,
    ) {
        if payload.is_empty()
            || self.is_local_muted()
            || self.playback.shutdown.load(Ordering::Acquire)
        {
            return;
        }
        let id = self.playback.next_packet_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.enqueue_playback_packet(PendingOpusPacket {
            id,
            seq,
            channels,
            frame_ms,
            payload: payload.to_vec(),
            arrival_us,
            mute_generation: self.playback.mute_generation.load(Ordering::Acquire),
        });
    }

    /// 带显式单调到达时间的入队入口，供确定性时序测试和需要重放时间的调用方使用。
    pub fn push_opus_packet_at(
        &self,
        seq: u32,
        channels: u8,
        frame_ms: u8,
        payload: &[u8],
        arrival_us: u64,
    ) {
        if payload.is_empty()
            || self.is_local_muted()
            || self.playback.shutdown.load(Ordering::Acquire)
        {
            return;
        }
        let id = self.playback.next_packet_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.enqueue_playback_packet_and_wait(PendingOpusPacket {
            id,
            seq,
            channels,
            frame_ms,
            payload: payload.to_vec(),
            arrival_us,
            mute_generation: self.playback.mute_generation.load(Ordering::Acquire),
        });
    }

    fn enqueue_playback_packet(&self, packet: PendingOpusPacket) {
        let mut queue = self
            .playback
            .queue
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if queue.len() >= 64
            && let Some(dropped) = queue.pop_front()
        {
            self.playback.complete(dropped.id);
        }
        queue.push_back(packet);
        drop(queue);
        self.playback.queue_changed.notify_one();
    }

    fn enqueue_playback_packet_and_wait(&self, packet: PendingOpusPacket) {
        let id = packet.id;
        self.enqueue_playback_packet(packet);
        // 只等待专用 worker 的处理回执；Opus/PLC/FEC 仍发生在线程内，调用线程不执行任何解码。
        let mut completed = self
            .playback
            .completed_id
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        while *completed < id && !self.playback.shutdown.load(Ordering::Acquire) {
            let (next, timeout) = self
                .playback
                .completion_changed
                .wait_timeout(completed, Duration::from_millis(250))
                .unwrap_or_else(|p| p.into_inner());
            completed = next;
            if timeout.timed_out() && *completed < id {
                break;
            }
        }
    }

    /// 测试/诊断用屏障：空控制包不进抖动缓冲，但可确保此前的 worker refill 已完成。
    #[doc(hidden)]
    pub fn synchronize_playout_worker(&self) {
        if self.playback.shutdown.load(Ordering::Acquire) {
            return;
        }
        let id = self.playback.next_packet_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.enqueue_playback_packet_and_wait(PendingOpusPacket {
            id,
            seq: 0,
            channels: 2,
            frame_ms: 10,
            payload: Vec::new(),
            arrival_us: monotonic_now_us(),
            mute_generation: self.playback.mute_generation.load(Ordering::Acquire),
        });
    }

    /// 测试用显式推进，避免用真实睡眠模拟声卡播放截止时间。
    #[doc(hidden)]
    pub fn advance_playout_cursor_for_test(&self, frames: usize) {
        self.advance_playout_cursor(frames);
    }

    /// 测试用时钟定位；生产代码只通过 RT 回调推进，绝不直接写这个值。
    #[doc(hidden)]
    pub fn set_playout_cursor_for_test(&self, cursor_us: u64) {
        self.playback
            .playout_cursor_us
            .store(cursor_us, Ordering::Release);
    }

    /// 返回 `(received, late_dropped, plc_frames)`，供乱序/截止时间回归断言。
    #[doc(hidden)]
    pub fn playback_stats_for_test(&self) -> (u64, u64, u64) {
        let _producer = self
            .playback
            .producer
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let guard = self
            .playback
            .pipeline
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(pipe) = guard.as_ref() else {
            return (0, 0, 0);
        };
        if pipe.active_channels == 1 {
            let stats = pipe.jitter_mono.stats();
            (
                stats.received_packets,
                stats.late_dropped_packets,
                stats.plc_concealed_frames,
            )
        } else {
            let stats = pipe.jitter_stereo.stats();
            (
                stats.received_packets,
                stats.late_dropped_packets,
                stats.plc_concealed_frames,
            )
        }
    }

    /// 读取渐变时同时检查 mute 代次，避免控制线程 reset 与 RT 回调留下旧斜坡。
    fn load_playback_fade(&self) -> (PlaybackFadeCursor, u64) {
        let generation = self.playback.mute_generation.load(Ordering::Acquire);
        let cursor = if self.playback.fade_generation.load(Ordering::Acquire) != generation {
            PlaybackFadeCursor::new()
        } else {
            self.playback.playback_fade.load()
        };
        (cursor, generation)
    }

    fn store_playback_fade(&self, cursor: &PlaybackFadeCursor, generation: u64) {
        self.playback.playback_fade.store(cursor);
        self.playback
            .fade_generation
            .store(generation, Ordering::Release);
    }

    /// RT 消费线程只推进原子 playout 时钟；0 表示尚未收到首包，不能被空回调伪初始化。
    fn advance_playout_cursor(&self, frames: usize) {
        let delta_us =
            (frames as u64).saturating_mul(1_000_000) / u64::from(STREAM_AUDIO_SAMPLE_RATE);
        let mut current = self.playback.playout_cursor_us.load(Ordering::Acquire);
        while current != 0 {
            let next = current.saturating_add(delta_us);
            match self.playback.playout_cursor_us.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }

    /// iOS 硬实时回调：仅无锁环读取、栈数组和原子渐变/时钟操作，绝不触发 jitter、Opus、PLC 或分配。
    pub fn pull_playback_f32_planar(&self, out_left: &mut [f32], out_right: &mut [f32]) -> usize {
        let target_frames = out_left.len().min(out_right.len());
        if target_frames == 0 {
            return 0;
        }
        self.playback
            .callback_quantum_frames
            .store(target_frames.max(1), Ordering::Release);
        if self.is_local_muted() {
            out_left[..target_frames].fill(0.0);
            out_right[..target_frames].fill(0.0);
            return 0;
        }

        let (mut cursor, fade_generation) = self.load_playback_fade();
        let mut stack_interleaved = [0.0_f32; REALTIME_PULL_STACK_SAMPLES];
        let max_batch_frames = REALTIME_PULL_STACK_SAMPLES / 2;
        let mut popped_frames_total = 0usize;
        while popped_frames_total < target_frames {
            let batch_frames = (target_frames - popped_frames_total).min(max_batch_frames);
            let got_samples = self
                .playback
                .playback_ring
                .pop_slice(&mut stack_interleaved[..batch_frames * 2]);
            let got_frames = got_samples / 2;
            if got_frames == 0 {
                break;
            }
            for i in 0..got_frames {
                let raw_l = sanitize_unit_f32(stack_interleaved[i * 2]);
                let raw_r = sanitize_unit_f32(stack_interleaved[i * 2 + 1]);
                let (l, r) = cursor.write_data(raw_l, raw_r);
                out_left[popped_frames_total + i] = l;
                out_right[popped_frames_total + i] = r;
            }
            popped_frames_total += got_frames;
            if got_frames < batch_frames {
                break;
            }
        }
        if popped_frames_total < target_frames {
            for idx in popped_frames_total..target_frames {
                let (l, r) = cursor.write_underrun();
                out_left[idx] = l;
                out_right[idx] = r;
            }
        }
        self.store_playback_fade(&cursor, fade_generation);
        self.advance_playout_cursor(target_frames);
        popped_frames_total
    }

    /// Android 硬实时回调：同样只读无锁环并写固定调用方切片，欠载由外层 5ms fade 补齐。
    pub fn pull_playback_pcm16(&self, out_interleaved: &mut [i16]) -> usize {
        let frames = out_interleaved.len() / 2;
        if frames == 0 {
            return 0;
        }
        self.playback
            .callback_quantum_frames
            .store(frames.max(1), Ordering::Release);
        if self.is_local_muted() {
            out_interleaved.fill(0);
            return frames;
        }

        let needed_samples = frames * 2;
        let (mut cursor, fade_generation) = self.load_playback_fade();
        let mut stack_f32 = [0.0_f32; REALTIME_PULL_STACK_SAMPLES];
        let mut written_samples = 0usize;
        while written_samples < needed_samples {
            let chunk = (needed_samples - written_samples).min(REALTIME_PULL_STACK_SAMPLES);
            let got = self
                .playback
                .playback_ring
                .pop_slice(&mut stack_f32[..chunk]);
            if got == 0 {
                break;
            }
            let got_aligned = got & !1;
            for i in 0..(got_aligned / 2) {
                let raw_l = sanitize_unit_f32(stack_f32[i * 2]);
                let raw_r = sanitize_unit_f32(stack_f32[i * 2 + 1]);
                let (l, r) = cursor.write_data(raw_l, raw_r);
                out_interleaved[written_samples + i * 2] = (l * 32_767.0).round() as i16;
                out_interleaved[written_samples + i * 2 + 1] = (r * 32_767.0).round() as i16;
            }
            written_samples += got_aligned;
            if got < chunk {
                break;
            }
        }

        let written_frames = written_samples / 2;
        for frame_idx in written_frames..frames {
            let (l, r) = cursor.write_underrun();
            out_interleaved[frame_idx * 2] = (l * 32_767.0).round() as i16;
            out_interleaved[frame_idx * 2 + 1] = (r * 32_767.0).round() as i16;
        }
        self.store_playback_fade(&cursor, fade_generation);
        self.advance_playout_cursor(frames);
        frames
    }

    /// 推入 Android `AudioRecord` 采集的 48kHz 单声道 `i16` 麦克风样本，每攒满 480 样本（10ms）编码一包 `MicAudio`。
    pub fn push_mic_pcm16(&self, mono_samples: &[i16]) -> bool {
        if !self.is_mic_enabled() || mono_samples.is_empty() {
            return false;
        }
        let mut produced = false;
        {
            let mut guard = self.mic.lock().unwrap_or_else(|p| p.into_inner());
            let Some(pipe) = guard.as_mut() else {
                return false;
            };
            pipe.pcm_accum.extend(
                mono_samples
                    .iter()
                    .map(|&s| (f32::from(s) / 32_768.0).clamp(-1.0, 1.0)),
            );

            while pipe.pcm_accum.len() >= OPUS_FRAME_SAMPLES_PER_CHANNEL {
                let ok = pipe
                    .encoder
                    .encode_10ms_frame(
                        &pipe.pcm_accum[..OPUS_FRAME_SAMPLES_PER_CHANNEL],
                        &mut pipe.encoded_scratch,
                    )
                    .is_ok();
                pipe.pcm_accum.drain(..OPUS_FRAME_SAMPLES_PER_CHANNEL);
                if ok && !pipe.encoded_scratch.is_empty() {
                    let pkt = DatagramPacket::MicAudio {
                        seq: pipe.seq,
                        timestamp_us: now_micros(),
                        channels: 1,
                        frame_ms: OPUS_AUDIO_FRAME_MS,
                        payload: pipe.encoded_scratch.clone(),
                    };
                    pipe.seq = pipe.seq.wrapping_add(1);
                    let mut q = self
                        .outbound_mic_queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if q.len() >= MAX_OUTBOUND_MIC_PACKETS {
                        q.pop_front();
                    }
                    q.push_back(pkt);
                    produced = true;
                }
            }
        }
        if produced {
            self.outbound_mic_notify.notify_one();
        }
        produced
    }

    /// 弹出下一包已编码待发送的麦克风 `DatagramPacket::MicAudio`（供发送泵与确定性测试共用）。
    pub fn pop_outbound_mic_datagram(&self) -> Option<DatagramPacket> {
        self.outbound_mic_queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
    }

    /// 返回麦克风上行队列唤醒通知器。
    pub fn mic_outbound_notify(&self) -> &Notify {
        &self.outbound_mic_notify
    }
}

impl Drop for MobileAudioEngine {
    fn drop(&mut self) {
        self.playback.shutdown.store(true, Ordering::Release);
        self.playback.queue_changed.notify_all();
        self.playback.completion_changed.notify_all();
        if let Some(worker) = self
            .playback_worker
            .get_mut()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            let _ = worker.join();
        }
    }
}

fn sanitize_unit_f32(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn monotonic_now_us() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_micros()
        .min(u128::from(u64::MAX)) as u64
}

fn active_buffered_frames(pipe: &PlaybackJitterPipeline) -> usize {
    if pipe.active_channels == 1 {
        pipe.jitter_mono.buffered_pcm_frames()
    } else {
        pipe.jitter_stereo.buffered_pcm_frames()
    }
}

fn active_plc_frames(pipe: &PlaybackJitterPipeline) -> u64 {
    if pipe.active_channels == 1 {
        pipe.jitter_mono.stats().plc_concealed_frames
    } else {
        pipe.jitter_stereo.stats().plc_concealed_frames
    }
}

fn active_sequence_resets(pipe: &PlaybackJitterPipeline) -> u64 {
    if pipe.active_channels == 1 {
        pipe.jitter_mono.stats().sequence_resets
    } else {
        pipe.jitter_stereo.stats().sequence_resets
    }
}

fn active_target_frames(pipe: &PlaybackJitterPipeline) -> usize {
    if pipe.active_channels == 1 {
        pipe.jitter_mono.target_delay_frames()
    } else {
        pipe.jitter_stereo.target_delay_frames()
    }
}

fn active_is_playing(pipe: &PlaybackJitterPipeline) -> bool {
    if pipe.active_channels == 1 {
        pipe.jitter_mono.is_playing()
    } else {
        pipe.jitter_stereo.is_playing()
    }
}

fn push_packet_to_worker(pipe: &mut PlaybackJitterPipeline, packet: &PendingOpusPacket) {
    if packet.channels == 1 {
        pipe.active_channels = 1;
        let _ = pipe.jitter_mono.push_packet_at(
            packet.seq,
            packet.frame_ms,
            &packet.payload,
            packet.arrival_us,
            &mut pipe.decoder_mono,
        );
    } else {
        pipe.active_channels = 2;
        let _ = pipe.jitter_stereo.push_packet_at(
            packet.seq,
            packet.frame_ms,
            &packet.payload,
            packet.arrival_us,
            &mut pipe.decoder_stereo,
        );
    }
}

fn initial_playout_cursor(pipe: &PlaybackJitterPipeline, arrival_us: u64) -> u64 {
    let target_us = (active_target_frames(pipe) as u64).saturating_mul(1_000_000)
        / u64::from(STREAM_AUDIO_SAMPLE_RATE);
    arrival_us.saturating_add(target_us)
}

/// worker 唯一负责把抖动缓冲中的 PCM/FEC/PLC 移入 SPSC 环；RT 线程永远不调用此函数。
fn refill_playout_worker(
    pipe: &mut PlaybackJitterPipeline,
    shared: &PlaybackShared,
    last_zero_buffer_cursor: &mut Option<u64>,
) {
    let cursor = shared.playout_cursor_us.load(Ordering::Acquire);
    if cursor == 0 || shared.local_muted.load(Ordering::Acquire) {
        return;
    }
    let quantum = shared
        .callback_quantum_frames
        .load(Ordering::Acquire)
        .max(1);
    if pipe.callback_quantum_frames != quantum {
        pipe.jitter_stereo.set_callback_quantum_frames(quantum);
        pipe.jitter_mono.set_callback_quantum_frames(quantum);
        pipe.callback_quantum_frames = quantum;
    }

    for _ in 0..12 {
        let free_frames =
            PLAYBACK_RING_MIN_SAMPLES.saturating_sub(shared.playback_ring.available_read()) / 2;
        if free_frames < 2 {
            break;
        }
        let buffered = active_buffered_frames(pipe);
        let request_frames = if buffered > 0 {
            buffered
                .min(free_frames)
                .min(OPUS_FRAME_SAMPLES_PER_CHANNEL * 4)
        } else {
            // 同一 playout 时钟最多进入一次零缓冲补帧；正常 PCM 仍可继续排空。
            if *last_zero_buffer_cursor == Some(cursor) {
                break;
            }
            free_frames.min(OPUS_FRAME_SAMPLES_PER_CHANNEL * 2)
        };
        if request_frames == 0 {
            break;
        }
        let before_plc = active_plc_frames(pipe);
        let produced = if pipe.active_channels == 1 {
            pipe.pop_scratch.resize(request_frames, 0.0);
            pipe.jitter_mono
                .pop_available_at(
                    &mut pipe.pop_scratch[..request_frames],
                    cursor,
                    &mut pipe.decoder_mono,
                )
                .unwrap_or(0)
        } else {
            pipe.pop_scratch.resize(request_frames * 2, 0.0);
            pipe.jitter_stereo
                .pop_available_at(
                    &mut pipe.pop_scratch[..request_frames * 2],
                    cursor,
                    &mut pipe.decoder_stereo,
                )
                .unwrap_or(0)
        };
        if active_plc_frames(pipe) != before_plc || buffered == 0 {
            *last_zero_buffer_cursor = Some(cursor);
        }
        if produced == 0 {
            break;
        }
        let written = if pipe.active_channels == 1 {
            pipe.upmix_scratch.clear();
            pipe.upmix_scratch.reserve(produced.saturating_mul(2));
            for &mono in &pipe.pop_scratch[..produced] {
                pipe.upmix_scratch.push(mono);
                pipe.upmix_scratch.push(mono);
            }
            shared.playback_ring.push_slice(&pipe.upmix_scratch)
        } else {
            shared
                .playback_ring
                .push_slice(&pipe.pop_scratch[..produced * 2])
        };
        if written == 0 {
            break;
        }
        if buffered > 0 && produced < request_frames {
            break;
        }
    }
}

fn playback_worker_main(shared: Arc<PlaybackShared>) {
    let mut last_channels = 2u8;
    let mut last_sequence_resets = 0u64;
    let mut stream_arrival_us = 0u64;
    let mut last_zero_buffer_cursor = None;
    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let packets = {
            let mut queue = shared.queue.lock().unwrap_or_else(|p| p.into_inner());
            if queue.is_empty() {
                let (next, _) = shared
                    .queue_changed
                    .wait_timeout(queue, Duration::from_millis(2))
                    .unwrap_or_else(|p| p.into_inner());
                queue = next;
            }
            std::mem::take(&mut *queue)
        };
        if shared.shutdown.load(Ordering::Acquire) {
            for packet in packets {
                shared.complete(packet.id);
            }
            break;
        }

        // producer 锁只在 worker/控制线程之间使用，RT 消费者不获取它。
        let _producer = shared.producer.lock().unwrap_or_else(|p| p.into_inner());
        if shared.local_muted.load(Ordering::Acquire) {
            for packet in packets {
                shared.complete(packet.id);
            }
            continue;
        }
        let mut pipeline_guard = shared.pipeline.lock().unwrap_or_else(|p| p.into_inner());
        let Some(pipe) = pipeline_guard.as_mut() else {
            for packet in packets {
                shared.complete(packet.id);
            }
            continue;
        };
        for packet in &packets {
            if packet.payload.is_empty()
                || packet.mute_generation != shared.mute_generation.load(Ordering::Acquire)
            {
                continue;
            }
            push_packet_to_worker(pipe, packet);
            let resets = active_sequence_resets(pipe);
            if shared.playout_cursor_us.load(Ordering::Acquire) == 0
                || pipe.active_channels != last_channels
                || resets != last_sequence_resets
            {
                stream_arrival_us = packet.arrival_us;
                shared.playout_cursor_us.store(
                    initial_playout_cursor(pipe, packet.arrival_us),
                    Ordering::Release,
                );
                last_zero_buffer_cursor = None;
            } else if !active_is_playing(pipe) {
                // 起播前自适应目标变化只调整“何时开始”的 deadline；一旦 playing，时钟仅由 RT 推进。
                let proposed = initial_playout_cursor(pipe, stream_arrival_us);
                let current = shared.playout_cursor_us.load(Ordering::Acquire);
                if proposed > current {
                    shared.playout_cursor_us.store(proposed, Ordering::Release);
                    last_zero_buffer_cursor = None;
                }
            }
            last_channels = pipe.active_channels;
            last_sequence_resets = resets;
        }
        refill_playout_worker(pipe, &shared, &mut last_zero_buffer_cursor);
        for packet in packets {
            shared.complete(packet.id);
        }
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_fade_cursor_applies_exact_5ms_underrun_and_resume_ramps() {
        let mut cursor = PlaybackFadeCursor::new();
        for _ in 0..8 {
            let (l, r) = cursor.write_data(0.5, -0.25);
            assert!((l - 0.5).abs() < 1e-6 && (r + 0.25).abs() < 1e-6);
        }
        let (first_l, first_r) = cursor.write_underrun();
        assert!((first_l - 0.5 * 239.0 / 240.0).abs() < 1e-6);
        assert!((first_r + 0.25 * 239.0 / 240.0).abs() < 1e-6);
        let mut previous = first_l.abs();
        for _ in 1..PLAYBACK_FADE_FRAMES {
            let (l, _) = cursor.write_underrun();
            assert!(l.abs() <= previous + 1e-6, "fade must be monotonic");
            previous = l.abs();
        }
        assert!(
            previous.abs() < 1e-6,
            "fade must reach zero after 240 frames"
        );
        let (stayed_l, _) = cursor.write_underrun();
        assert_eq!(stayed_l, 0.0);

        // 恢复播放时从零平滑淡入，第一个样本不出现 0 -> 0.5 硬阶跃。
        let (resume_l, _) = cursor.write_data(0.5, 0.5);
        assert!(
            resume_l > 0.0 && resume_l < 0.01,
            "resume ramp too abrupt: {resume_l}"
        );
        let mut last = resume_l;
        for _ in 1..PLAYBACK_FADE_FRAMES {
            let (l, _) = cursor.write_data(0.5, 0.5);
            assert!(l >= last - 1e-6);
            last = l;
        }
        assert!((last - 0.5).abs() < 1e-6);
    }
}
