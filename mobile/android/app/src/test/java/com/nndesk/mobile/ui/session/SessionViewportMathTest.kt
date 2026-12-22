// @author kongweiguang
package com.nndesk.mobile.ui.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

/**
 * [SessionViewportGeometry] 与 [SessionNormalizedCoord] 的外置 JVM 单元测试：
 * 覆盖黑边剔除、无级焦点缩放、键盘顶起遮挡感知（`bottomOccludedPx`）下的自动上移聚焦与 `1.0x` 垂直拖动、
 * 可视区外触点拦截、像素级正反算闭环与高刷档位推导。
 */
class SessionViewportMathTest {

    @Test
    fun `pillarbox landscape container rejects black bar touches and maps active rect accurately`() {
        val geometry = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
        )

        assertEquals(240f, geometry.videoRect.left, 0.01f)
        assertEquals(0f, geometry.videoRect.top, 0.01f)
        assertEquals(1920f, geometry.videoRect.width, 0.01f)
        assertEquals(1080f, geometry.videoRect.height, 0.01f)

        assertNull(geometry.containerToNormalized(120f, 540f, clampToBounds = false))
        assertNull(geometry.containerToNormalized(2280f, 540f, clampToBounds = false))

        val clampedLeft = geometry.containerToNormalized(80f, 540f, clampToBounds = true)
        assertNotNull(clampedLeft)
        assertEquals(0, clampedLeft!!.x)

        val topLeft = geometry.containerToNormalized(240f, 0f)!!
        assertEquals(0 to 0, topLeft.toRemotePixel(1920, 1080))

        val bottomRight = geometry.containerToNormalized(2160f, 1080f)!!
        assertEquals(1919 to 1079, bottomRight.toRemotePixel(1920, 1080))
    }

    @Test
    fun `focal point pinch zoom keeps remote coordinate anchored beneath fingers`() {
        val initial = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 2560,
            rawRemoteHeight = 1440,
        )
        val focalX = 1520f
        val focalY = 360f
        val beforeUnit = initial.containerToUnit(focalX, focalY)!!

        val nextTransform = initial.applyPinchAndPan(
            focalX = focalX,
            focalY = focalY,
            zoomChange = 2.4f,
            panDeltaX = 0f,
            panDeltaY = 0f,
        )
        val zoomed = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 2560,
            rawRemoteHeight = 1440,
            rawTransform = nextTransform,
        )
        val afterUnit = zoomed.containerToUnit(focalX, focalY)!!

        assertEquals(beforeUnit.first, afterUnit.first, 1e-4f)
        assertEquals(beforeUnit.second, afterUnit.second, 1e-4f)
    }

    @Test
    fun `zoom and pan clamp enforces 1x to 4x bounds and prevents exposing empty margins`() {
        val at1x = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = ViewportTransform(zoom = 0.4f, panX = 500f, panY = -300f),
        )
        assertEquals(1.0f, at1x.transform.zoom, 0.001f)
        assertEquals(0f, at1x.transform.panX, 0.001f)
        assertEquals(0f, at1x.transform.panY, 0.001f)

        val atMax = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = ViewportTransform(zoom = 9.0f, panX = 99999f, panY = -99999f),
        )
        assertEquals(4.0f, atMax.transform.zoom, 0.001f)
        assertEquals(0f, atMax.videoRect.left, 0.05f)
        assertEquals(1080f, atMax.videoRect.bottom, 0.05f)
    }

    @Test
    fun `keyboard bottom occlusion auto shifts lower cursor into visible area and allows 1x vertical pan`() {
        // 横屏 2400x1080，弹出高 400px 的键盘后上方可视区高度为 680px
        val occluded = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawBottomOccludedPx = 400f,
        )
        assertEquals(680f, occluded.visibleHeightPx, 0.01f)
        assertEquals(1920f, occluded.baseVideoRect.width, 0.01f)
        assertEquals(1080f, occluded.baseVideoRect.height, 0.01f)
        assertTrue("键盘遮挡下半屏时 1.0x 也应允许视口垂直推移", occluded.canPanViewport)

        // 落在键盘遮挡区 (y = 750 > 680) 的非夹紧触点必须返回 null，杜绝误点穿越
        assertNull(occluded.containerToNormalized(1200f, 750f, clampToBounds = false))

        // 当光标位于远端桌面底部输入框 (cursorV = 0.90 -> 初始 y = 972 > 680) 时自动平滑上移聚焦至可视区内
        val focusedTf = occluded.followCursorInVisibleViewport(
            cursorU = 0.5f,
            cursorV = 0.90f,
            marginFraction = 0.12f,
        )
        assertTrue("画面中心应向上负向推移: ${focusedTf.panY}", focusedTf.panY < -250f)

        val afterFocus = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = focusedTf,
            rawBottomOccludedPx = 400f,
        )
        val (_, cursorScreenY) = afterFocus.unitToContainer(0.5f, 0.90f)
        assertTrue("聚焦后光标必须位于键盘顶缘 680px 之上: $cursorScreenY", cursorScreenY in 80f..600f)

        // 验证 1.0x 倍率下向上拖动到底时，可将远端最底部像素 v=1.0 精确拉齐到 y = 680px（键盘顶缘）
        val pannedToBottom = occluded.applyPinchAndPan(
            focalX = 1200f,
            focalY = 340f,
            zoomChange = 1.0f,
            panDeltaX = 0f,
            panDeltaY = -999f,
        )
        assertEquals(-400f, pannedToBottom.panY, 0.01f)
        val bottomAlignedGeo = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = pannedToBottom,
            rawBottomOccludedPx = 400f,
        )
        assertEquals(680f, bottomAlignedGeo.videoRect.bottom, 0.01f)
        // 验证居中裁剪容器内的 SurfaceView 硬件偏移量严格对齐 videoRect.centerY
        val expectedSurfaceCenterY = bottomAlignedGeo.visibleHeightPx * 0.5f +
            bottomAlignedGeo.surfaceTranslationYInVisibleBox
        assertEquals(bottomAlignedGeo.videoRect.centerY, expectedSurfaceCenterY, 0.01f)

        // 收起键盘（rawBottomOccludedPx = 0f）后 1.0x 平移自动归零回正
        val restored = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = pannedToBottom,
            rawBottomOccludedPx = 0f,
        )
        assertEquals(0f, restored.transform.panY, 0.01f)
    }

    @Test
    fun `unitToContainer and containerToNormalized round trip is pixel exact when zoomed`() {
        val zoomed = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 2560,
            rawRemoteHeight = 1440,
            rawTransform = ViewportTransform(zoom = 3.2f, panX = -620f, panY = 410f),
        )
        val targetPxX = 2137
        val targetPxY = 193
        val u = targetPxX.toFloat() / (2560 - 1).toFloat()
        val v = targetPxY.toFloat() / (1440 - 1).toFloat()

        val (screenX, screenY) = zoomed.unitToContainer(u, v)
        val roundTripNorm = zoomed.containerToNormalized(screenX, screenY, clampToBounds = true)!!
        val (resolvedPxX, resolvedPxY) = roundTripNorm.toRemotePixel(2560, 1440)

        assertEquals(targetPxX, resolvedPxX)
        assertEquals(targetPxY, resolvedPxY)
    }

    @Test
    fun `cursor draw bounds locks hotspot onto exact container target coordinate`() {
        val geometry = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 3840,
            rawRemoteHeight = 2160,
            rawTransform = ViewportTransform(zoom = 1.8f, panX = 180f, panY = -120f),
        )
        val u = 0.37f
        val v = 0.64f
        val (expectedX, expectedY) = geometry.unitToContainer(u, v)
        val bounds = geometry.computeCursorDrawBounds(
            cursorU = u,
            cursorV = v,
            cursorWidthPx = 32,
            cursorHeightPx = 32,
            hotspotX = 10,
            hotspotY = 6,
        )!!

        val scaleX = bounds.width / 32f
        val scaleY = bounds.height / 32f
        assertEquals(expectedX, bounds.left + 10f * scaleX, 0.02f)
        assertEquals(expectedY, bounds.top + 6f * scaleY, 0.02f)
    }

    @Test
    fun `snapNearIdentityTransform and followCursorInZoomedViewport behave smoothly`() {
        val snapped = SessionViewportGeometry.snapNearIdentityTransform(
            ViewportTransform(zoom = 1.018f, panX = 12f, panY = -8f),
        )
        assertEquals(ViewportTransform(1f, 0f, 0f), snapped)

        val preservedWhenOccluded = SessionViewportGeometry.snapNearIdentityTransform(
            ViewportTransform(zoom = 1.01f, panX = 10f, panY = -260f),
            preservePanYWhenUnzoomed = true,
        )
        assertEquals(ViewportTransform(1f, 0f, -260f), preservedWhenOccluded)

        val kept = SessionViewportGeometry.snapNearIdentityTransform(
            ViewportTransform(zoom = 1.35f, panX = 40f, panY = -20f),
        )
        assertEquals(1.35f, kept.zoom, 0.001f)

        val zoomed = SessionViewportGeometry(
            containerWidthPx = 2400f,
            containerHeightPx = 1080f,
            rawRemoteWidth = 1920,
            rawRemoteHeight = 1080,
            rawTransform = ViewportTransform(zoom = 2.5f, panX = 0f, panY = 0f),
        )
        val followed = zoomed.followCursorInZoomedViewport(cursorU = 0.98f, cursorV = 0.5f)
        assertTrue(followed.panX < 0f)
        val followedGeo = SessionViewportGeometry(2400f, 1080f, 1920, 1080, followed)
        val (visibleCursorX, _) = followedGeo.unitToContainer(0.98f, 0.5f)
        assertTrue(visibleCursorX <= 2400f)
    }

    @Test
    fun `supported fps tiers and adaptive mobile resolution align to hardware rules`() {
        assertEquals(listOf(30, 60), SessionViewportGeometry.computeSupportedFpsTiers(60f))
        assertEquals(listOf(30, 60, 90), SessionViewportGeometry.computeSupportedFpsTiers(89.9f))
        assertEquals(listOf(30, 60, 90, 120), SessionViewportGeometry.computeSupportedFpsTiers(120f))

        val (landW, landH) = SessionViewportGeometry.computeAdaptiveMobileResolution(
            screenWidthPx = 2397,
            screenHeightPx = 1083,
            isLandscape = true,
        )
        assertTrue(landW > landH)
        assertEquals(0, landW % 8)
        assertEquals(0, landH % 8)
        assertTrue(abs((landW.toFloat() / landH.toFloat()) - (2397f / 1083f)) < 0.02f)
    }
}
