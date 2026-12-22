// @author kongweiguang
package com.nndesk.mobile.ui.session

import kotlin.math.roundToInt

/**
 * 协议层归一化屏幕坐标（`0..=65535` 对应 `[0.0, 1.0]`），与 Rust `NormalizedCoord` 保持 1:1 数学同构。
 */
data class SessionNormalizedCoord(
    val x: Int,
    val y: Int,
) {
    /**
     * 还原为 `[0.0f, 1.0f]` 浮点单位坐标，供本地 0ms 光标层与桥接层共享。
     */
    fun toUnit(): Pair<Float, Float> {
        val ux = (x.coerceIn(0, MAX_USHORT) / MAX_USHORT.toFloat()).coerceIn(0f, 1f)
        val uy = (y.coerceIn(0, MAX_USHORT) / MAX_USHORT.toFloat()).coerceIn(0f, 1f)
        return ux to uy
    }

    /**
     * 将归一化坐标映射为远端显示器的整数像素坐标，采用与协议层完全一致的四舍五入整数算术，确保不越界。
     */
    fun toRemotePixel(remoteWidth: Int, remoteHeight: Int): Pair<Int, Int> {
        if (remoteWidth <= 0 || remoteHeight <= 0) {
            return 0 to 0
        }
        val maxX = (remoteWidth - 1).toLong()
        val maxY = (remoteHeight - 1).toLong()
        val half = MAX_USHORT.toLong() / 2L
        val px = ((x.coerceIn(0, MAX_USHORT).toLong() * maxX) + half) / MAX_USHORT.toLong()
        val py = ((y.coerceIn(0, MAX_USHORT).toLong() * maxY) + half) / MAX_USHORT.toLong()
        return px.toInt() to py.toInt()
    }

    companion object {
        const val MAX_USHORT: Int = 65535

        /**
         * 从 `[0.0f, 1.0f]` 单位浮点坐标安全夹紧转换；`NaN` 或无穷大归零以防越界漂移。
         */
        fun fromUnit(u: Float, v: Float): SessionNormalizedCoord {
            val nx = if (u.isFinite()) {
                (u.coerceIn(0f, 1f) * MAX_USHORT.toFloat()).roundToInt().coerceIn(0, MAX_USHORT)
            } else {
                0
            }
            val ny = if (v.isFinite()) {
                (v.coerceIn(0f, 1f) * MAX_USHORT.toFloat()).roundToInt().coerceIn(0, MAX_USHORT)
            } else {
                0
            }
            return SessionNormalizedCoord(nx, ny)
        }
    }
}

/**
 * 纯几何浮点矩形，规避 JVM 单元测试对 `android.graphics.RectF` 桩实现的依赖。
 */
data class SessionRect(
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
) {
    val right: Float get() = left + width
    val bottom: Float get() = top + height
    val centerX: Float get() = left + width * 0.5f
    val centerY: Float get() = top + height * 0.5f
    val isEmpty: Boolean get() = !width.isFinite() || !height.isFinite() || width <= 0f || height <= 0f

    /**
     * 判断点 `(x, y)` 是否落在有效矩形闭区间内。
     */
    fun contains(x: Float, y: Float): Boolean {
        if (isEmpty || !x.isFinite() || !y.isFinite()) return false
        return x >= left && x <= right && y >= top && y <= bottom
    }
}

/**
 * 会话画布的双指无级缩放（`1.0x – 4.0x`）与中心平移状态。
 * `panX`、`panY` 定义为视频中心相对全屏参考几何中心的像素偏移量。
 */
data class ViewportTransform(
    val zoom: Float = MIN_ZOOM,
    val panX: Float = 0f,
    val panY: Float = 0f,
) {
    val isZoomed: Boolean get() = zoom > 1.01f

    companion object {
        const val MIN_ZOOM: Float = 1.0f
        const val MAX_ZOOM: Float = 4.0f
    }
}

/**
 * 本地 0ms 光标在画布容器坐标系中的精确绘制边界，确保热点严格对齐目标点。
 */
data class CursorDrawBounds(
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
    val hotspotScreenX: Float,
    val hotspotScreenY: Float,
)
