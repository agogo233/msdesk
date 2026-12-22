// @author kongweiguang
package com.nndesk.mobile.ui.session

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * 远程桌面视口几何真值计算器：
 * 统一负责 Letterbox/Pillarbox 黑边扣除、`1.0x – 4.0x` 焦点缩放、底部键盘遮挡（`bottomOccludedPx`）感知下的
 * 视口平滑上移与 `1.0x` 垂直拖动边界夹紧、触控点归一化坐标正算及 0ms 本地光标屏幕坐标反算。
 */
class SessionViewportGeometry(
    val containerWidthPx: Float,
    val containerHeightPx: Float,
    rawRemoteWidth: Int,
    rawRemoteHeight: Int,
    rawTransform: ViewportTransform = ViewportTransform(),
    rawBottomOccludedPx: Float = 0f,
) {
    val remoteWidth: Int = if (rawRemoteWidth > 0) rawRemoteWidth else DEFAULT_REMOTE_WIDTH
    val remoteHeight: Int = if (rawRemoteHeight > 0) rawRemoteHeight else DEFAULT_REMOTE_HEIGHT

    /** 底部虚拟键盘或系统输入法占用的像素高度（无键盘时为 `0f`）。 */
    val bottomOccludedPx: Float = if (
        rawBottomOccludedPx.isFinite() &&
        rawBottomOccludedPx > 0f &&
        containerHeightPx.isFinite() &&
        containerHeightPx > 1f
    ) {
        rawBottomOccludedPx.coerceIn(0f, (containerHeightPx - 1f).coerceAtLeast(0f))
    } else {
        0f
    }

    /** 扣除底部键盘面板后，上方纯净画面与光标的可视区像素高度。 */
    val visibleHeightPx: Float = if (containerHeightPx.isFinite() && containerHeightPx > 0f) {
        (containerHeightPx - bottomOccludedPx).coerceAtLeast(1f)
    } else {
        0f
    }

    /**
     * `1.0x` 基准等比居中视口矩形（基于全屏参考尺寸计算，确保开关键盘时视频画面不缩成邮票且硬解不重建）。
     */
    val baseVideoRect: SessionRect = computeBaseFitRect(
        containerWidth = containerWidthPx,
        containerHeight = containerHeightPx,
        remoteWidth = remoteWidth,
        remoteHeight = remoteHeight,
    )

    /**
     * 经过倍率与可视区防露底夹紧后的有效变换参数（键盘展开时允许 `1.0x` 画面在 `[-bottomOccludedPx, 0]` 垂直推移）。
     */
    val transform: ViewportTransform = clampTransform(
        containerWidth = containerWidthPx,
        containerHeight = containerHeightPx,
        baseRect = baseVideoRect,
        candidate = rawTransform,
        bottomOccludedPx = bottomOccludedPx,
    )

    /**
     * 叠加当前缩放与平移后，远端桌面画面在可视容器顶边为原点的坐标系中的真实有效矩形。
     */
    val videoRect: SessionRect = if (baseVideoRect.isEmpty) {
        SessionRect(0f, 0f, 0f, 0f)
    } else {
        val scaledW = baseVideoRect.width * transform.zoom
        val scaledH = baseVideoRect.height * transform.zoom
        val cx = containerWidthPx * 0.5f + transform.panX
        val cy = containerHeightPx * 0.5f + transform.panY
        SessionRect(
            left = cx - scaledW * 0.5f,
            top = cy - scaledH * 0.5f,
            width = scaledW,
            height = scaledH,
        )
    }

    /** 当前画面是否超出可视窗口（放大态，或 `1.0x` 下被底部键盘遮挡了下半部分），用于开启视口拖动与自动推屏。 */
    val canPanViewport: Boolean
        get() = !videoRect.isEmpty && (
            transform.isZoomed ||
                videoRect.height > visibleHeightPx + 0.5f ||
                videoRect.width > containerWidthPx + 0.5f
            )

    /**
     * 当 `SurfaceView` 被放置在高度为 [visibleHeightPx] 的居中裁剪容器内时，
     * 使其几何中心严格对齐 `videoRect.centerY` 所需的硬件合成 `translationY` 像素值。
     */
    val surfaceTranslationYInVisibleBox: Float
        get() = bottomOccludedPx * 0.5f + transform.panY

    /**
     * 将可视容器内的触控像素坐标 `(x, y)` 正算为远端桌面 `[0.0f, 1.0f]` 单位坐标。
     * - 当 `clampToBounds == false` 且触点落在黑边或超出可视区底边时返回 `null`；
     * - 当 `clampToBounds == true`（如已起手拖拽途中滑出画面边缘）时安全夹紧至 `[0.0f, 1.0f]`。
     */
    fun containerToUnit(
        x: Float,
        y: Float,
        clampToBounds: Boolean = false,
    ): Pair<Float, Float>? {
        if (videoRect.isEmpty || !x.isFinite() || !y.isFinite()) {
            return null
        }
        if (!clampToBounds && (y < 0f || y > visibleHeightPx)) {
            return null
        }
        val rawU = (x - videoRect.left) / videoRect.width
        val rawV = (y - videoRect.top) / videoRect.height
        if (!clampToBounds && (rawU < 0f || rawU > 1f || rawV < 0f || rawV > 1f)) {
            return null
        }
        return rawU.coerceIn(0f, 1f) to rawV.coerceIn(0f, 1f)
    }

    /**
     * 将容器触控像素坐标映射为协议 `0..=65535` 归一化坐标；黑边外（且未启用夹紧）返回 `null`。
     */
    fun containerToNormalized(
        x: Float,
        y: Float,
        clampToBounds: Boolean = false,
    ): SessionNormalizedCoord? {
        val (u, v) = containerToUnit(x, y, clampToBounds) ?: return null
        return SessionNormalizedCoord.fromUnit(u, v)
    }

    /**
     * 将远端桌面 `[0.0f, 1.0f]` 单位坐标反算为当前缩放平移态下的容器屏幕像素坐标。
     */
    fun unitToContainer(u: Float, v: Float): Pair<Float, Float> {
        if (videoRect.isEmpty) {
            return 0f to 0f
        }
        val clampedU = if (u.isFinite()) u.coerceIn(0f, 1f) else 0.5f
        val clampedV = if (v.isFinite()) v.coerceIn(0f, 1f) else 0.5f
        val sx = videoRect.left + clampedU * videoRect.width
        val sy = videoRect.top + clampedV * videoRect.height
        return sx to sy
    }

    /**
     * 以焦点 `(focalX, focalY)` 为锚点叠加无级缩放与平移增量，并结合 [bottomOccludedPx] 夹紧视口边界：
     * 不仅支持双指放大平移，也支持键盘展开时在 `1.0x` 倍率下垂直拖动查看被键盘遮挡的远端桌面下半屏。
     */
    fun applyPinchAndPan(
        focalX: Float,
        focalY: Float,
        zoomChange: Float,
        panDeltaX: Float,
        panDeltaY: Float,
    ): ViewportTransform {
        if (baseVideoRect.isEmpty) return ViewportTransform()
        val safeMul = if (zoomChange.isFinite() && zoomChange > 0f) zoomChange else 1f
        val safeDx = if (panDeltaX.isFinite()) panDeltaX else 0f
        val safeDy = if (panDeltaY.isFinite()) panDeltaY else 0f

        val oldZoom = transform.zoom
        val newZoom = (oldZoom * safeMul).coerceIn(
            ViewportTransform.MIN_ZOOM,
            ViewportTransform.MAX_ZOOM,
        )
        val ratio = newZoom / oldZoom
        val centerX = containerWidthPx * 0.5f
        val centerY = containerHeightPx * 0.5f
        val fx = if (focalX.isFinite()) focalX else centerX
        val fy = if (focalY.isFinite()) focalY else visibleHeightPx * 0.5f

        val anchoredPanX = (fx - centerX) * (1f - ratio) + transform.panX * ratio + safeDx
        val anchoredPanY = (fy - centerY) * (1f - ratio) + transform.panY * ratio + safeDy

        return clampTransform(
            containerWidth = containerWidthPx,
            containerHeight = containerHeightPx,
            baseRect = baseVideoRect,
            candidate = ViewportTransform(zoom = newZoom, panX = anchoredPanX, panY = anchoredPanY),
            bottomOccludedPx = bottomOccludedPx,
        )
    }

    /**
     * 在画面放大（`zoom > 1.0x`）或底部键盘展开遮挡（`bottomOccludedPx > 0`）时的视口自动跟随计算：
     * 根据当前光标单位坐标 `(cursorU, cursorV)` 自动将远端画面平滑上移或横移，使光标与目标输入框稳稳聚焦在键盘上方可视区内。
     */
    fun followCursorInVisibleViewport(
        cursorU: Float,
        cursorV: Float,
        marginFraction: Float = 0.10f,
    ): ViewportTransform {
        if (!canPanViewport || videoRect.isEmpty || visibleHeightPx <= 0f) {
            return transform
        }
        val (screenX, screenY) = unitToContainer(cursorU, cursorV)
        val clampedFrac = marginFraction.coerceIn(0f, 0.28f)
        val marginX = containerWidthPx * clampedFrac
        val marginY = visibleHeightPx * clampedFrac

        var adjustX = 0f
        if (videoRect.width > containerWidthPx + 0.5f) {
            if (screenX < marginX) {
                adjustX = marginX - screenX
            } else if (screenX > containerWidthPx - marginX) {
                adjustX = (containerWidthPx - marginX) - screenX
            }
        }

        var adjustY = 0f
        if (videoRect.height > visibleHeightPx + 0.5f) {
            if (screenY < marginY) {
                adjustY = marginY - screenY
            } else if (screenY > visibleHeightPx - marginY) {
                adjustY = (visibleHeightPx - marginY) - screenY
            }
        }

        if (abs(adjustX) < 0.5f && abs(adjustY) < 0.5f) {
            return transform
        }
        return clampTransform(
            containerWidth = containerWidthPx,
            containerHeight = containerHeightPx,
            baseRect = baseVideoRect,
            candidate = ViewportTransform(
                zoom = transform.zoom,
                panX = transform.panX + adjustX,
                panY = transform.panY + adjustY,
            ),
            bottomOccludedPx = bottomOccludedPx,
        )
    }

    /** 兼容既有缩放跟随调用名，底层统一走感知底部键盘可视高度的 [followCursorInVisibleViewport]。 */
    fun followCursorInZoomedViewport(
        cursorU: Float,
        cursorV: Float,
        marginFraction: Float = 0.08f,
    ): ViewportTransform = followCursorInVisibleViewport(cursorU, cursorV, marginFraction)

    /**
     * 计算本地 0ms 光标在画布上的精确绘制矩形：
     * 热点 `(hotspotX, hotspotY)` 严格锚定在 `unitToContainer(cursorU, cursorV)` 上，实现零像素视差。
     */
    fun computeCursorDrawBounds(
        cursorU: Float,
        cursorV: Float,
        cursorWidthPx: Int,
        cursorHeightPx: Int,
        hotspotX: Int,
        hotspotY: Int,
        minPixelScale: Float = 0.85f,
    ): CursorDrawBounds? {
        if (videoRect.isEmpty || cursorWidthPx <= 0 || cursorHeightPx <= 0) {
            return null
        }
        val (screenX, screenY) = unitToContainer(cursorU, cursorV)
        val rawScale = videoRect.width / remoteWidth.toFloat()
        val effectiveScale = max(rawScale, minPixelScale.coerceAtLeast(0.25f))
        val drawW = cursorWidthPx * effectiveScale
        val drawH = cursorHeightPx * effectiveScale
        val drawLeft = screenX - hotspotX * effectiveScale
        val drawTop = screenY - hotspotY * effectiveScale
        return CursorDrawBounds(
            left = drawLeft,
            top = drawTop,
            width = drawW,
            height = drawH,
            hotspotScreenX = screenX,
            hotspotScreenY = screenY,
        )
    }

    companion object {
        const val DEFAULT_REMOTE_WIDTH: Int = 1920
        const val DEFAULT_REMOTE_HEIGHT: Int = 1080

        /**
         * 计算 `1.0x` 下保持远端真实宽高比的居中拟合矩形（扣除 Letterbox/Pillarbox 黑边）。
         */
        fun computeBaseFitRect(
            containerWidth: Float,
            containerHeight: Float,
            remoteWidth: Int,
            remoteHeight: Int,
        ): SessionRect {
            if (!containerWidth.isFinite() || !containerHeight.isFinite() ||
                containerWidth <= 0f || containerHeight <= 0f ||
                remoteWidth <= 0 || remoteHeight <= 0
            ) {
                return SessionRect(0f, 0f, 0f, 0f)
            }
            val scale = min(
                containerWidth / remoteWidth.toFloat(),
                containerHeight / remoteHeight.toFloat(),
            )
            val fitW = remoteWidth * scale
            val fitH = remoteHeight * scale
            val left = (containerWidth - fitW) * 0.5f
            val top = (containerHeight - fitH) * 0.5f
            return SessionRect(left = left, top = top, width = fitW, height = fitH)
        }

        /**
         * 夹紧缩放倍率至 `[1.0x, 4.0x]`，并结合底部键盘遮挡高度 [bottomOccludedPx] 精确约束平移区间：
         * - 水平方向：若放大后仍窄于容器则居中（`panX = 0`），否则约束在 `[-maxPanX, +maxPanX]`；
         * - 垂直方向（定义可视窗口为 `[0, containerHeight - bottomOccludedPx]`）：
         *   - 若 `scaledH <= visH`：将视频垂直居中于可视窗口（无键盘时 `panY = 0`；竖屏有键盘时自动上移 `-bottomOccludedPx/2`）；
         *   - 若 `scaledH > visH`（如横屏 `1.0x` 打开键盘或放大态）：允许在 `[visH - (H + scaledH)/2, (scaledH - H)/2]` 间平滑上下移动，
         *     既能看清顶部标题栏，也能将远端桌面最底部的任务栏/输入框完整推到键盘正上方！
         */
        fun clampTransform(
            containerWidth: Float,
            containerHeight: Float,
            baseRect: SessionRect,
            candidate: ViewportTransform,
            bottomOccludedPx: Float = 0f,
        ): ViewportTransform {
            if (baseRect.isEmpty || !containerWidth.isFinite() || !containerHeight.isFinite() || containerHeight <= 0f) {
                return ViewportTransform()
            }
            val safeZoom = if (candidate.zoom.isFinite()) {
                candidate.zoom.coerceIn(ViewportTransform.MIN_ZOOM, ViewportTransform.MAX_ZOOM)
            } else {
                ViewportTransform.MIN_ZOOM
            }
            val safeOccluded = if (bottomOccludedPx.isFinite() && bottomOccludedPx > 0f) {
                bottomOccludedPx.coerceAtMost((containerHeight - 1f).coerceAtLeast(0f))
            } else {
                0f
            }
            val visH = (containerHeight - safeOccluded).coerceAtLeast(1f)

            val scaledW = baseRect.width * safeZoom
            val scaledH = baseRect.height * safeZoom
            val maxPanX = max(0f, (scaledW - containerWidth) * 0.5f)
            val clampedPanX = if (candidate.panX.isFinite() && maxPanX > 0f) {
                candidate.panX.coerceIn(-maxPanX, maxPanX)
            } else {
                0f
            }

            val clampedPanY = if (scaledH <= visH) {
                visH * 0.5f - containerHeight * 0.5f
            } else {
                val upperPanY = (scaledH - containerHeight) * 0.5f
                val lowerPanY = visH - (containerHeight + scaledH) * 0.5f
                val rawPanY = if (candidate.panY.isFinite()) candidate.panY else 0f
                rawPanY.coerceIn(lowerPanY, upperPanY)
            }
            return ViewportTransform(zoom = safeZoom, panX = clampedPanX, panY = clampedPanY)
        }

        /**
         * 双指捏合松手时的近似归位磁吸：当缩放倍率回落至 `<= 1.02x` 时吸附回 `1.0x`；
         * 若当前键盘处于展开遮挡状态（[preservePanYWhenUnzoomed] 为 `true`），保留垂直位移 `panY` 以防松手弹回遮住底部输入框。
         */
        fun snapNearIdentityTransform(
            candidate: ViewportTransform,
            snapThreshold: Float = 1.02f,
            preservePanYWhenUnzoomed: Boolean = false,
        ): ViewportTransform {
            return if (!candidate.zoom.isFinite() || candidate.zoom <= snapThreshold) {
                val keptPanY = if (preservePanYWhenUnzoomed && candidate.panY.isFinite()) candidate.panY else 0f
                ViewportTransform(zoom = ViewportTransform.MIN_ZOOM, panX = 0f, panY = keptPanY)
            } else {
                candidate
            }
        }

        /**
         * 根据本机物理屏幕真实最高刷新率动态生成可选帧率档位（`30 / 60 / 90 / 120 fps`）。
         */
        fun computeSupportedFpsTiers(displayMaxRefreshHz: Float): List<Int> {
            val hz = if (displayMaxRefreshHz.isFinite() && displayMaxRefreshHz > 0f) {
                displayMaxRefreshHz
            } else {
                60f
            }
            return buildList {
                add(30)
                add(60)
                if (hz >= 88f) add(90)
                if (hz >= 115f) add(120)
            }
        }

        /**
         * 计算「自适应手机屏幕比例」虚拟显示器的推荐分辨率（8 像素宏块对齐）。
         */
        fun computeAdaptiveMobileResolution(
            screenWidthPx: Int,
            screenHeightPx: Int,
            isLandscape: Boolean = true,
            maxLongEdge: Int = 2400,
        ): Pair<Int, Int> {
            val rawW = max(screenWidthPx, 1)
            val rawH = max(screenHeightPx, 1)
            val longSide = max(rawW, rawH)
            val shortSide = min(rawW, rawH)
            val targetLong = min(longSide, max(maxLongEdge, 1280))
            val ratio = shortSide.toDouble() / longSide.toDouble()
            val alignedLong = alignToMultipleOf8(targetLong).coerceAtLeast(640)
            val alignedShort = alignToMultipleOf8((alignedLong * ratio).roundToInt()).coerceAtLeast(360)
            return if (isLandscape) {
                alignedLong to alignedShort
            } else {
                alignedShort to alignedLong
            }
        }

        private fun alignToMultipleOf8(value: Int): Int = ((value + 4) / 8) * 8
    }
}
