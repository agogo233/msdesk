// @author kongweiguang
package com.nndesk.mobile.ui.session

/**
 * 软键盘（IME）与按键事件唯一权威仲裁器（`SessionImeInputArbiter`）：
 *
 * 设计原因与根治目标：
 * 1. **根治同帧多次 `onValueChange` 异步重组竞态导致的字符双发**：
 *    在 Jetpack Compose 中，`BasicTextField(value = state)` 的状态回写需等待下一帧重组生效。
 *    若每次 `onValueChange` 都强行将文本重置为单哨兵 `"\u200B"` 并用 `.replace("\u200B", "")` 提取全量文本，
 *    当 `adb shell input text`、高速软键盘连敲或滑行输入在同一帧内连续回调两次 `onValueChange("\u200Ba")` ->
 *    `onValueChange("\u200Bab")` 时，前一个字符 `"a"` 会被重复提取发送两遍（产生 `NNNDEESKK` 双发缺陷）。
 *    本仲裁器内部维护**同步立即更新**的已确认缓冲区快照 [committedSnapshot]，采用最长公共前缀（LCP）增量比对，
 *    平常顺着输入缓冲自然演进，仅在哨兵耗尽或超长空闲时重置，从数学根源保证任意同帧突发输入严格只发送 1 次增量。
 * 2. **根治 `KeyEvent` 与 `onValueChange` 双通道重复触发**：
 *    当外接键盘、`adb input` 或部分输入法发送硬件/虚拟 `KeyEvent` 时，由 [onInterceptKeyEvent] 在非拼音组词态下
 *    统一拦截可识别控制键、组合键与 ASCII 可打印键，并在 `KeyDown` 与 `KeyUp` **成对返回 `true` 消费**，
 *    彻底阻断事件漏入 `BasicTextField` 引发二次 `onValueChange` 或 `KeyboardActions` 重复回车。
 * 3. **完美兼容中文拼音组词与语音整句输入**：
 *    拼音组词期间（`composition != null`）剥离未确认的 composing 区，组词中途增删拼音字母绝不误发远端字符或误删远端文本；
 *    候选词确认上屏（含半句分段确认）瞬间精准提取确认文本走 Unicode 通道单次发送。
 */
class SessionImeInputArbiter {

    /**
     * 仲裁器单次输出的确定性动作。
     */
    sealed interface Action {
        data class OrdinaryHidKey(val hidUsage: Int, val implicitShift: Boolean = false) : Action
        data class HardwareHidKeyEdge(val hidUsage: Int, val pressed: Boolean, val hardwareModifiersMask: Int = 0) : Action
        data class CommitText(val text: String) : Action
    }

    /**
     * `onValueChange` 处理结果：同时返回更新后的输入框文本/选区及需下发远端的唯一动作序列。
     */
    data class TextChangeOutcome(
        val nextFieldText: String,
        val nextSelectionCursor: Int,
        val resetComposition: Boolean,
        val actions: List<Action>,
    )

    private var sentinelCycleIndex: Int = 0
    private var committedSnapshot: String = currentSentinelString()
    private var currentlyComposing: Boolean = false
    private val consumedKeyDownCodes = HashSet<Int>()
    private val heldPhysicalModifierCodes = HashSet<Int>()
    private var lastInterceptedChar: Char? = null
    private var lastInterceptedAtMs: Long = -1_000L

    /** 当前是否处于输入法拼音/候选词组合态。 */
    val isComposing: Boolean
        get() = currentlyComposing

    /**
     * 轮换生成与上一次长度不同的零宽哨兵串（8 -> 9 -> 10 循环），
     * 彻底打破 Compose `SnapshotMutableState` 与 `CoreTextField` 内部的结构相等性短路，强制刷新底层 `EditingBuffer`。
     */
    fun resetAndGetSentinelText(): String {
        sentinelCycleIndex = (sentinelCycleIndex + 1) % SENTINEL_POOL_LENGTHS.size
        val nextSentinel = currentSentinelString()
        committedSnapshot = nextSentinel
        currentlyComposing = false
        consumedKeyDownCodes.clear()
        heldPhysicalModifierCodes.clear()
        lastInterceptedChar = null
        lastInterceptedAtMs = -1_000L
        return nextSentinel
    }

    private fun rotateSentinelBuffer(): String {
        sentinelCycleIndex = (sentinelCycleIndex + 1) % SENTINEL_POOL_LENGTHS.size
        val nextSentinel = currentSentinelString()
        committedSnapshot = nextSentinel
        return nextSentinel
    }

    private fun currentSentinelString(): String =
        SENTINEL_CHAR_STR.repeat(SENTINEL_POOL_LENGTHS[sentinelCycleIndex])

    /**
     * 在隐藏 `BasicTextField` 的 `onPreviewKeyEvent` 中调用，严格守住唯一按键通道：
     * - 返回 `consumed = true` 时，调用方必须在 `ACTION_DOWN` 与 `ACTION_UP` 均消费该事件，绝不放行至 `BasicTextField`；
     * - 系统音量键、返回键始终返回 `consumed = false` 交由系统处理；
     * - 正在中文拼音组词（[isComposing] 为 `true`）时，仅拦截 `Escape`，其余按键交还输入法完成选词/删拼音。
     */
    fun onInterceptKeyEvent(
        keyCode: Int,
        isKeyDown: Boolean,
        isKeyUp: Boolean,
        unicodeChar: Int,
        isVirtualDevice: Boolean,
        isCtrlPressed: Boolean,
        isAltPressed: Boolean,
        isMetaPressed: Boolean,
        isShiftPressed: Boolean,
        repeatCount: Int = 0,
        nowMs: Long = 0L,
    ): Pair<Boolean, List<Action>> {
        if (!isKeyDown && !isKeyUp) {
            return false to emptyList()
        }
        if (isSystemPassthroughKey(keyCode)) {
            return false to emptyList()
        }

        // 若此前在 KeyDown 已被本仲裁器消费，对应的 KeyUp 必须无条件配对消费，严防漏入下层组件！
        if (isKeyUp && consumedKeyDownCodes.remove(keyCode)) {
            if (heldPhysicalModifierCodes.remove(keyCode)) {
                val modHid = HidKeyCatalog.androidKeyCodeToHid(keyCode)
                if (modHid != null) {
                    val hwMask = buildHardwareModMask(isShiftPressed, isCtrlPressed, isAltPressed, isMetaPressed)
                    return true to listOf(Action.HardwareHidKeyEdge(modHid, pressed = false, hardwareModifiersMask = hwMask))
                }
            }
            return true to emptyList()
        }

        // 拼音组词期间不抢占输入法的退格、空格、数字选词与回车键，仅拦截 Esc
        if (currentlyComposing && keyCode != KEYCODE_ESCAPE) {
            return false to emptyList()
        }

        // 单独修饰键处理：虚拟键盘（如 adb input text 合成大写前导 Shift）仅消费不单独发粘滞包；实体外接键盘透传边沿
        if (isPureModifierKeyCode(keyCode)) {
            if (isKeyDown) {
                consumedKeyDownCodes.add(keyCode)
                if (!isVirtualDevice && repeatCount == 0) {
                    val modHid = HidKeyCatalog.androidKeyCodeToHid(keyCode)
                    if (modHid != null) {
                        heldPhysicalModifierCodes.add(keyCode)
                        val hwMask = buildHardwareModMask(isShiftPressed, isCtrlPressed, isAltPressed, isMetaPressed)
                        return true to listOf(Action.HardwareHidKeyEdge(modHid, pressed = true, hardwareModifiersMask = hwMask))
                    }
                }
            }
            return true to emptyList()
        }

        val hasChordMod = isCtrlPressed || isAltPressed || isMetaPressed

        // 1. 优先识别非打印控制键（Enter / Backspace / Del / Tab / Esc / 方向键 / Home..PgDn / F1..F12）
        val specialHid = resolveControlOrNavigationHid(keyCode)
        if (specialHid != null) {
            if (isKeyDown) {
                consumedKeyDownCodes.add(keyCode)
                return if (hasChordMod) {
                    val hwMask = buildHardwareModMask(isShiftPressed, isCtrlPressed, isAltPressed, isMetaPressed)
                    true to listOf(
                        Action.HardwareHidKeyEdge(specialHid, pressed = true, hardwareModifiersMask = hwMask),
                        Action.HardwareHidKeyEdge(specialHid, pressed = false, hardwareModifiersMask = hwMask),
                    )
                } else {
                    true to listOf(Action.OrdinaryHidKey(specialHid, implicitShift = isShiftPressed))
                }
            }
            return true to emptyList()
        }

        // 2. 带 Ctrl / Alt / Win 修饰组合的硬件键码（如外接键盘 Ctrl+C / Alt+F4）
        if (hasChordMod) {
            val mappedHid = HidKeyCatalog.androidKeyCodeToHid(keyCode)
            if (mappedHid != null) {
                if (isKeyDown) {
                    consumedKeyDownCodes.add(keyCode)
                    val hwMask = buildHardwareModMask(isShiftPressed, isCtrlPressed, isAltPressed, isMetaPressed)
                    return true to listOf(
                        Action.HardwareHidKeyEdge(mappedHid, pressed = true, hardwareModifiersMask = hwMask),
                        Action.HardwareHidKeyEdge(mappedHid, pressed = false, hardwareModifiersMask = hwMask),
                    )
                }
                return true to emptyList()
            }
        }

        // 3. 可打印字符 KeyEvent（如 adb shell input text、蓝牙键盘或发送 KeyEvent 的英文软键盘）
        if (unicodeChar >= 0x20) {
            val ch = unicodeChar.toChar()
            if (isKeyDown) {
                consumedKeyDownCodes.add(keyCode)
                lastInterceptedChar = ch
                lastInterceptedAtMs = nowMs
                return true to listOf(Action.CommitText(ch.toString()))
            }
            return true to emptyList()
        }

        // 4. 无 unicodeChar 但属于标准可映射硬件按键（兜底部分特殊外设键盘）
        val fallbackHid = HidKeyCatalog.androidKeyCodeToHid(keyCode)
        if (fallbackHid != null) {
            if (isKeyDown) {
                consumedKeyDownCodes.add(keyCode)
                return true to listOf(Action.OrdinaryHidKey(fallbackHid, implicitShift = isShiftPressed))
            }
            return true to emptyList()
        }

        return false to emptyList()
    }

    /**
     * 在隐藏 `BasicTextField` 的 `onValueChange` 中调用，通过同步快照 LCP 增量比对确保零重复发送：
     * - [rawText]：本次 `TextFieldValue.text`；
     * - [compositionStart] / [compositionEnd]：`TextFieldValue.composition` 的起止下标（无组词时均传 `-1`）。
     */
    fun onTextFieldValueChanged(
        rawText: String,
        compositionStart: Int = -1,
        compositionEnd: Int = -1,
        nowMs: Long = 0L,
    ): TextChangeOutcome {
        val hasValidComposition = compositionStart >= 0 &&
            compositionEnd > compositionStart &&
            compositionStart <= rawText.length &&
            compositionEnd <= rawText.length

        currentlyComposing = hasValidComposition

        // 剥离正在组词的拼音未确认区间，仅对已确认落定的文本做前后快照增量比对
        val confirmedText = if (hasValidComposition) {
            rawText.removeRange(compositionStart, compositionEnd)
        } else {
            rawText
        }

        val prev = committedSnapshot
        val commonPrefixLen = longestCommonPrefixLength(prev, confirmedText)

        // 计算被删除的已确认字符数（无论是删除了哨兵字符还是此前已确认字符，每少 1 个字符对应 1 次退格）
        val deletedCount = (prev.length - commonPrefixLen).coerceAtLeast(0)
        // 计算本次新确认追加的文本（剔除零宽哨兵字符，避免初始化或重置哨兵被误当作正文）
        val rawAdded = confirmedText.substring(commonPrefixLen)
        val cleanAdded = rawAdded.replace(SENTINEL_CHAR_STR, "")

        val actions = mutableListOf<Action>()
        repeat(deletedCount) {
            actions += Action.OrdinaryHidKey(HidKeyCatalog.BACKSPACE)
        }
        val isCrossChannelEcho = deletedCount == 0 &&
            !hasValidComposition &&
            cleanAdded.length == 1 &&
            lastInterceptedChar == cleanAdded[0] &&
            nowMs >= lastInterceptedAtMs &&
            (nowMs - lastInterceptedAtMs) <= CROSS_CHANNEL_ECHO_WINDOW_MS

        if (isCrossChannelEcho) {
            // 吸收魔改输入法在 KeyEvent 已被消费后仍向 InputConnection 镜像写入的同字符回声
            lastInterceptedChar = null
        } else if (cleanAdded.isNotEmpty()) {
            // 将换行符规范拆分为 ENTER 按键，其余字符按单字符或整句走 CommitText
            var chunkStart = 0
            for (i in cleanAdded.indices) {
                val c = cleanAdded[i]
                if (c == '\n' || c == '\r') {
                    if (i > chunkStart) {
                        actions += Action.CommitText(cleanAdded.substring(chunkStart, i))
                    }
                    if (c == '\n' || (i + 1 >= cleanAdded.length || cleanAdded[i + 1] != '\n')) {
                        actions += Action.OrdinaryHidKey(HidKeyCatalog.ENTER)
                    }
                    chunkStart = i + 1
                }
            }
            if (chunkStart < cleanAdded.length) {
                actions += Action.CommitText(cleanAdded.substring(chunkStart))
            }
        }

        // 若当前处于拼音组词中，必须原样保留 rawText 与组词区间，同时同步记录已确认基底
        if (hasValidComposition) {
            committedSnapshot = confirmedText
            return TextChangeOutcome(
                nextFieldText = rawText,
                nextSelectionCursor = rawText.length,
                resetComposition = false,
                actions = actions,
            )
        }

        // 非组词态：当哨兵余量不足或缓冲过长时，轮换为不等长的新哨兵池以强制穿透 CoreTextField 相等短路并刷新 EditingBuffer
        val leadingSentinels = countLeadingSentinels(confirmedText)
        return if (leadingSentinels < MIN_SENTINEL_RESERVE || confirmedText.length > MAX_BUFFER_BEFORE_COMPACT) {
            val rotated = rotateSentinelBuffer()
            TextChangeOutcome(
                nextFieldText = rotated,
                nextSelectionCursor = rotated.length,
                resetComposition = true,
                actions = actions,
            )
        } else {
            committedSnapshot = confirmedText
            TextChangeOutcome(
                nextFieldText = confirmedText,
                nextSelectionCursor = confirmedText.length,
                resetComposition = false,
                actions = actions,
            )
        }
    }

    companion object {
        const val SENTINEL_CHAR: Char = '\u200B'
        private const val SENTINEL_CHAR_STR: String = "\u200B"
        private val SENTINEL_POOL_LENGTHS: IntArray = intArrayOf(8, 9, 10)
        private const val MIN_SENTINEL_RESERVE: Int = 2
        private const val MAX_BUFFER_BEFORE_COMPACT: Int = 48
        private const val CROSS_CHANNEL_ECHO_WINDOW_MS: Long = 30L

        // Android KeyEvent 常量纯值对齐，规避 JVM 单元测试对 android.view.KeyEvent 桩的运行时耦合
        private const val KEYCODE_BACK: Int = 4
        private const val KEYCODE_DPAD_UP: Int = 19
        private const val KEYCODE_DPAD_DOWN: Int = 20
        private const val KEYCODE_DPAD_LEFT: Int = 21
        private const val KEYCODE_DPAD_RIGHT: Int = 22
        private const val KEYCODE_VOLUME_UP: Int = 24
        private const val KEYCODE_VOLUME_DOWN: Int = 25
        private const val KEYCODE_ALT_LEFT: Int = 57
        private const val KEYCODE_ALT_RIGHT: Int = 58
        private const val KEYCODE_SHIFT_LEFT: Int = 59
        private const val KEYCODE_SHIFT_RIGHT: Int = 60
        private const val KEYCODE_TAB: Int = 61
        private const val KEYCODE_ENTER: Int = 66
        private const val KEYCODE_DEL: Int = 67
        private const val KEYCODE_PAGE_UP: Int = 92
        private const val KEYCODE_PAGE_DOWN: Int = 93
        private const val KEYCODE_ESCAPE: Int = 111
        private const val KEYCODE_FORWARD_DEL: Int = 112
        private const val KEYCODE_CTRL_LEFT: Int = 113
        private const val KEYCODE_CTRL_RIGHT: Int = 114
        private const val KEYCODE_CAPS_LOCK: Int = 115
        private const val KEYCODE_META_LEFT: Int = 117
        private const val KEYCODE_META_RIGHT: Int = 118
        private const val KEYCODE_MOVE_HOME: Int = 122
        private const val KEYCODE_MOVE_END: Int = 123
        private const val KEYCODE_INSERT: Int = 124
        private const val KEYCODE_F1: Int = 131
        private const val KEYCODE_F12: Int = 142
        private const val KEYCODE_NUMPAD_ENTER: Int = 160
        private const val KEYCODE_VOLUME_MUTE: Int = 164

        private fun isSystemPassthroughKey(keyCode: Int): Boolean =
            keyCode == KEYCODE_BACK ||
                keyCode == KEYCODE_VOLUME_UP ||
                keyCode == KEYCODE_VOLUME_DOWN ||
                keyCode == KEYCODE_VOLUME_MUTE

        private fun isPureModifierKeyCode(keyCode: Int): Boolean =
            keyCode == KEYCODE_SHIFT_LEFT ||
                keyCode == KEYCODE_SHIFT_RIGHT ||
                keyCode == KEYCODE_CTRL_LEFT ||
                keyCode == KEYCODE_CTRL_RIGHT ||
                keyCode == KEYCODE_ALT_LEFT ||
                keyCode == KEYCODE_ALT_RIGHT ||
                keyCode == KEYCODE_META_LEFT ||
                keyCode == KEYCODE_META_RIGHT

        private fun resolveControlOrNavigationHid(keyCode: Int): Int? =
            when (keyCode) {
                KEYCODE_ENTER, KEYCODE_NUMPAD_ENTER -> HidKeyCatalog.ENTER
                KEYCODE_DEL -> HidKeyCatalog.BACKSPACE
                KEYCODE_FORWARD_DEL -> HidKeyCatalog.DELETE
                KEYCODE_TAB -> HidKeyCatalog.TAB
                KEYCODE_ESCAPE -> HidKeyCatalog.ESCAPE
                KEYCODE_DPAD_UP -> HidKeyCatalog.ARROW_UP
                KEYCODE_DPAD_DOWN -> HidKeyCatalog.ARROW_DOWN
                KEYCODE_DPAD_LEFT -> HidKeyCatalog.ARROW_LEFT
                KEYCODE_DPAD_RIGHT -> HidKeyCatalog.ARROW_RIGHT
                KEYCODE_MOVE_HOME -> HidKeyCatalog.HOME
                KEYCODE_MOVE_END -> HidKeyCatalog.END
                KEYCODE_PAGE_UP -> HidKeyCatalog.PAGE_UP
                KEYCODE_PAGE_DOWN -> HidKeyCatalog.PAGE_DOWN
                KEYCODE_INSERT -> HidKeyCatalog.INSERT
                KEYCODE_CAPS_LOCK -> 0x39
                in KEYCODE_F1..KEYCODE_F12 -> HidKeyCatalog.F1 + (keyCode - KEYCODE_F1)
                else -> null
            }

        private fun buildHardwareModMask(
            shift: Boolean,
            ctrl: Boolean,
            alt: Boolean,
            meta: Boolean,
        ): Int {
            var mask = 0
            if (shift) mask = mask or SessionModifierKey.Shift.flagBit
            if (ctrl) mask = mask or SessionModifierKey.Ctrl.flagBit
            if (alt) mask = mask or SessionModifierKey.Alt.flagBit
            if (meta) mask = mask or SessionModifierKey.Win.flagBit
            return mask
        }

        private fun longestCommonPrefixLength(a: String, b: String): Int {
            val limit = minOf(a.length, b.length)
            var idx = 0
            while (idx < limit && a[idx] == b[idx]) {
                idx++
            }
            return idx
        }

        private fun countLeadingSentinels(s: String): Int {
            var count = 0
            while (count < s.length && s[count] == SENTINEL_CHAR) {
                count++
            }
            return count
        }
    }
}
