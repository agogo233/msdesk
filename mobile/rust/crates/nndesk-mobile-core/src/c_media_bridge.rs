//! 面向 iOS / Apple 宿主实时音频线程（`AVAudioSourceNode` / `AVAudioEngine`）的零锁 C-ABI 桥接模块。
//!
//! 设计原因与约束：
//! - CoreAudio 渲染回调属于硬实时（Hard Real-Time）线程，严禁每次回调竞争全局 `RwLock` 查表或 `Mutex` 锁；
//! - `nndesk_session_retain_audio_handle` 在建链阶段执行一次查表并将 `Arc<MobileAudioEngine>` 提升为裸强引用指针，
//!   使后续每秒数百次的 `nndesk_audio_pull_f32_planar` 直接解引用无锁环形缓冲，实现零锁、零查表、零堆分配；
//! - 宿主在停用 `AVAudioEngine` 音频节点后必须调用一次 `nndesk_audio_release_handle` 归还引用计数，杜绝悬垂与泄漏。
//!
//! @author kongweiguang

use std::{ffi::c_void, ptr, slice, sync::Arc};

use crate::{media::audio_engine::MobileAudioEngine, session::lookup_session_media_engine};

/// 根据会话整数句柄一次性提取并递增会话 `MobileAudioEngine` 强引用计数，返回供实时线程直接持有的不透明句柄。
/// 若 `session_handle` 无效或对应会话已销毁，返回空指针 `NULL`。
///
/// # Safety
/// 返回的非空指针必须且只能由 `nndesk_audio_release_handle` 在所有并发音频回调停止后释放一次。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nndesk_session_retain_audio_handle(session_handle: u64) -> *mut c_void {
    let Ok(handle_id) = i64::try_from(session_handle) else {
        return ptr::null_mut();
    };
    let Some(engine) = lookup_session_media_engine(handle_id) else {
        return ptr::null_mut();
    };
    let audio_arc: Arc<MobileAudioEngine> = engine.audio_arc();
    Arc::into_raw(audio_arc).cast::<c_void>().cast_mut()
}

/// 释放由 `nndesk_session_retain_audio_handle` 获取的音频引擎句柄；传入 `NULL` 时安全空操作。
///
/// # Safety
/// - `audio_ptr` 必须来源于 `nndesk_session_retain_audio_handle` 或为 `NULL`；
/// - 调用前必须已彻底停止 `AVAudioSourceNode` 等并发音频读写线程，且同一指针严禁重复释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nndesk_audio_release_handle(audio_ptr: *mut c_void) {
    if audio_ptr.is_null() {
        return;
    }
    // SAFETY: 调用方保证该非空指针由 `Arc::into_raw` 产生且不再被任何线程并发使用。
    unsafe {
        drop(Arc::from_raw(audio_ptr.cast::<MobileAudioEngine>()));
    }
}

/// 从无锁播放环批量拉取 48kHz 双声道非交错平面 `f32` 样本写入 `out_left` 与 `out_right`。
/// 始终将 `[0..frame_count]` 完整初始化（欠载或静音帧自动填 `0.0`），返回本次实际弹出的有效音频帧数。
///
/// # Safety
/// - `audio_ptr` 必须为有效保留句柄或 `NULL`；
/// - 当 `frame_count > 0` 时，非空的 `out_left` 与 `out_right` 必须指向互不重叠且至少可写 `frame_count` 个 `f32` 的连续内存。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nndesk_audio_pull_f32_planar(
    audio_ptr: *const c_void,
    out_left: *mut f32,
    out_right: *mut f32,
    frame_count: usize,
) -> usize {
    if frame_count == 0 {
        return 0;
    }
    if audio_ptr.is_null()
        || out_left.is_null()
        || out_right.is_null()
        || ptr::eq(out_left, out_right)
    {
        // 即使句柄为空或参数退化，也将已提供的输出平面清零，杜绝 CoreAudio 播放未初始化噪声。
        if !out_left.is_null() {
            // SAFETY: 调用方保证非空 `out_left` 可写 `frame_count` 个 `f32`。
            unsafe { slice::from_raw_parts_mut(out_left, frame_count) }.fill(0.0);
        }
        if !out_right.is_null() && !ptr::eq(out_left, out_right) {
            // SAFETY: 调用方保证非空且不与 `out_left` 别名的 `out_right` 可写 `frame_count` 个 `f32`。
            unsafe { slice::from_raw_parts_mut(out_right, frame_count) }.fill(0.0);
        }
        return 0;
    }
    // SAFETY: `audio_ptr` 为有效保留句柄，`out_left` 与 `out_right` 非空、互不别名且各具备 `frame_count` 长度。
    let audio = unsafe { &*audio_ptr.cast::<MobileAudioEngine>() };
    let left_slice = unsafe { slice::from_raw_parts_mut(out_left, frame_count) };
    let right_slice = unsafe { slice::from_raw_parts_mut(out_right, frame_count) };
    audio.pull_playback_f32_planar(left_slice, right_slice)
}

/// 推入经宿主重采样后的 48kHz 单声道 `i16` 麦克风样本；满 10ms（480 样本）编码入队时返回 `true`。
///
/// # Safety
/// - `audio_ptr` 必须为有效保留句柄或 `NULL`；
/// - 当 `sample_count > 0` 时，非空 `mono_samples` 必须指向至少可读 `sample_count` 个 `i16` 的连续内存。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nndesk_audio_push_mic_pcm16(
    audio_ptr: *const c_void,
    mono_samples: *const i16,
    sample_count: usize,
) -> bool {
    if audio_ptr.is_null() || mono_samples.is_null() || sample_count == 0 {
        return false;
    }
    // SAFETY: `audio_ptr` 为有效保留句柄，`mono_samples` 非空且至少可读 `sample_count` 个元素。
    let audio = unsafe { &*audio_ptr.cast::<MobileAudioEngine>() };
    let samples = unsafe { slice::from_raw_parts(mono_samples, sample_count) };
    audio.push_mic_pcm16(samples)
}
