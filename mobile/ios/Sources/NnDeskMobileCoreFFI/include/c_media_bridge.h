// @author kongweiguang
//
// nnDesk iOS / Apple 硬实时平面浮点音频与麦克风上行 C-ABI 桥接头文件。
// 与 Rust `crates/nndesk-mobile-core/src/c_media_bridge.rs` 导出符号一一对应。

#ifndef NNDESK_C_MEDIA_BRIDGE_H
#define NNDESK_C_MEDIA_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(__clang__)
#define NNDESK_NULLABLE _Nullable
#else
#define NNDESK_NULLABLE
#endif

#ifdef __cplusplus
extern "C" {
#endif

/// 根据 `MobileRemoteSession.sessionMediaHandle()` 返回的无符号会话句柄，
/// 一次性克隆并保留底层 `MobileAudioEngine` 强引用指针；会话无效或已释放时返回 `NULL`。
/// 实时音频线程持有该指针后无需再争抢全局注册表锁，停机后必须配对调用一次 `nndesk_audio_release_handle`。
void *NNDESK_NULLABLE nndesk_session_retain_audio_handle(uint64_t session_handle);

/// 归还并释放由 `nndesk_session_retain_audio_handle` 获取的音频句柄（传入 `NULL` 安全无操作）。
/// 调用前必须已停止 `AVAudioSourceNode` 等并发音频渲染回调。
void nndesk_audio_release_handle(void *NNDESK_NULLABLE audio_ptr);

/// 硬实时零锁、零堆分配拉取 48kHz 双声道非交错平面 `Float32` 播放样本。
/// 始终将 `out_left[0..frame_count]` 与 `out_right[0..frame_count]` 完整写满（欠载或静音态填 `0.0f`），
/// 返回本次实际从无锁环形缓冲弹出的有效音频帧数（`0..=frame_count`）。
size_t nndesk_audio_pull_f32_planar(
    const void *NNDESK_NULLABLE audio_ptr,
    float *NNDESK_NULLABLE out_left,
    float *NNDESK_NULLABLE out_right,
    size_t frame_count
);

/// 推入经重采样后的 48kHz 单声道 `Int16` 麦克风样本；满 10ms（480 样本）完成 Opus 编码入队时返回 `true`。
bool nndesk_audio_push_mic_pcm16(
    const void *NNDESK_NULLABLE audio_ptr,
    const int16_t *NNDESK_NULLABLE mono_samples,
    size_t sample_count
);

#ifdef __cplusplus
}
#endif

#endif // NNDESK_C_MEDIA_BRIDGE_H
