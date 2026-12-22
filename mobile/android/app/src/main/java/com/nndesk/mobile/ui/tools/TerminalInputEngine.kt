// @author kongweiguang
package com.nndesk.mobile.ui.tools

import android.view.KeyEvent

/**
 * 多哨兵零宽前缀字符数量。
 *
 * 设计原因：预置 8 枚零宽空格（`\u200B`），即使在同一帧 VSync 重组前用户连续快速按下多次软键盘退格键
 * （`InputConnection.deleteSurroundingText(1, 0)`），缓冲区也能逐枚递减并精确识别每一次退格，绝不因单哨兵删空而吞键。
 */
const val TERMINAL_IME_SENTINEL_COUNT: Int = 8

/** 默认 8 枚零宽空格构成的初始哨兵缓冲区文本。 */
val TERMINAL_IME_INITIAL_BUFFER: String = TERMINAL_IME_SENTINEL.repeat(TERMINAL_IME_SENTINEL_COUNT)

/** 当缓冲区前导哨兵被退格消耗至小于等于该阈值且无拼音组词时，触发回绕充能。 */
private const val MIN_REMAINING_SENTINELS: Int = 2

/** 当已提交缓冲区累积超过该长度且无拼音组词时，触发平滑回绕裁剪，防止长会话字符串无限增长。 */
private const val MAX_BUFFER_LEN_BEFORE_WRAP: Int = 64

/** 畸形输入法对同一次按键同时派发 `KeyEvent` 与 `InputConnection.commitText` 时的单次镜像抑制时间窗（毫秒）。 */
private const val CROSS_CHANNEL_ECHO_WINDOW_MS: Long = 25L

/** 远程终端底部虚拟键盘展开模式。 */
enum class TerminalKeyboardMode {
    /** 收起虚拟键盘，最大化终端输出画布可视行数（仍接收外接物理键盘与 `adb input text`）。 */
    HIDDEN,

    /** 展开内置无自动纠错紧凑极客终端全键盘（6 行 × 10 列等比例网格）。 */
    GEEK_BUILTIN,

    /** 唤起系统输入法（用于中文拼音整句组词或手机语音输入）。 */
    SYSTEM_IME,
}

/**
 * 终端修饰键三态粘滞通用处理（供 `Shift` 与 `Alt` 复用，行为与 [TerminalCtrlLatchState] 完全一致）。
 */
typealias TerminalModifierLatchState = TerminalCtrlLatchState

/**
 * 有状态隐藏输入法增量更新输出快照。
 */
data class ImeSessionStepOutput(
    val bytesToSend: ByteArray,
    val nextBufferText: String,
    val nextSelectionIndex: Int,
    val preserveRawFieldValue: Boolean,
    val composingPreview: String,
    val consumeCtrlArmed: Boolean,
    val consumeAltArmed: Boolean,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ImeSessionStepOutput) return false
        return bytesToSend.contentEquals(other.bytesToSend) &&
            nextBufferText == other.nextBufferText &&
            nextSelectionIndex == other.nextSelectionIndex &&
            preserveRawFieldValue == other.preserveRawFieldValue &&
            composingPreview == other.composingPreview &&
            consumeCtrlArmed == other.consumeCtrlArmed &&
            consumeAltArmed == other.consumeAltArmed
    }

    override fun hashCode(): Int {
        var result = bytesToSend.contentHashCode()
        result = 31 * result + nextBufferText.hashCode()
        result = 31 * result + nextSelectionIndex
        result = 31 * result + preserveRawFieldValue.hashCode()
        result = 31 * result + composingPreview.hashCode()
        result = 31 * result + consumeCtrlArmed.hashCode()
        result = 31 * result + consumeAltArmed.hashCode()
        return result
    }
}

/**
 * 硬件按键 / `onPreviewKeyEvent` 处理结果。
 */
data class HardwareKeyStepOutput(
    val consumed: Boolean,
    val bytesToSend: ByteArray,
    val consumeCtrlArmed: Boolean = false,
    val consumeAltArmed: Boolean = false,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is HardwareKeyStepOutput) return false
        return consumed == other.consumed &&
            bytesToSend.contentEquals(other.bytesToSend) &&
            consumeCtrlArmed == other.consumeCtrlArmed &&
            consumeAltArmed == other.consumeAltArmed
    }

    override fun hashCode(): Int {
        var result = consumed.hashCode()
        result = 31 * result + bytesToSend.contentHashCode()
        result = 31 * result + consumeCtrlArmed.hashCode()
        result = 31 * result + consumeAltArmed.hashCode()
        return result
    }
}

/**
 * 远程终端零双发输入状态机协调器（纯 Kotlin 同步模型，零 Compose UI 帧延迟依赖）。
 *
 * 根治首轮 `echo NNNDEESKK_QAA_OK` 字符重复缺陷的三重核心机制：
 * 1. **同步可变基准快照（`committedBaseline`）**：不依赖异步 Compose 重组重置 `EditingBuffer`，
 *    即使同一 16ms 帧内连续到达多次 `onValueChange`（或 Shift/选区变化触发空回调），也严格按最长公共前缀（LCP）
 *    仅提取最新未发送后缀，从数学上杜绝历史前缀被二次 diff 发送；
 * 2. **`KeyDown` + `KeyUp` 成对拦截消费**：在无活跃拼音组词时，`onPreviewKeyEvent` 权威拦截功能键、修饰组合键与可打印键，
 *    并配对消费对应的 `KeyUp`，防止事件漏入 `BasicTextField` 引发二次提交；
 * 3. **单次跨通道镜像令牌（`PendingEchoToken`）**：若个别魔改输入法对同一次按键既派发 `KeyEvent` 又强行调用 `commitText`，
 *    在 `25ms` 窗口内精准 1:1 抵消一次相同载荷镜像，同时不影响同通道极速连敲相同字符（如 `--version`、`ll`、`111`）。
 */
class TerminalInputCoordinator {

    private data class PendingEchoToken(
        val bytes: ByteArray,
        val createdAtMs: Long,
    )

    private var committedBaseline: String = TERMINAL_IME_INITIAL_BUFFER
    private var preWrapBaseline: String? = null
    private var activeCompositionFlag: Boolean = false
    private val consumedKeyDownCodes: MutableSet<Int> = linkedSetOf()
    private var pendingEchoToken: PendingEchoToken? = null

    /** 当前输入法是否正处于未落定的中文拼音/候选词组词态。 */
    val hasActiveComposition: Boolean
        get() = activeCompositionFlag

    /** 当前同步维护的已提交基准字符串（供测试观测与重绑核对）。 */
    val currentBaselineText: String
        get() = committedBaseline

    /**
     * 在切换终端会话标签或重新聚焦时重置输入状态机，清空未决组词与按键消费记录。
     */
    fun reset(): String {
        committedBaseline = TERMINAL_IME_INITIAL_BUFFER
        preWrapBaseline = null
        activeCompositionFlag = false
        consumedKeyDownCodes.clear()
        pendingEchoToken = null
        return TERMINAL_IME_INITIAL_BUFFER
    }

    /**
     * 处理 `Modifier.onPreviewKeyEvent` 捕获的按键事件，确保 `KeyDown` 与 `KeyUp` 严格配对消费。
     */
    fun onKeyEvent(
        isKeyDown: Boolean,
        isKeyUp: Boolean,
        nativeKeyCode: Int,
        utf16CodePoint: Int,
        isCtrlPressed: Boolean = false,
        isAltPressed: Boolean = false,
        isShiftPressed: Boolean = false,
        ctrlLatched: Boolean = false,
        altLatched: Boolean = false,
        appCursorMode: Boolean = false,
        nowMs: Long = System.currentTimeMillis(),
    ): HardwareKeyStepOutput {
        if (isKeyUp) {
            val wasIntercepted = consumedKeyDownCodes.remove(nativeKeyCode)
            return HardwareKeyStepOutput(consumed = wasIntercepted, bytesToSend = ByteArray(0))
        }
        if (!isKeyDown) {
            return HardwareKeyStepOutput(consumed = false, bytesToSend = ByteArray(0))
        }

        // 若当前正处于中文拼音组词态，将退格/回车/字母交还给输入法修改拼音候选框，避免打断选词
        if (activeCompositionFlag) {
            return HardwareKeyStepOutput(consumed = false, bytesToSend = ByteArray(0))
        }

        // 忽略纯修饰键自身按下（Shift / Ctrl / Alt / Meta / CapsLock），仅在实际主键按下时编码
        if (isPureModifierKeyCode(nativeKeyCode)) {
            return HardwareKeyStepOutput(consumed = false, bytesToSend = ByteArray(0))
        }

        val mappedName = mapNativeKeyCodeName(nativeKeyCode)
        val ch = if (utf16CodePoint > 0) utf16CodePoint.toChar() else null
        val effectiveCtrl = isCtrlPressed || ctrlLatched
        val effectiveAlt = isAltPressed || altLatched

        val encodedBytes: ByteArray? = if (mappedName != null || effectiveCtrl || effectiveAlt) {
            encodeTerminalSpecialKey(
                keyName = mappedName ?: "",
                ctrl = effectiveCtrl,
                alt = effectiveAlt,
                shift = isShiftPressed,
                unicodeChar = ch,
                appCursorMode = appCursorMode,
            )
        } else if (ch != null && ch.code >= 0x20) {
            ch.toString().encodeToByteArray()
        } else {
            null
        }

        if (encodedBytes == null || encodedBytes.isEmpty()) {
            return HardwareKeyStepOutput(consumed = false, bytesToSend = ByteArray(0))
        }

        consumedKeyDownCodes.add(nativeKeyCode)
        pendingEchoToken = PendingEchoToken(bytes = encodedBytes, createdAtMs = nowMs)
        return HardwareKeyStepOutput(
            consumed = true,
            bytesToSend = encodedBytes,
            consumeCtrlArmed = ctrlLatched && effectiveCtrl,
            consumeAltArmed = altLatched && effectiveAlt,
        )
    }

    /**
     * 处理隐藏 `BasicTextField` 的 `onValueChange` 回调：
     * 剥离未确认的 `composition` 区间后，与同步 `committedBaseline` 做精确最长公共前缀（LCP）增量比对。
     */
    fun onImeValueChange(
        updatedText: String,
        compositionStart: Int? = null,
        compositionEnd: Int? = null,
        ctrlLatched: Boolean = false,
        altLatched: Boolean = false,
        nowMs: Long = System.currentTimeMillis(),
    ): ImeSessionStepOutput {
        val validCompRange = normalizeCompositionRange(updatedText.length, compositionStart, compositionEnd)
        activeCompositionFlag = validCompRange != null

        val composingPreview = if (validCompRange != null) {
            updatedText.substring(validCompRange.first, validCompRange.second)
                .replace(TERMINAL_IME_SENTINEL, "")
        } else {
            ""
        }

        // 剥离正在组词的区间，仅保留输入法已确认落定的文本与 committedBaseline 对比
        val nonComposingText = if (validCompRange != null) {
            updatedText.removeRange(validCompRange.first, validCompRange.second)
        } else {
            updatedText
        }

        // 若刚发生过缓冲区回绕重置，但同一帧内底层 EditingBuffer 尚未收到重组后的短哨兵文本，自动衔接回绕前基准
        val previousPreWrap = preWrapBaseline
        val usePreWrap = if (previousPreWrap == null) {
            false
        } else if (previousPreWrap.length <= MIN_REMAINING_SENTINELS + 2) {
            countLeadingSentinels(nonComposingText) <= MIN_REMAINING_SENTINELS
        } else {
            commonPrefixLength(previousPreWrap, nonComposingText) > TERMINAL_IME_SENTINEL_COUNT + 4
        }
        val effectiveBaseline = if (usePreWrap && previousPreWrap != null) {
            previousPreWrap
        } else {
            if (previousPreWrap != null) preWrapBaseline = null
            committedBaseline
        }

        val lcp = commonPrefixLength(effectiveBaseline, nonComposingText)
        val deletedCharsPart = effectiveBaseline.substring(lcp)
        val insertedCharsPart = nonComposingText.substring(lcp).replace(TERMINAL_IME_SENTINEL, "")
        val deletedCount = deletedCharsPart.codePointCount(0, deletedCharsPart.length)

        var consumeCtrl = false
        var consumeAlt = false
        val outBytes = buildImeDeltaBytes(
            deletedCount = deletedCount,
            insertedText = insertedCharsPart,
            ctrlLatched = ctrlLatched,
            altLatched = altLatched,
            onCtrlConsumed = { consumeCtrl = true },
            onAltConsumed = { consumeAlt = true },
        )

        // 检查是否命中刚由 onKeyEvent 发送的单次跨通道镜像令牌
        val finalBytes = if (outBytes.isNotEmpty() && shouldSuppressCrossChannelEcho(outBytes, nowMs)) {
            consumeCtrl = false
            consumeAlt = false
            ByteArray(0)
        } else {
            outBytes
        }

        // 决定下一状态：有组词时原样保留 TextFieldValue 避免打断输入法；无组词且哨兵过少/过长时平滑回绕充能
        if (validCompRange != null) {
            if (effectiveBaseline === previousPreWrap) {
                preWrapBaseline = nonComposingText
            } else {
                committedBaseline = nonComposingText
            }
            return ImeSessionStepOutput(
                bytesToSend = finalBytes,
                nextBufferText = updatedText,
                nextSelectionIndex = updatedText.length,
                preserveRawFieldValue = true,
                composingPreview = composingPreview,
                consumeCtrlArmed = consumeCtrl,
                consumeAltArmed = consumeAlt,
            )
        }

        val leadingSentinels = countLeadingSentinels(nonComposingText)
        val needsWrap = leadingSentinels <= MIN_REMAINING_SENTINELS ||
            nonComposingText.length >= MAX_BUFFER_LEN_BEFORE_WRAP

        return if (needsWrap) {
            preWrapBaseline = nonComposingText
            committedBaseline = TERMINAL_IME_INITIAL_BUFFER
            ImeSessionStepOutput(
                bytesToSend = finalBytes,
                nextBufferText = TERMINAL_IME_INITIAL_BUFFER,
                nextSelectionIndex = TERMINAL_IME_INITIAL_BUFFER.length,
                preserveRawFieldValue = false,
                composingPreview = "",
                consumeCtrlArmed = consumeCtrl,
                consumeAltArmed = consumeAlt,
            )
        } else {
            preWrapBaseline = null
            committedBaseline = nonComposingText
            ImeSessionStepOutput(
                bytesToSend = finalBytes,
                nextBufferText = nonComposingText,
                nextSelectionIndex = nonComposingText.length,
                preserveRawFieldValue = false,
                composingPreview = "",
                consumeCtrlArmed = consumeCtrl,
                consumeAltArmed = consumeAlt,
            )
        }
    }

    private fun shouldSuppressCrossChannelEcho(candidate: ByteArray, nowMs: Long): Boolean {
        val token = pendingEchoToken ?: return false
        if (nowMs - token.createdAtMs > CROSS_CHANNEL_ECHO_WINDOW_MS || nowMs < token.createdAtMs) {
            pendingEchoToken = null
            return false
        }
        if (token.bytes.contentEquals(candidate)) {
            pendingEchoToken = null
            return true
        }
        return false
    }
}

/** 计算两个字符串的 UTF-16 安全最长公共前缀结束下标（不在代理对高低半区中间截断）。 */
private fun commonPrefixLength(a: String, b: String): Int {
    val limit = minOf(a.length, b.length)
    var i = 0
    while (i < limit && a[i] == b[i]) {
        i++
    }
    if (i > 0 && i < a.length && Character.isHighSurrogate(a[i - 1])) {
        i--
    } else if (i > 0 && i < b.length && Character.isHighSurrogate(b[i - 1])) {
        i--
    }
    return i
}

/** 规范化输入法 `composition` 区间边界，区间为空或越界时视为无活跃组词。 */
private fun normalizeCompositionRange(textLen: Int, start: Int?, end: Int?): Pair<Int, Int>? {
    if (start == null || end == null) return null
    val s = minOf(start, end).coerceIn(0, textLen)
    val e = maxOf(start, end).coerceIn(0, textLen)
    return if (e > s) s to e else null
}

/** 统计缓冲区头部剩余的零宽空格哨兵个数。 */
private fun countLeadingSentinels(text: String): Int {
    val sentinelChar = TERMINAL_IME_SENTINEL[0]
    var count = 0
    while (count < text.length && text[count] == sentinelChar) {
        count++
    }
    return count
}

/** 将计算出的退格数与新增确认字符串编码为终端标准字节流，支持粘滞 `Ctrl` / `Alt` 组合。 */
private inline fun buildImeDeltaBytes(
    deletedCount: Int,
    insertedText: String,
    ctrlLatched: Boolean,
    altLatched: Boolean,
    onCtrlConsumed: () -> Unit,
    onAltConsumed: () -> Unit,
): ByteArray {
    if (deletedCount <= 0 && insertedText.isEmpty()) return ByteArray(0)
    val deleteBytes = if (deletedCount > 0) ByteArray(deletedCount) { 0x7F } else ByteArray(0)
    if (insertedText.isEmpty()) return deleteBytes

    val normalized = insertedText.replace("\r\n", "\r").replace('\n', '\r')
    val insertBytes: ByteArray = if (ctrlLatched && normalized.length == 1) {
        val ctrlEncoded = encodeCtrlCharacter(normalized[0])
        if (ctrlEncoded != null) {
            onCtrlConsumed()
            if (altLatched) {
                onAltConsumed()
                byteArrayOf(0x1B) + ctrlEncoded
            } else {
                ctrlEncoded
            }
        } else {
            onCtrlConsumed()
            normalized.encodeToByteArray()
        }
    } else if (altLatched) {
        onAltConsumed()
        if (ctrlLatched) onCtrlConsumed()
        byteArrayOf(0x1B) + normalized.encodeToByteArray()
    } else {
        if (ctrlLatched) onCtrlConsumed()
        normalized.encodeToByteArray()
    }
    return if (deleteBytes.isEmpty()) insertBytes else deleteBytes + insertBytes
}

/** 判断 Android `nativeKeyCode` 是否为纯修饰键本身（按下修饰键自身不产生终端字节）。 */
internal fun isPureModifierKeyCode(nativeCode: Int): Boolean = when (nativeCode) {
    KeyEvent.KEYCODE_SHIFT_LEFT,
    KeyEvent.KEYCODE_SHIFT_RIGHT,
    KeyEvent.KEYCODE_CTRL_LEFT,
    KeyEvent.KEYCODE_CTRL_RIGHT,
    KeyEvent.KEYCODE_ALT_LEFT,
    KeyEvent.KEYCODE_ALT_RIGHT,
    KeyEvent.KEYCODE_META_LEFT,
    KeyEvent.KEYCODE_META_RIGHT,
    KeyEvent.KEYCODE_CAPS_LOCK,
    KeyEvent.KEYCODE_NUM_LOCK,
    KeyEvent.KEYCODE_SCROLL_LOCK,
    KeyEvent.KEYCODE_FUNCTION,
    -> true
    else -> false
}
