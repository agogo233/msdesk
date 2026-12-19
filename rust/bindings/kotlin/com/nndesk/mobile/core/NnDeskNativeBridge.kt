// @author kongweiguang
package com.nndesk.mobile.core

import android.content.Context
import android.view.Surface
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 极薄 JNI 零拷贝媒体与底层 Android 上下文桥接器（与 UniFFI 生成的同包控制面配合使用）。
 *
 * 设计原因与约束：
 * - 视频帧绝不经过 Kotlin/ByteArray：直接将原生 `Surface` 交由 Rust NDK `ANativeWindow` + `AMediaCodec` 零拷贝渲染；
 * - 音频采用预分配 `ShortArray` 区域拷贝读写 Rust 无锁环形缓冲，消除 10ms 实时线程 GC 抖动；
 * - 启动时一次性注入 `ApplicationContext` 初始化 `ndk_context`，根治 `iroh` (`netdev`) 在 Android 上枚举网卡异常。
 */
object NnDeskNativeBridge {
    private val initialized = AtomicBoolean(false)

    /**
     * 幂等加载 `libnndesk_mobile_core.so` 并初始化 Android NDK 全局上下文与 `rustls` 提供器。
     */
    fun ensureInitialized(appContext: Context) {
        if (initialized.compareAndSet(false, true)) {
            System.loadLibrary("nndesk_mobile_core")
            nativeInitAndroidRuntime(appContext.applicationContext ?: appContext)
        }
    }

    /**
     * 注册全局 `ApplicationContext` 至 Rust `ndk_context` 并初始化 `rustls` `ring` 提供器。
     */
    @JvmStatic
    external fun nativeInitAndroidRuntime(appContext: Context)

    /**
     * 在 `SurfaceHolder.Callback.surfaceCreated` / `surfaceChanged` 时绑定原生 `Surface` 启动零拷贝硬解。
     */
    @JvmStatic
    external fun nativeAttachVideoSurface(
        sessionHandle: Long,
        surface: Surface,
        widthPx: Int,
        heightPx: Int,
    ): Long

    /**
     * 在 `SurfaceHolder.Callback.surfaceDestroyed` 时按 Surface 代次同步立即停机释放 `AMediaCodec` 与 `ANativeWindow`，杜绝退后台崩溃。
     * 传入旧代次时 Rust 侧忽略，避免旧 Surface 迟到的销毁回调拆掉刚重绑的新 Surface。
     */
    @JvmStatic
    external fun nativeDetachVideoSurface(sessionHandle: Long, surfaceGeneration: Long)

    /**
     * 注入 `MediaCodecList` 实测的编解码器能力 JSON，用于驱动四档降级、真实组件名选择与能力上报。
     */
    @JvmStatic
    external fun nativeSetAndroidVideoCodecCapabilities(capabilityJson: String)

    /**
     * 在 Choreographer `doFrame` 内同步读取当前 Surface 的 pending release 水位；无匹配帧返回 0。
     */
    @JvmStatic
    external fun nativeCaptureSurfaceReleaseWatermark(
        sessionHandle: Long,
        surfaceGeneration: Long,
    ): Long

    /**
     * 只提交 `cutoffWatermark` 及之前释放的帧；返回 `false` 表示代次失效、无匹配帧或 cutoff 为 0。
     */
    @JvmStatic
    external fun nativeCommitSurfacePresentation(
        sessionHandle: Long,
        surfaceGeneration: Long,
        cutoffWatermark: Long,
    ): Boolean

    /**
     * 从会话无锁音频缓冲拉取 48kHz 双声道交错 PCM16 播放帧（`outInterleavedPcm16.size >= framesPerChannel * 2`）。
     */
    @JvmStatic
    external fun nativePullPlaybackPcm16(
        sessionHandle: Long,
        outInterleavedPcm16: ShortArray,
        framesPerChannel: Int,
    ): Int

    /**
     * 向会话推入 48kHz 单声道麦克风采集 PCM16 样本，满 10ms（480 样本）自动编码发送 `MicAudio` Datagram。
     */
    @JvmStatic
    external fun nativePushMicPcm16(
        sessionHandle: Long,
        inMonoPcm16: ShortArray,
        samples: Int,
    ): Boolean
}
