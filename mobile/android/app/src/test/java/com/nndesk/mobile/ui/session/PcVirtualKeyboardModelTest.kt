// @author kongweiguang
package com.nndesk.mobile.ui.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * [PcVirtualKeyboardCatalog] 与 [PcKeySpec] 的外置 JVM 单元测试：
 * 核验内置紧凑 PC 键盘的主键位页、Fn/符号扩展页、Shift 态上档符号切换与真实 `Shift+HID` 线缆指令。
 */
class PcVirtualKeyboardModelTest {

    @Test
    fun `main page covers full pc layout and switches digit labels to shifted symbols when shift active`() {
        val mainRows = PcVirtualKeyboardCatalog.mainPageRows
        assertEquals(5, mainRows.size)

        // Row 1: Esc + 1..0
        val row1Normal = mainRows[0].map {
            it.resolveDisplayLabel(shiftActive = false, capsLockOn = false, isRemoteMacOs = false)
        }
        assertEquals(
            listOf("Esc", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0"),
            row1Normal,
        )

        // Shift 激活态下 Row 1 自动显示 ! @ # $ % ^ & * ( )
        val row1Shifted = mainRows[0].map {
            it.resolveDisplayLabel(shiftActive = true, capsLockOn = false, isRemoteMacOs = false)
        }
        assertEquals(
            listOf("Esc", "!", "@", "#", "$", "%", "^", "&", "*", "(", ")"),
            row1Shifted,
        )

        // Row 5 包含 Ctrl Win Alt Space 与四向方向键；连接 macOS 时自动展示 Cmd / Opt
        val row5Win = mainRows[4].map {
            it.resolveDisplayLabel(shiftActive = false, capsLockOn = false, isRemoteMacOs = false)
        }
        assertEquals(listOf("Ctrl", "Win", "Alt", "Space", "←", "↑", "↓", "→"), row5Win)

        val row5Mac = mainRows[4].map {
            it.resolveDisplayLabel(shiftActive = false, capsLockOn = false, isRemoteMacOs = true)
        }
        assertEquals(listOf("Ctrl", "Cmd", "Opt", "Space", "←", "↑", "↓", "→"), row5Mac)
    }

    @Test
    fun `tapping shifted digit dispatches authentic shift plus hid usage and releases latched shift`() {
        val sticky = StickyModifierMachine()
        val shiftSpec = PcVirtualKeyboardCatalog.mainPageRows[3].first() // Shift
        val key2Spec = PcVirtualKeyboardCatalog.mainPageRows[0][2]       // 2 / @

        // 1. 单击 Shift 进入 Latched 粘滞态
        val latchCmds = PcVirtualKeyboardCatalog.dispatchKeySpec(
            spec = shiftSpec,
            stickyMachine = sticky,
            isRemoteMacOs = false,
            nowMs = 1_000L,
        )
        assertEquals(StickyModifierState.Latched, sticky.stateOf(SessionModifierKey.Shift))
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(
                    hidUsage = HidKeyCatalog.SHIFT_LEFT,
                    pressed = true,
                    modifiersMask = SessionModifierKey.Shift.flagBit,
                ),
            ),
            latchCmds,
        )
        assertEquals("@", key2Spec.resolveDisplayLabel(shiftActive = true, capsLockOn = false, isRemoteMacOs = false))

        // 2. 点击显示为 '@' 的数字 2 键 -> 远端真实收到带 MOD_SHIFT 的 HID 0x1F 按下抬起，随后自动释放 Shift！
        val digit2Hid = HidKeyCatalog.resolveAsciiChar('2')!!.hidUsage
        val tapAtCmds = PcVirtualKeyboardCatalog.dispatchKeySpec(
            spec = key2Spec,
            stickyMachine = sticky,
            isRemoteMacOs = false,
            nowMs = 1_120L,
        )
        assertEquals(StickyModifierState.Idle, sticky.stateOf(SessionModifierKey.Shift))
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(digit2Hid, true, SessionModifierKey.Shift.flagBit),
                KeyboardWireCommand.HidKey(digit2Hid, false, SessionModifierKey.Shift.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.SHIFT_LEFT, false, 0),
            ),
            tapAtCmds,
        )
    }

    @Test
    fun `fn symbol page covers f1 to f12 navigation symbols and productivity chords`() {
        val fnRows = PcVirtualKeyboardCatalog.fnSymbolPageRows
        assertEquals(5, fnRows.size)

        val fLabels = fnRows[0].map { it.primaryLabel }
        assertEquals((1..12).map { "F$it" }, fLabels)

        val symShifted = fnRows[1].map {
            it.resolveDisplayLabel(shiftActive = true, capsLockOn = false, isRemoteMacOs = false)
        }
        assertEquals(
            listOf("~", "_", "+", "{", "}", "|", ":", "\"", "<", ">", "?"),
            symShifted,
        )

        val navLabels = fnRows[2].map { it.primaryLabel }
        assertTrue(navLabels.containsAll(listOf("Ins", "Del", "Home", "End", "PgUp", "PgDn")))

        val chordLabels = fnRows[3].map { it.primaryLabel }
        assertEquals(
            listOf("Ctrl+C", "Ctrl+V", "Ctrl+X", "Ctrl+Z", "Ctrl+A", "Ctrl+S", "Alt+Tab", "Win+D"),
            chordLabels,
        )

        // 验证连接 macOS 时 Ctrl+C 自动映射为 Cmd+C (META)
        val sticky = StickyModifierMachine()
        val copySpec = fnRows[3].first()
        val macCopyCmds = PcVirtualKeyboardCatalog.dispatchKeySpec(
            spec = copySpec,
            stickyMachine = sticky,
            isRemoteMacOs = true,
            nowMs = 2_000L,
        )
        assertEquals(
            listOf(
                KeyboardWireCommand.HidKey(HidKeyCatalog.META_LEFT, true, SessionModifierKey.Win.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.KEY_C, true, SessionModifierKey.Win.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.KEY_C, false, SessionModifierKey.Win.flagBit),
                KeyboardWireCommand.HidKey(HidKeyCatalog.META_LEFT, false, 0),
            ),
            macCopyCmds,
        )
    }
}
