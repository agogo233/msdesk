// @author kongweiguang
package com.nndesk.mobile.bridge

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** 真实 MediaCodecList 探针的纯 JVM 契约测试（不伪造探测结果，也不依赖本机 Android 硬件）。 */
class AndroidVideoCodecProbeTest {
    @Test
    fun `software decoder classification uses framework flags then AOSP name fallback`() {
        assertTrue(AndroidVideoCodecProbe.isSoftwareDecoderName("vendor.decoder", isSoftwareOnly = true, isHardwareAccelerated = false))
        assertFalse(AndroidVideoCodecProbe.isSoftwareDecoderName("c2.qti.avc.decoder", isSoftwareOnly = false, isHardwareAccelerated = true))
        assertTrue(AndroidVideoCodecProbe.isSoftwareDecoderName("c2.android.avc.decoder", isSoftwareOnly = false, isHardwareAccelerated = false))
        assertTrue(AndroidVideoCodecProbe.isSoftwareDecoderName("OMX.google.h264.decoder", isSoftwareOnly = false, isHardwareAccelerated = false))
        assertTrue(AndroidVideoCodecProbe.isSoftwareDecoderName("vendor.sw.hevc", isSoftwareOnly = false, isHardwareAccelerated = false))
        assertFalse(AndroidVideoCodecProbe.isSoftwareDecoderName("c2.mtk.hevc.decoder", isSoftwareOnly = false, isHardwareAccelerated = false))
    }

    @Test
    fun `capability report json matches Rust serde field names and decoder buckets`() {
        val report = AndroidVideoCodecCapabilityReport(
            h264Supported = true,
            hevcSupported = true,
            maxWidth = 3840,
            maxHeight = 2160,
            maxFps = 60,
            h264HardwareDecoders = listOf("c2.qti.avc.decoder"),
            h264SoftwareDecoders = listOf("c2.android.avc.decoder"),
            hevcHardwareDecoders = listOf("c2.qti.hevc.decoder"),
            hevcSoftwareDecoders = listOf("c2.android.hevc.decoder"),
        )
        val json = JSONObject(report.toJson())
        assertTrue(json.getBoolean("h264_supported"))
        assertTrue(json.getBoolean("hevc_supported"))
        assertEquals(3840, json.getInt("max_width"))
        assertEquals(2160, json.getInt("max_height"))
        assertEquals(60, json.getInt("max_fps"))
        assertEquals("c2.qti.avc.decoder", json.getJSONArray("h264_hardware_decoders").getString(0))
        assertEquals("c2.android.avc.decoder", json.getJSONArray("h264_software_decoders").getString(0))
        assertEquals("c2.qti.hevc.decoder", json.getJSONArray("hevc_hardware_decoders").getString(0))
        assertEquals("c2.android.hevc.decoder", json.getJSONArray("hevc_software_decoders").getString(0))
    }
}
