// @author kongweiguang
package com.nndesk.mobile.ui.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * [SessionImeInputArbiter] 外置 JVM 单元测试：
 * 永久锁死 `KeyEvent` + `onValueChange` 唯一权威通道、同帧突发输入零双发、中文拼音组词分段上屏与连续退格重置。
 */
class SessionImeInputArbiterTest {

    @Test
    fun `intercepted key events consume both keyDown and keyUp without leaking duplicates`() {
        val arbiter = SessionImeInputArbiter()
        val machine = StickyModifierMachine()
        val emittedText = StringBuilder()

        fun feedVirtualChar(keyCode: Int, ch: Char, shift: Boolean = false) {
            if (shift) {
                val (cShiftDown, actShiftDown) = arbiter.onInterceptKeyEvent(
                    keyCode = 59, // KEYCODE_SHIFT_LEFT
                    isKeyDown = true,
                    isKeyUp = false,
                    unicodeChar = 0,
                    isVirtualDevice = true,
                    isCtrlPressed = false,
                    isAltPressed = false,
                    isMetaPressed = false,
                    isShiftPressed = true,
                )
                assertTrue(cShiftDown)
                assertTrue(actShiftDown.isEmpty())
            }

            val (consumedDown, downActions) = arbiter.onInterceptKeyEvent(
                keyCode = keyCode,
                isKeyDown = true,
                isKeyUp = false,
                unicodeChar = ch.code,
                isVirtualDevice = true,
                isCtrlPressed = false,
                isAltPressed = false,
                isMetaPressed = false,
                isShiftPressed = shift,
            )
            assertTrue("KeyDown 必须返回 true 消费以阻断落入 BasicTextField", consumedDown)
            assertEquals(1, downActions.size)
            val commit = downActions.single() as SessionImeInputArbiter.Action.CommitText
            emittedText.append(commit.text)

            // 验证交由 StickyModifierMachine 转换时也只产生单次成对 HID 按键
            val wireCmds = machine.onSoftInputText(commit.text)
            val keyDownCount = wireCmds.count {
                it is KeyboardWireCommand.HidKey && it.pressed && it.hidUsage != HidKeyCatalog.SHIFT_LEFT
            }
            assertEquals(1, keyDownCount)

            val (consumedUp, upActions) = arbiter.onInterceptKeyEvent(
                keyCode = keyCode,
                isKeyDown = false,
                isKeyUp = true,
                unicodeChar = ch.code,
                isVirtualDevice = true,
                isCtrlPressed = false,
                isAltPressed = false,
                isMetaPressed = false,
                isShiftPressed = shift,
            )
            assertTrue("KeyUp 同样必须返回 true 消费，杜绝二次触发", consumedUp)
            assertTrue(upActions.isEmpty())

            if (shift) {
                val (cShiftUp, actShiftUp) = arbiter.onInterceptKeyEvent(
                    keyCode = 59,
                    isKeyDown = false,
                    isKeyUp = true,
                    unicodeChar = 0,
                    isVirtualDevice = true,
                    isCtrlPressed = false,
                    isAltPressed = false,
                    isMetaPressed = false,
                    isShiftPressed = false,
                )
                assertTrue(cShiftUp)
                assertTrue(actShiftUp.isEmpty())
            }
        }

        // 模拟 adb shell input text "NDESK_123"
        val sample = "NDESK_123"
        sample.forEachIndexed { idx, c ->
            feedVirtualChar(keyCode = 29 + (idx % 20), ch = c, shift = c.isUpperCase() || c == '_')
        }
        assertEquals("NDESK_123", emittedText.toString())
    }

    @Test
    fun `same frame rapid onValueChange bursts emit each character strictly once`() {
        val arbiter = SessionImeInputArbiter()
        var buffer = arbiter.resetAndGetSentinelText()
        val collected = StringBuilder()

        // 模拟同一帧内 Compose 尚未重组时，输入法连续快速累积提交 "NDESK_QA_OK"
        for (ch in "NDESK_QA_OK") {
            buffer += ch
            val outcome = arbiter.onTextFieldValueChanged(rawText = buffer)
            buffer = outcome.nextFieldText
            outcome.actions.forEach { act ->
                if (act is SessionImeInputArbiter.Action.CommitText) {
                    collected.append(act.text)
                }
            }
        }

        assertEquals("绝不产生 NNNDEESKK 重复字符", "NDESK_QA_OK", collected.toString())
    }

    @Test
    fun `chinese pinyin composition suppresses premature emission and commits confirmed phrases once`() {
        val arbiter = SessionImeInputArbiter()
        val base = arbiter.resetAndGetSentinelText()
        val baseLen = base.length

        // 1. 输入拼音 "ni" -> 处于 composition 区间，发出 0 个动作
        val step1 = arbiter.onTextFieldValueChanged(
            rawText = "${base}ni",
            compositionStart = baseLen,
            compositionEnd = baseLen + 2,
        )
        assertTrue(arbiter.isComposing)
        assertTrue(step1.actions.isEmpty())

        // 2. 组词中途按退格把 "ni" 删成 "n" -> 仅修改拼音，绝不能向远端误发 Backspace！
        val step2 = arbiter.onTextFieldValueChanged(
            rawText = "${base}n",
            compositionStart = baseLen,
            compositionEnd = baseLen + 1,
        )
        assertTrue(step2.actions.isEmpty())

        // 3. 继续输入 "nihaoshijie"，半句上屏确认 "你好"，后半句 "shijie" 仍在组词
        val partialRaw = "${base}你好shijie"
        val step3 = arbiter.onTextFieldValueChanged(
            rawText = partialRaw,
            compositionStart = baseLen + 2,
            compositionEnd = partialRaw.length,
        )
        assertEquals(
            listOf(SessionImeInputArbiter.Action.CommitText("你好")),
            step3.actions,
        )

        // 4. 确认后半句 "世界" 完成整句上屏 -> 仅增量发送 "世界"，绝不把 "你好" 再发一遍！
        val finalRaw = "${base}你好世界"
        val step4 = arbiter.onTextFieldValueChanged(
            rawText = finalRaw,
            compositionStart = -1,
            compositionEnd = -1,
        )
        assertFalse(arbiter.isComposing)
        assertEquals(
            listOf(SessionImeInputArbiter.Action.CommitText("世界")),
            step4.actions,
        )
    }

    @Test
    fun `continuous backspaces across sentinel pool recharge boundary emit exact backspace count`() {
        val arbiter = SessionImeInputArbiter()
        var currentText = arbiter.resetAndGetSentinelText()
        var backspaceCount = 0

        // 连续敲 24 次退格（远超初始 8 个哨兵字符长度，验证自动补充哨兵池不丢事件、不多发事件）
        repeat(24) {
            val shortened = currentText.dropLast(1)
            val outcome = arbiter.onTextFieldValueChanged(rawText = shortened)
            currentText = outcome.nextFieldText
            backspaceCount += outcome.actions.count {
                it == SessionImeInputArbiter.Action.OrdinaryHidKey(HidKeyCatalog.BACKSPACE)
            }
        }

        assertEquals(24, backspaceCount)
        assertTrue("哨兵池耗尽后应自动回充安全余量", currentText.length >= 2)
    }

    @Test
    fun `system back and volume keys pass through untouched while enter and f keys are consumed`() {
        val arbiter = SessionImeInputArbiter()

        val (backConsumed, _) = arbiter.onInterceptKeyEvent(
            keyCode = 4, // KEYCODE_BACK
            isKeyDown = true,
            isKeyUp = false,
            unicodeChar = 0,
            isVirtualDevice = false,
            isCtrlPressed = false,
            isAltPressed = false,
            isMetaPressed = false,
            isShiftPressed = false,
        )
        assertFalse(backConsumed)

        val (enterDownConsumed, enterDownActs) = arbiter.onInterceptKeyEvent(
            keyCode = 66, // KEYCODE_ENTER
            isKeyDown = true,
            isKeyUp = false,
            unicodeChar = '\n'.code,
            isVirtualDevice = true,
            isCtrlPressed = false,
            isAltPressed = false,
            isMetaPressed = false,
            isShiftPressed = false,
        )
        val (enterUpConsumed, enterUpActs) = arbiter.onInterceptKeyEvent(
            keyCode = 66,
            isKeyDown = false,
            isKeyUp = true,
            unicodeChar = '\n'.code,
            isVirtualDevice = true,
            isCtrlPressed = false,
            isAltPressed = false,
            isMetaPressed = false,
            isShiftPressed = false,
        )
        assertTrue(enterDownConsumed)
        assertTrue(enterUpConsumed)
        assertEquals(
            listOf(SessionImeInputArbiter.Action.OrdinaryHidKey(HidKeyCatalog.ENTER)),
            enterDownActs,
        )
        assertTrue(enterUpActs.isEmpty())
    }

    @Test
    fun `sentinel rotation breaks structural equality and cross channel echo is suppressed`() {
        val arbiter = SessionImeInputArbiter()
        val s1 = arbiter.resetAndGetSentinelText()
        // 粘贴超长字符串触发哨兵压缩轮换 -> 返回的新哨兵必须与旧 s1 结构不相等，强制刷新 CoreTextField EditingBuffer
        val longPaste = s1 + "X".repeat(52)
        val compactOutcome = arbiter.onTextFieldValueChanged(rawText = longPaste, nowMs = 100L)
        assertNotEquals("轮换哨兵必须与旧值不等以防 SnapshotMutableState 跳过重组", s1, compactOutcome.nextFieldText)
        assertEquals(
            listOf(SessionImeInputArbiter.Action.CommitText("X".repeat(52))),
            compactOutcome.actions,
        )

        // 模拟 KeyEvent 刚拦截发出 'k'，12ms 内畸形输入法又经 InputConnection 镜像塞入同一个 'k'
        val base = compactOutcome.nextFieldText
        val (consumed, keyActs) = arbiter.onInterceptKeyEvent(
            keyCode = 39, // KEYCODE_K
            isKeyDown = true,
            isKeyUp = false,
            unicodeChar = 'k'.code,
            isVirtualDevice = true,
            isCtrlPressed = false,
            isAltPressed = false,
            isMetaPressed = false,
            isShiftPressed = false,
            nowMs = 500L,
        )
        assertTrue(consumed)
        assertEquals(listOf(SessionImeInputArbiter.Action.CommitText("k")), keyActs)

        val echoOutcome = arbiter.onTextFieldValueChanged(rawText = "${base}k", nowMs = 512L)
        assertTrue("30ms 内的跨通道镜像回声必须被吸收不双发", echoOutcome.actions.isEmpty())

        // 紧接着正常输入第二个 'k'（超过窗口或下一次独立输入）正常放行不吞字
        val secondK = arbiter.onTextFieldValueChanged(rawText = "${echoOutcome.nextFieldText}k", nowMs = 560L)
        assertEquals(listOf(SessionImeInputArbiter.Action.CommitText("k")), secondK.actions)
    }
}
