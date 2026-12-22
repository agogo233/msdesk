// @author kongweiguang
package com.nndesk.mobile.ui.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * [StickyModifierMachine] 与 [HidKeyCatalog] 的外置 JVM 单元测试：
 * 覆盖单击单次粘滞、双击常驻锁定、普通键/鼠标点击消费、组合键成对释放、中英文输入分流与防卡键强制清零。
 */
class StickyModifierMachineTest {

    @Test
    fun `single tap latches modifier and auto releases after next ordinary key`() {
        val machine = StickyModifierMachine()

        // 单击 Ctrl -> Latched，仅下发 Ctrl Pressed
        val tapCtrl = machine.onModifierTap(SessionModifierKey.Ctrl, nowMs = 1_000L)
        assertEquals(StickyModifierState.Latched, machine.stateOf(SessionModifierKey.Ctrl))
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(
                    hidUsage = HidKeyCatalog.CONTROL_LEFT,
                    pressed = true,
                    modifiersMask = SessionModifierKey.Ctrl.flagBit,
                ),
            ),
            tapCtrl,
        )

        // 敲击 C 键 -> C 按下抬起均带 CTRL 掩码，紧接着自动下发 Ctrl Released 并归位 Idle
        val tapC = machine.onOrdinaryKeyTap(HidKeyCatalog.KEY_C)
        assertEquals(StickyModifierState.Idle, machine.stateOf(SessionModifierKey.Ctrl))
        assertFalse(machine.hasActiveModifiers())
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(HidKeyCatalog.KEY_C, true, SessionModifierKey.Ctrl.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.KEY_C, false, SessionModifierKey.Ctrl.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.CONTROL_LEFT, false, 0),
            ),
            tapC,
        )
    }

    @Test
    fun `double tap locks modifier persistently across multiple keys until tapped again`() {
        val machine = StickyModifierMachine()

        machine.onModifierTap(SessionModifierKey.Shift, nowMs = 2_000L)
        val lockCmds = machine.onModifierTap(SessionModifierKey.Shift, nowMs = 2_180L)
        assertTrue("双击升级常驻不应重复发包", lockCmds.isEmpty())
        assertEquals(StickyModifierState.Locked, machine.stateOf(SessionModifierKey.Shift))

        // 连续敲击两个方向键后 Shift 依然保持 Locked
        machine.onOrdinaryKeyTap(HidKeyCatalog.ARROW_RIGHT)
        machine.onOrdinaryKeyTap(HidKeyCatalog.ARROW_RIGHT)
        assertEquals(StickyModifierState.Locked, machine.stateOf(SessionModifierKey.Shift))

        // 再次单击解除常驻锁定并发送释放包
        val unlockCmds = machine.onModifierTap(SessionModifierKey.Shift, nowMs = 3_000L)
        assertEquals(StickyModifierState.Idle, machine.stateOf(SessionModifierKey.Shift))
        assertEquals(
            listOf(KeyboardWireCommand.HidKey(HidKeyCatalog.SHIFT_LEFT, false, 0)),
            unlockCmds,
        )
    }

    @Test
    fun `pointer click consumes latched modifiers while preserving locked ones`() {
        val machine = StickyModifierMachine()
        machine.onModifierTap(SessionModifierKey.Ctrl, nowMs = 100L) // Latched
        machine.onModifierTap(SessionModifierKey.Alt, nowMs = 200L)
        machine.onModifierTap(SessionModifierKey.Alt, nowMs = 320L) // Locked

        val clickRelease = machine.onPointerClickCompleted()
        assertEquals(StickyModifierState.Idle, machine.stateOf(SessionModifierKey.Ctrl))
        assertEquals(StickyModifierState.Locked, machine.stateOf(SessionModifierKey.Alt))
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(
                    hidUsage = HidKeyCatalog.CONTROL_LEFT,
                    pressed = false,
                    modifiersMask = SessionModifierKey.Alt.flagBit,
                ),
            ),
            clickRelease,
        )
    }

    @Test
    fun `soft input routes ascii to hid with sticky modifiers and chinese phrases to unicode channel`() {
        val machine = StickyModifierMachine()

        // Ctrl 单次粘滞 + 软键盘输入小写 'f' -> 走 HID Ctrl+F 并在完成后释放 Ctrl
        machine.onModifierTap(SessionModifierKey.Ctrl, nowMs = 500L)
        val ctrlF = machine.onSoftInputText("f")
        val keyF = HidKeyCatalog.resolveAsciiChar('f')!!.hidUsage
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(keyF, true, SessionModifierKey.Ctrl.flagBit),
                KeyboardWireCommand.HidKey(keyF, false, SessionModifierKey.Ctrl.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.CONTROL_LEFT, false, 0),
            ),
            ctrlF,
        )

        // 中文整句输入 -> 先释放可能挂起的单次粘滞键，再走 UnicodeText 通道
        machine.onModifierTap(SessionModifierKey.Shift, nowMs = 800L)
        val chinese = machine.onSoftInputText("你好远程桌面")
        assertEquals(StickyModifierState.Idle, machine.stateOf(SessionModifierKey.Shift))
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(HidKeyCatalog.SHIFT_LEFT, false, 0),
                KeyboardWireCommand.UnicodeText("你好远程桌面"),
            ),
            chinese,
        )
    }

    @Test
    fun `chord tap and forceReleaseAll guarantee zero stuck modifiers`() {
        val machine = StickyModifierMachine()

        val altTab = machine.onChordTap(
            chordModifiers = listOf(SessionModifierKey.Alt),
            hidUsage = HidKeyCatalog.TAB,
        )
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(HidKeyCatalog.ALT_LEFT, true, SessionModifierKey.Alt.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.TAB, true, SessionModifierKey.Alt.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.TAB, false, SessionModifierKey.Alt.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.ALT_LEFT, false, 0),
            ),
            altTab,
        )
        assertFalse(machine.hasActiveModifiers())

        // 模拟多个修饰键同时处于 Latched 与 Locked 时突遇生命周期 ON_PAUSE / 观看模式切换
        machine.onModifierTap(SessionModifierKey.Ctrl, nowMs = 1_000L)
        machine.onModifierTap(SessionModifierKey.Win, nowMs = 1_000L)
        machine.onModifierTap(SessionModifierKey.Win, nowMs = 1_100L)
        assertTrue(machine.hasActiveModifiers())

        val guardCmds = machine.forceReleaseAll()
        assertEquals(listOf(KeyboardWireCommand.ReleaseAllModifiers), guardCmds)
        assertFalse(machine.hasActiveModifiers())
        SessionModifierKey.entries.forEach {
            assertEquals(StickyModifierState.Idle, machine.stateOf(it))
        }
    }

    @Test
    fun `hid key catalog covers function keys ascii symbols and hardware keycodes`() {
        assertEquals(0x3A, HidKeyCatalog.functionKey(1))
        assertEquals(0x45, HidKeyCatalog.functionKey(12))
        assertEquals(HidKeyCatalog.AsciiHidSpec(0x1F, needsShift = true), HidKeyCatalog.resolveAsciiChar('@'))
        assertNull(HidKeyCatalog.resolveAsciiChar('中'))
        assertNotNull(HidKeyCatalog.androidKeyCodeToHid(135)) // F5
        assertEquals(HidKeyCatalog.ESCAPE, HidKeyCatalog.androidKeyCodeToHid(111))
    }
}
