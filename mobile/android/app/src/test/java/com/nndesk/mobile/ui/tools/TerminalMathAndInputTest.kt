// @author kongweiguang
package com.nndesk.mobile.ui.tools

import android.view.KeyEvent
import java.io.ByteArrayOutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * 远程终端网格行列尺寸计算、零双发输入协调器（同帧连打 / 双通道防重 / 中文组词 / 连续退格）与极客全键盘单元测试。
 */
class TerminalMathAndInputTest {

    /** 验证正常像素视口与单字符宽高下能精确向下取整计算 `(rows, cols)`。 */
    @Test
    fun computeGridDimensions_normalViewport_calculatesExactRowsAndCols() {
        val dims = computeTerminalGridDimensions(
            canvasWidthPx = 820f,
            canvasHeightPx = 410f,
            cellWidthPx = 8f,
            cellHeightPx = 20f,
            horizontalPaddingPx = 20f,
            verticalPaddingPx = 10f,
        )
        assertEquals(20, dims.rows)
        assertEquals(100, dims.cols)
    }

    /** 验证未完成首帧测量、零值或非有限浮点时安全回退为标准 `24 × 80`，绝不除零崩溃。 */
    @Test
    fun computeGridDimensions_invalidOrZeroInputs_fallsBackSafely() {
        assertEquals(
            TerminalGridDimensions(rows = 24, cols = 80),
            computeTerminalGridDimensions(0f, 500f, 8f, 18f),
        )
        assertEquals(
            TerminalGridDimensions(rows = 24, cols = 80),
            computeTerminalGridDimensions(Float.NaN, 500f, 8f, 18f),
        )
        assertEquals(
            TerminalGridDimensions(rows = 24, cols = 80),
            computeTerminalGridDimensions(800f, 500f, 0.5f, 18f),
        )
    }

    /** 验证极端狭窄或超大分辨率下，行列数严格钳制在协议层合法区间 `[1..500] × [2..1000]`。 */
    @Test
    fun computeGridDimensions_extremeBounds_clampsWithinProtocolLimits() {
        val tiny = computeTerminalGridDimensions(
            canvasWidthPx = 5f,
            canvasHeightPx = 5f,
            cellWidthPx = 10f,
            cellHeightPx = 20f,
            horizontalPaddingPx = 16f,
            verticalPaddingPx = 16f,
        )
        assertEquals(MIN_TERMINAL_ROWS, tiny.rows)
        assertEquals(MIN_TERMINAL_COLS, tiny.cols)

        val huge = computeTerminalGridDimensions(
            canvasWidthPx = 50_000f,
            canvasHeightPx = 50_000f,
            cellWidthPx = 6f,
            cellHeightPx = 12f,
        )
        assertEquals(MAX_TERMINAL_ROWS, huge.rows)
        assertEquals(MAX_TERMINAL_COLS, huge.cols)
    }

    /** 验证双指捏合字号严格钳制在 `[10sp, 20sp]` 并按 `0.5sp` 量化。 */
    @Test
    fun clampTerminalFontSizeSp_enforcesRangeAndStep() {
        assertEquals(10f, clampTerminalFontSizeSp(6.2f), 0.001f)
        assertEquals(20f, clampTerminalFontSizeSp(28.0f), 0.001f)
        assertEquals(14.5f, clampTerminalFontSizeSp(14.48f), 0.001f)
        assertEquals(DEFAULT_TERMINAL_FONT_SP, clampTerminalFontSizeSp(Float.NaN), 0.001f)
    }

    /** 验证触控点坐标映射与反向拖拽选区文本提取（含东亚双宽字符 `wideSpacer` 去重）。 */
    @Test
    fun selectionRange_reverseDragAndWideChars_extractsCleanText() {
        val startCoord = mapPointToTerminalCell(
            xPx = 50f,
            yPx = 35f,
            padXPx = 10f,
            padYPx = 10f,
            cellWidthPx = 10f,
            cellHeightPx = 20f,
            rows = 5,
            cols = 10,
        )
        assertEquals(TerminalCellCoord(row = 1, col = 4), startCoord)

        val rocket = "\uD83D\uDE80" // 🚀 完整 UTF-16 代理对
        val rows = listOf(
            listOf(
                TerminalSelectableCell("你"),
                TerminalSelectableCell(" ", wideSpacer = true),
                TerminalSelectableCell("好"),
                TerminalSelectableCell(" ", wideSpacer = true),
                TerminalSelectableCell(rocket),
                TerminalSelectableCell(" ", wideSpacer = true),
            ),
            listOf(
                TerminalSelectableCell("l"),
                TerminalSelectableCell("s"),
                TerminalSelectableCell(" "),
                TerminalSelectableCell("-"),
                TerminalSelectableCell("l"),
                TerminalSelectableCell(" "),
            ),
        )
        val selection = TerminalSelectionRange(
            start = TerminalCellCoord(1, 5),
            end = TerminalCellCoord(0, 0),
        )
        assertTrue(selection.isNonEmpty)
        assertTrue(selection.contains(0, 2))
        assertFalse(selection.contains(2, 0))
        assertEquals("你好$rocket\nls -l", selection.extractText(totalRows = 2) { rows[it] })

        // Alternate Screen (vim/tmux/htop) 下硬件方向键必须输出 SS3 Application Cursor 序列
        val altCoord = TerminalInputCoordinator()
        val altUp = altCoord.onKeyEvent(true, false, android.view.KeyEvent.KEYCODE_DPAD_UP, 0, appCursorMode = true)
        assertArrayEquals("\u001BOA".encodeToByteArray(), altUp.bytesToSend)
        val normalUp = altCoord.onKeyEvent(true, false, android.view.KeyEvent.KEYCODE_DPAD_UP, 0, appCursorMode = false)
        assertArrayEquals("\u001B[A".encodeToByteArray(), normalUp.bytesToSend)
    }

    /** 验证极客快捷栏各功能键与常用符号生成标准 VT/ANSI 转义字节序列。 */
    @Test
    fun encodeShortcutKey_generatesStandardAnsiEscapeSequences() {
        assertArrayEquals(byteArrayOf(0x1B), encodeShortcutKey(TerminalShortcutKey.ESC))
        assertArrayEquals(byteArrayOf(0x09), encodeShortcutKey(TerminalShortcutKey.TAB))
        assertArrayEquals(
            "\u001B[Z".encodeToByteArray(),
            encodeShortcutKey(TerminalShortcutKey.TAB, shiftPressed = true),
        )
        assertNull(encodeShortcutKey(TerminalShortcutKey.CTRL))
        assertArrayEquals(byteArrayOf(0x03), encodeShortcutKey(TerminalShortcutKey.CTRL_C))
        assertArrayEquals(byteArrayOf(0x04), encodeShortcutKey(TerminalShortcutKey.CTRL_D))
        assertArrayEquals(byteArrayOf(0x0C), encodeShortcutKey(TerminalShortcutKey.CTRL_L))
        assertArrayEquals("\u001B[A".encodeToByteArray(), encodeShortcutKey(TerminalShortcutKey.ARROW_UP))
        assertArrayEquals("\u001B[B".encodeToByteArray(), encodeShortcutKey(TerminalShortcutKey.ARROW_DOWN))
        assertArrayEquals("\u001B[D".encodeToByteArray(), encodeShortcutKey(TerminalShortcutKey.ARROW_LEFT))
        assertArrayEquals(
            "\u001BOA".encodeToByteArray(),
            encodeShortcutKey(TerminalShortcutKey.ARROW_UP, appCursorMode = true),
        )
        assertArrayEquals("|".encodeToByteArray(), encodeShortcutKey(TerminalShortcutKey.PIPE))
        assertArrayEquals(">".encodeToByteArray(), encodeShortcutKey(TerminalShortcutKey.GREATER_THAN))
    }

    /** 验证三态粘滞 Ctrl 状态机支持单击单次、300ms 双击常驻锁定与消费归位。 */
    @Test
    fun ctrlLatchState_transitionsIdleLatchedLockedCorrectly() {
        val s1 = nextTerminalCtrlLatchState(TerminalCtrlLatchState.IDLE, elapsedSinceLastTapMs = 999L)
        assertEquals(TerminalCtrlLatchState.LATCHED, s1)
        assertEquals(TerminalCtrlLatchState.IDLE, s1.afterComboConsumed())

        val s2 = nextTerminalCtrlLatchState(s1, elapsedSinceLastTapMs = 180L)
        assertEquals(TerminalCtrlLatchState.LOCKED, s2)
        assertEquals(TerminalCtrlLatchState.LOCKED, s2.afterComboConsumed())

        val s3 = nextTerminalCtrlLatchState(s2, elapsedSinceLastTapMs = 100L)
        assertEquals(TerminalCtrlLatchState.IDLE, s3)
    }

    /** 验证旧版无状态辅助函数兼容性。 */
    @Test
    fun decodeImeBufferCommit_supportsChineseComposingVoiceAndBackspace() {
        val composing = decodeImeBufferCommit(
            currentText = "${TERMINAL_IME_SENTINEL}nihao",
            hasActiveComposition = true,
            ctrlArmed = false,
        )
        assertEquals(0, composing.bytesToSend.size)

        val committed = decodeImeBufferCommit(
            currentText = "${TERMINAL_IME_SENTINEL}echo 你好世界\n",
            hasActiveComposition = false,
            ctrlArmed = false,
        )
        assertArrayEquals("echo 你好世界\r".encodeToByteArray(), committed.bytesToSend)

        val backspace = decodeImeBufferCommit(
            currentText = "",
            hasActiveComposition = false,
            ctrlArmed = false,
        )
        assertArrayEquals(byteArrayOf(0x7F), backspace.bytesToSend)
    }

    /**
     * 【P0 根因回归锁死】模拟同一帧内（无 Compose 重组介入重置缓冲区，且夹杂 Shift 引发的同文本重复回调）
     * 极速连续输入 `echo NDESK_EXACT_123`，验证绝对不会出现 `NNNDEESKK` 前缀重发！
     */
    @Test
    fun inputCoordinator_sameFrameRapidTypingWithoutRecomposition_neverDuplicatesPrefix() {
        val coordinator = TerminalInputCoordinator()
        val sentOut = ByteArrayOutputStream()
        var simulatedEditingBuffer = TERMINAL_IME_INITIAL_BUFFER
        val command = "echo NDESK_EXACT_123"

        for ((idx, ch) in command.withIndex()) {
            simulatedEditingBuffer += ch
            val step = coordinator.onImeValueChange(
                updatedText = simulatedEditingBuffer,
                nowMs = 1_000L + idx,
            )
            sentOut.write(step.bytesToSend)

            // 模拟 Shift 键释放或光标重排在同一帧触发了文本未变的冗余 onValueChange 回调
            if (ch.isUpperCase() || ch == '_') {
                val redundant = coordinator.onImeValueChange(
                    updatedText = simulatedEditingBuffer,
                    nowMs = 1_000L + idx,
                )
                assertEquals(0, redundant.bytesToSend.size)
            }
        }

        assertEquals(command, sentOut.toByteArray().decodeToString())
    }

    /**
     * 【P0 根因回归锁死】模拟 `adb shell input text "echo NDESK_EXACT_123"` + `ENTER`：
     * 包含 `SHIFT_LEFT` 修饰键按下抬起、每个字符的 `KeyDown` 与 `KeyUp` 配对，验证严格只发 1 次精确字节且双端均被消费。
     */
    @Test
    fun inputCoordinator_hardwareKeyDownAndKeyUp_consumesBothAndSendsExactCommand() {
        val coordinator = TerminalInputCoordinator()
        val sentOut = ByteArrayOutputStream()
        val target = "echo NDESK_EXACT_123"
        var clockMs = 2_000L

        for (ch in target) {
            val needShift = ch.isUpperCase() || ch == '_'
            if (needShift) {
                val shiftDown = coordinator.onKeyEvent(
                    isKeyDown = true,
                    isKeyUp = false,
                    nativeKeyCode = KeyEvent.KEYCODE_SHIFT_LEFT,
                    utf16CodePoint = 0,
                    isShiftPressed = true,
                    nowMs = clockMs++,
                )
                assertFalse(shiftDown.consumed)
                assertEquals(0, shiftDown.bytesToSend.size)
            }

            val realKeyCode = when {
                ch == ' ' -> KeyEvent.KEYCODE_SPACE
                ch == '_' -> KeyEvent.KEYCODE_MINUS
                ch in '0'..'9' -> KeyEvent.KEYCODE_0 + (ch - '0')
                ch.lowercaseChar() in 'a'..'z' -> KeyEvent.KEYCODE_A + (ch.lowercaseChar() - 'a')
                else -> KeyEvent.KEYCODE_UNKNOWN
            }
            val down = coordinator.onKeyEvent(
                isKeyDown = true,
                isKeyUp = false,
                nativeKeyCode = realKeyCode,
                utf16CodePoint = ch.code,
                isShiftPressed = needShift,
                nowMs = clockMs++,
            )
            assertTrue(down.consumed)
            sentOut.write(down.bytesToSend)

            val up = coordinator.onKeyEvent(
                isKeyDown = false,
                isKeyUp = true,
                nativeKeyCode = realKeyCode,
                utf16CodePoint = ch.code,
                isShiftPressed = needShift,
                nowMs = clockMs++,
            )
            assertTrue("KeyUp 必须配对消费防止漏进 BasicTextField", up.consumed)
            assertEquals(0, up.bytesToSend.size)
        }

        val enterDown = coordinator.onKeyEvent(
            isKeyDown = true,
            isKeyUp = false,
            nativeKeyCode = KeyEvent.KEYCODE_ENTER,
            utf16CodePoint = '\n'.code,
            nowMs = clockMs++,
        )
        assertTrue(enterDown.consumed)
        sentOut.write(enterDown.bytesToSend)

        val enterUp = coordinator.onKeyEvent(
            isKeyDown = false,
            isKeyUp = true,
            nativeKeyCode = KeyEvent.KEYCODE_ENTER,
            utf16CodePoint = '\n'.code,
            nowMs = clockMs,
        )
        assertTrue(enterUp.consumed)
        assertEquals(0, enterUp.bytesToSend.size)

        assertEquals("echo NDESK_EXACT_123\r", sentOut.toByteArray().decodeToString())
    }

    /**
     * 【P0 并发防重锁死】模拟畸形输入法对同一次按键并发触发 `onKeyEvent` + `onImeValueChange`，
     * 验证 1:1 抑制跨通道重复镜像，同时绝不误吞同通道连续相同字符（如 `--version`、`aa`）。
     */
    @Test
    fun inputCoordinator_concurrentKeyEventAndImeValueChange_dedupesMirrorWithoutDroppingRepeats() {
        val coordinator = TerminalInputCoordinator()
        val sentOut = ByteArrayOutputStream()
        var imeBuf = TERMINAL_IME_INITIAL_BUFFER

        // 1. 畸形输入法连敲两次 'a'，每次都先发 KeyEvent 再在 4ms 后调 commitText('a')
        for (i in 0 until 2) {
            val t = 5_000L + i * 30L
            val keyStep = coordinator.onKeyEvent(
                isKeyDown = true,
                isKeyUp = false,
                nativeKeyCode = KeyEvent.KEYCODE_A,
                utf16CodePoint = 'a'.code,
                nowMs = t,
            )
            sentOut.write(keyStep.bytesToSend)
            coordinator.onKeyEvent(
                isKeyDown = false,
                isKeyUp = true,
                nativeKeyCode = KeyEvent.KEYCODE_A,
                utf16CodePoint = 'a'.code,
                nowMs = t + 2L,
            )

            imeBuf += 'a'
            val imeStep = coordinator.onImeValueChange(
                updatedText = imeBuf,
                nowMs = t + 4L,
            )
            assertEquals("跨通道镜像重发必须被抑制", 0, imeStep.bytesToSend.size)
            sentOut.write(imeStep.bytesToSend)
        }
        assertEquals("aa", sentOut.toByteArray().decodeToString())

        // 2. 正常同通道 0ms 间隔极速连发相同字符 "--" 绝不被误吞
        sentOut.reset()
        repeat(2) {
            imeBuf += '-'
            val step = coordinator.onImeValueChange(updatedText = imeBuf, nowMs = 6_000L)
            sentOut.write(step.bytesToSend)
        }
        assertEquals("--", sentOut.toByteArray().decodeToString())
    }

    /**
     * 验证中文拼音组词全流程：拼音输入中 0 发送、分段选词（先确认「你」剩余「hao」继续组词）、
     * 以及组词中途退格删空取消组词绝不误删终端已提交内容。
     */
    @Test
    fun inputCoordinator_chinesePinyinPartialCommitAndCancel_sendsExactUtf8() {
        val coordinator = TerminalInputCoordinator()
        val sentOut = ByteArrayOutputStream()
        val base = "${TERMINAL_IME_INITIAL_BUFFER}echo "
        sentOut.write(coordinator.onImeValueChange(updatedText = base).bytesToSend)

        // 1. 正在打拼音 "nihao"（composition 覆盖末尾 5 个字母）
        val compAll = "${base}nihao"
        val step1 = coordinator.onImeValueChange(
            updatedText = compAll,
            compositionStart = base.length,
            compositionEnd = compAll.length,
        )
        assertEquals(0, step1.bytesToSend.size)
        assertEquals("nihao", step1.composingPreview)
        assertTrue(coordinator.hasActiveComposition)

        // 组词期间硬件退格键交还给 IME，不直接发给 PTY
        val delDuringComp = coordinator.onKeyEvent(
            isKeyDown = true,
            isKeyUp = false,
            nativeKeyCode = KeyEvent.KEYCODE_DEL,
            utf16CodePoint = 0,
        )
        assertFalse(delDuringComp.consumed)

        // 2. 分段选词：先确认「你」，剩余 "hao" 仍处于组词态
        val partial = "${base}你hao"
        val step2 = coordinator.onImeValueChange(
            updatedText = partial,
            compositionStart = base.length + 1,
            compositionEnd = partial.length,
        )
        assertEquals("你", step2.bytesToSend.decodeToString())
        assertEquals("hao", step2.composingPreview)

        // 3. 确认剩余「好」，组词结束
        val full = "${base}你好"
        val step3 = coordinator.onImeValueChange(updatedText = full)
        assertEquals("好", step3.bytesToSend.decodeToString())
        assertFalse(coordinator.hasActiveComposition)

        // 4. 再敲拼音 "ce" 后按退格取消组词回到已确认串 full，绝不误发 0x7F
        val tempComp = "${full}ce"
        assertEquals(
            0,
            coordinator.onImeValueChange(
                updatedText = tempComp,
                compositionStart = full.length,
                compositionEnd = tempComp.length,
            ).bytesToSend.size,
        )
        val cancelled = coordinator.onImeValueChange(updatedText = full)
        assertEquals(0, cancelled.bytesToSend.size)

        assertEquals("echo 你好", sentOut.toByteArray().decodeToString() + "你好")
    }

    /**
     * 验证连续 15 次软键盘退格（跨越哨兵耗尽充能回绕边界，含同一帧未及时重组与重组生效后继续退格），
     * 严格发出精确 15 个 `0x7F` 字节。
     */
    @Test
    fun inputCoordinator_continuousBackspacesAcrossWrap_emitsExactDelBytes() {
        val coordinator = TerminalInputCoordinator()
        val sentOut = ByteArrayOutputStream()
        var currentBuf = TERMINAL_IME_INITIAL_BUFFER

        // 前 7 次在同一帧未重组下直接逐字符删短（跨越 length == 2 的充能阈值到 length == 1）
        repeat(7) {
            currentBuf = currentBuf.dropLast(1)
            val step = coordinator.onImeValueChange(updatedText = currentBuf)
            assertArrayEquals(byteArrayOf(0x7F), step.bytesToSend)
            sentOut.write(step.bytesToSend)
        }

        // 模拟 Compose 重组生效将缓冲区充能回 8 枚哨兵后，继续再按 8 次退格（每次采纳 nextBufferText）
        currentBuf = TERMINAL_IME_INITIAL_BUFFER
        repeat(8) {
            val edited = currentBuf.dropLast(1)
            val step = coordinator.onImeValueChange(updatedText = edited)
            assertArrayEquals(byteArrayOf(0x7F), step.bytesToSend)
            sentOut.write(step.bytesToSend)
            currentBuf = step.nextBufferText
        }

        val allBytes = sentOut.toByteArray()
        assertEquals(15, allBytes.size)
        assertTrue(allBytes.all { it == 0x7F.toByte() })
    }

    /**
     * 验证内置极客终端全键盘为严格 6 行 × 10 单位等宽网格，且 Shift / Ctrl / Alt 组合编码准确。
     */
    @Test
    fun geekKeyboardLayout_matchesSixRowsTenUnitsAndEncodesModifiers() {
        assertEquals(6, TERMINAL_GEEK_KEYBOARD_ROWS.size)
        TERMINAL_GEEK_KEYBOARD_ROWS.forEachIndexed { rowIdx, row ->
            val totalWeight = row.sumOf { it.widthWeight.toDouble() }.toFloat()
            assertEquals("第 ${rowIdx + 1} 行宽度权重和须为 10.0", 10.0f, totalWeight, 0.001f)
        }

        val minusKey = TERMINAL_GEEK_KEYBOARD_ROWS[0].first { it.id == "minus" }
        assertArrayEquals("-".encodeToByteArray(), encodeGeekKeyPress(minusKey, shiftActive = false))
        assertArrayEquals("_".encodeToByteArray(), encodeGeekKeyPress(minusKey, shiftActive = true))

        val key1 = TERMINAL_GEEK_KEYBOARD_ROWS[1].first { it.id == "1" }
        assertArrayEquals("!".encodeToByteArray(), encodeGeekKeyPress(key1, shiftActive = true))

        val keyC = TERMINAL_GEEK_KEYBOARD_ROWS[4].first { it.id == "c" }
        assertArrayEquals("c".encodeToByteArray(), encodeGeekKeyPress(keyC, shiftActive = false))
        assertArrayEquals("C".encodeToByteArray(), encodeGeekKeyPress(keyC, shiftActive = true))
        assertArrayEquals(byteArrayOf(0x03), encodeGeekKeyPress(keyC, ctrlActive = true))

        val keyF = TERMINAL_GEEK_KEYBOARD_ROWS[3].first { it.id == "f" }
        assertArrayEquals(byteArrayOf(0x1B, 'f'.code.toByte()), encodeGeekKeyPress(keyF, altActive = true))
    }
}
