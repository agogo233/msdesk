// @author kongweiguang
package com.nndesk.mobile.ui.session

import com.nndesk.mobile.bridge.FakeRemoteSessionController
import com.nndesk.mobile.bridge.RemoteCursorState
import com.nndesk.mobile.bridge.SessionInteractionMode
import com.nndesk.mobile.bridge.StreamQualityTier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * 光标形状推断（`inferBuiltinCursorShape`）与 [FakeRemoteSessionController] 控制中心闭环单元测试：
 * 覆盖观看模式事件阻断、切换模式自动释放修饰键、多屏/自适应手机虚拟屏切换与画质热更新。
 */
class SessionIntegrationLogicTest {

    @Test
    fun `inferBuiltinCursorShape distinguishes arrow ibeam hand and crosshair`() {
        assertEquals(
            BuiltinCursorShape.ARROW,
            inferBuiltinCursorShape(RemoteCursorState(width = 32, height = 32, hotspotX = 0, hotspotY = 0)),
        )
        assertEquals(
            BuiltinCursorShape.IBEAM,
            inferBuiltinCursorShape(RemoteCursorState(width = 16, height = 32, hotspotX = 8, hotspotY = 16)),
        )
        assertEquals(
            BuiltinCursorShape.HAND,
            inferBuiltinCursorShape(RemoteCursorState(width = 32, height = 32, hotspotX = 10, hotspotY = 2)),
        )
        assertEquals(
            BuiltinCursorShape.CROSSHAIR,
            inferBuiltinCursorShape(RemoteCursorState(width = 24, height = 24, hotspotX = 12, hotspotY = 12)),
        )
    }

    @Test
    fun `switching to view only releases modifiers and blocks all remote input`() {
        val controller = FakeRemoteSessionController()
        controller.sendKeyHid(HidKeyCatalog.KEY_A, true, 0)
        assertEquals(1, controller.recordedHidEvents.size)

        // 切入观看模式：立即触发 releaseAllModifiers，并拦截后续一切键鼠与文本事件
        controller.setInteractionMode(SessionInteractionMode.VIEW_ONLY)
        assertEquals(1, controller.modifiersReleaseCount)

        val prevCursor = controller.state.value.cursor
        controller.sendMouseMove(0, 1000, 2000)
        controller.sendKeyHid(HidKeyCatalog.KEY_C, true, SessionModifierKey.Ctrl.flagBit)
        controller.sendText("不应发出的文本")

        assertEquals(prevCursor.xUnit, controller.state.value.cursor.xUnit, 1e-5f)
        assertEquals(1, controller.recordedHidEvents.size)
        assertTrue(controller.recordedTextEvents.isEmpty())
    }

    @Test
    fun `control center display adaptive ratio dpi and quality updates close loop`() {
        val controller = FakeRemoteSessionController()

        controller.setPhoneAspectVirtualDisplay(
            enabled = true,
            widthPx = 2400,
            heightPx = 1080,
            refreshHz = 120,
        )
        assertTrue(controller.state.value.phoneAspectVirtualDisplayEnabled)
        assertEquals(2400, controller.state.value.videoWidth)
        assertEquals(1080, controller.state.value.videoHeight)

        val activeId = controller.state.value.activeDisplayId
        controller.setDisplayDpiScale(activeId, 150)
        val updatedDisp = controller.state.value.displays.first { it.id == activeId }
        assertEquals(150, updatedDisp.dpiScalePercent)

        controller.setStreamQuality(StreamQualityTier.ULTRA, 120)
        controller.setForceRelay(true)
        controller.setHostMuted(true)
        controller.setPrivacyScreen(true)
        controller.setLockOnDisconnect(true)

        val st = controller.state.value
        assertEquals(StreamQualityTier.ULTRA, st.qualityTier)
        assertEquals(120, st.targetFps)
        assertTrue(st.forceRelay)
        assertTrue(st.hostAudioMuted)
        assertTrue(st.privacyScreenEnabled)
        assertTrue(st.lockOnDisconnectEnabled)

        controller.disconnect()
        assertFalse(controller.surfaceAttached)
        assertTrue(controller.modifiersReleaseCount >= 1)
    }
}
