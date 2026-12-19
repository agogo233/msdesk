// @author kongweiguang
package com.nndesk.mobile.bridge

import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build
import com.nndesk.mobile.core.NnDeskNativeBridge
import org.json.JSONArray
import org.json.JSONObject

/**
 * Android 真实 `MediaCodecList` 探测结果（对应 Rust `AndroidVideoCodecCapabilities` JSON 协议）。
 *
 * 设计原因：Rust 无法在宿主单测中调用 Android Framework，必须由 Kotlin 在启动时探测真实解码器组件
 * 与能力上限并通过 JNI 注入；未注入时 Rust 使用保守安全默认值，避免虚构厂商私有键导致 P50 Pro 黑屏。
 */
data class AndroidVideoCodecCapabilityReport(
    val h264Supported: Boolean,
    val hevcSupported: Boolean,
    val maxWidth: Int,
    val maxHeight: Int,
    val maxFps: Int,
    val h264HardwareDecoders: List<String>,
    val h264SoftwareDecoders: List<String>,
    val hevcHardwareDecoders: List<String>,
    val hevcSoftwareDecoders: List<String>,
) {
    /** 序列化为 Rust 侧 `serde_json` 严格匹配的字段名与数组结构。 */
    fun toJson(): String = JSONObject().apply {
        put("h264_supported", h264Supported)
        put("hevc_supported", hevcSupported)
        put("max_width", maxWidth)
        put("max_height", maxHeight)
        put("max_fps", maxFps)
        put("h264_hardware_decoders", JSONArray(h264HardwareDecoders))
        put("h264_software_decoders", JSONArray(h264SoftwareDecoders))
        put("hevc_hardware_decoders", JSONArray(hevcHardwareDecoders))
        put("hevc_software_decoders", JSONArray(hevcSoftwareDecoders))
    }.toString()
}

/** 真实 `MediaCodecList` 能力探针：启动时注入 Rust，并在连接协商前供诊断 UI 读取。 */
object AndroidVideoCodecProbe {
    const val MIME_H264 = "video/avc"
    const val MIME_HEVC = "video/hevc"

    @Volatile
    private var lastReport: AndroidVideoCodecCapabilityReport? = null

    /** 最近一次探测结果（尚未探测时为 `null`）。 */
    fun lastReportOrNull(): AndroidVideoCodecCapabilityReport? = lastReport

    /**
     * 执行真实 `MediaCodecList(REGULAR_CODECS)` 探测并注入 Rust 能力表。
     *
     * 探测失败时保留 Rust 安全默认值并返回 `null`，绝不阻塞应用启动或让连接失败。
     */
    fun probeAndPublish(): AndroidVideoCodecCapabilityReport? {
        val report = runCatching { probe() }.getOrNull() ?: return null
        lastReport = report
        runCatching {
            NnDeskNativeBridge.nativeSetAndroidVideoCodecCapabilities(report.toJson())
        }
        return report
    }

    /** 遍历系统真实解码器组件，按 MIME 收集硬件/软件候选名与综合尺寸帧率上限。 */
    fun probe(): AndroidVideoCodecCapabilityReport {
        val codecInfos = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
        val h264Hardware = mutableListOf<String>()
        val h264Software = mutableListOf<String>()
        val hevcHardware = mutableListOf<String>()
        val hevcSoftware = mutableListOf<String>()
        var maxWidth = 0
        var maxHeight = 0
        var maxFps = 0

        for (info in codecInfos) {
            if (info.isEncoder) continue
            val name = info.name ?: continue
            val software = isSoftwareDecoderName(
                name = name,
                isSoftwareOnly = Build.VERSION.SDK_INT >= 29 && info.isSoftwareOnly,
                isHardwareAccelerated = Build.VERSION.SDK_INT >= 29 && info.isHardwareAccelerated,
            )
            for (mime in listOf(MIME_H264, MIME_HEVC)) {
                if (!info.supportedTypes.any { it.equals(mime, ignoreCase = true) }) continue
                val video = runCatching {
                    info.getCapabilitiesForType(mime).videoCapabilities
                }.getOrNull() ?: continue
                val width = runCatching { video.supportedWidths.upper }.getOrNull() ?: continue
                val height = runCatching { video.supportedHeights.upper }.getOrNull() ?: continue
                val fps = runCatching {
                    val range = video.getSupportedFrameRatesFor(
                        width.coerceAtMost(1920),
                        height.coerceAtMost(1080),
                    )
                    range.upper.toInt()
                }.getOrNull() ?: 60
                if (!runCatching { video.isSizeSupported(1280, 720) }.getOrDefault(false)) continue
                maxWidth = maxOf(maxWidth, width)
                maxHeight = maxOf(maxHeight, height)
                maxFps = maxOf(maxFps, fps)
                val bucket = when {
                    mime == MIME_H264 && software -> h264Software
                    mime == MIME_H264 -> h264Hardware
                    software -> hevcSoftware
                    else -> hevcHardware
                }
                if (name !in bucket) bucket += name
            }
        }
        return AndroidVideoCodecCapabilityReport(
            h264Supported = h264Hardware.isNotEmpty() || h264Software.isNotEmpty(),
            hevcSupported = hevcHardware.isNotEmpty() || hevcSoftware.isNotEmpty(),
            maxWidth = maxWidth.takeIf { it > 0 }?.coerceIn(640, 3840) ?: 1920,
            maxHeight = maxHeight.takeIf { it > 0 }?.coerceIn(360, 2160) ?: 1080,
            maxFps = maxFps.takeIf { it > 0 }?.coerceIn(30, 144) ?: 60,
            h264HardwareDecoders = h264Hardware,
            h264SoftwareDecoders = h264Software,
            hevcHardwareDecoders = hevcHardware,
            hevcSoftwareDecoders = hevcSoftware,
        )
    }

    /**
     * 判定解码器是否软件实现：优先使用 API 29+ 真实标志；旧系统/未知组件按 AOSP 软件命名前缀兜底。
     * 该函数保持纯粹以便 JVM 单测覆盖真实机无法枚举的厂商命名组合。
     */
    internal fun isSoftwareDecoderName(
        name: String,
        isSoftwareOnly: Boolean,
        isHardwareAccelerated: Boolean,
    ): Boolean {
        if (isSoftwareOnly) return true
        if (isHardwareAccelerated) return false
        val lower = name.lowercase()
        return lower.startsWith("c2.android.") ||
            lower.startsWith("omx.google.") ||
            lower.startsWith("omx.android.") ||
            lower.startsWith("c2.google.") ||
            lower.contains(".sw.") ||
            lower.endsWith(".software")
    }
}
