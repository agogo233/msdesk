// @author kongweiguang
package com.nndesk.mobile.ui.tools

import kotlin.math.floor
import kotlin.math.roundToInt

/** 单设备最多同时开启的命名持久化终端会话硬上限（与 Rust 领域层 1:1 同源）。 */
const val MAX_PERSISTENT_TERMINAL_SESSIONS: Int = 5

/** 终端合法最小列数，防止极小视口引起除零或宽字符越界。 */
const val MIN_TERMINAL_COLS: Int = 2

/** 终端合法最大列数。 */
const val MAX_TERMINAL_COLS: Int = 1_000

/** 终端合法最小行数。 */
const val MIN_TERMINAL_ROWS: Int = 1

/** 终端合法最大行数。 */
const val MAX_TERMINAL_ROWS: Int = 500

/** 移动端双指捏合终端等宽字号下限（sp）。 */
const val MIN_TERMINAL_FONT_SP: Float = 10f

/** 移动端双指捏合终端等宽字号上限（sp）。 */
const val MAX_TERMINAL_FONT_SP: Float = 20f

/** 移动端终端默认等宽字号（sp）。 */
const val DEFAULT_TERMINAL_FONT_SP: Float = 13f

/** 视口像素或字号变动后触发远端 PTY resize 的防抖延迟（毫秒），避免捏合过程高频刷包。 */
const val TERMINAL_RESIZE_DEBOUNCE_MS: Long = 120L

/**
 * 隐藏输入法缓冲区的零宽空格哨兵前缀。
 *
 * 设计原因：Android 软键盘在空 `TextField` 按下退格键时往往不派发硬件 `KEYCODE_DEL`，
 * 预置单个零宽空格后，用户按退格会将缓冲区删空，从而可靠转化为 `0x7F` 发送给远端 PTY。
 */
const val TERMINAL_IME_SENTINEL: String = "\u200B"

/** 终端网格合法行列尺寸值对象。 */
data class TerminalGridDimensions(
    val rows: Int,
    val cols: Int,
)

/** 终端网格单个单元格坐标（0-based）。 */
data class TerminalCellCoord(
    val row: Int,
    val col: Int,
) : Comparable<TerminalCellCoord> {
    /** 按先行后列的阅读顺序比较两个网格坐标。 */
    override fun compareTo(other: TerminalCellCoord): Int {
        val rowCmp = row.compareTo(other.row)
        return if (rowCmp != 0) rowCmp else col.compareTo(other.col)
    }
}

/** 供纯算法提取选区文本使用的轻量单元格投影，支持完整 UTF-16 字簇（含 Emoji 代理对与 Nerd Font 图标）。 */
data class TerminalSelectableCell(
    val text: String,
    val wideSpacer: Boolean = false,
)

/**
 * 终端二维起止文本选区模型：支持任意方向拖拽归一化、命中检测与东亚宽字符无重影文本提取。
 */
data class TerminalSelectionRange(
    val start: TerminalCellCoord,
    val end: TerminalCellCoord,
) {
    /** 判断选区是否跨越了至少一个网格位置，过滤单点轻触免误触发复制。 */
    val isNonEmpty: Boolean
        get() = start != end

    /** 返回按阅读先后顺序排列的 `(first, second)` 起止坐标。 */
    fun normalized(): Pair<TerminalCellCoord, TerminalCellCoord> =
        if (start <= end) start to end else end to start

    /** 判断指定 `(row, col)` 单元格是否处于当前选区高亮范围内。 */
    fun contains(row: Int, col: Int): Boolean {
        val (first, second) = normalized()
        if (row < first.row || row > second.row) return false
        if (first.row == second.row) return col in first.col..second.col
        return when (row) {
            first.row -> col >= first.col
            second.row -> col <= second.col
            else -> true
        }
    }

    /**
     * 从可见网格行提取选区纯文本：自动跳过东亚双宽字符的右侧占位格并裁掉每行末尾填充空格。
     */
    fun extractText(
        totalRows: Int,
        rowProvider: (row: Int) -> List<TerminalSelectableCell>,
    ): String {
        if (totalRows <= 0) return ""
        val (first, second) = normalized()
        val maxRow = second.row.coerceAtMost(totalRows - 1)
        if (first.row > maxRow) return ""
        val lines = ArrayList<String>(maxRow - first.row + 1)
        for (r in first.row..maxRow) {
            val cells = rowProvider(r)
            if (cells.isEmpty()) continue
            val fromCol = if (r == first.row) first.col.coerceAtLeast(0) else 0
            val toCol = if (r == second.row) {
                second.col.coerceAtMost(cells.lastIndex)
            } else {
                cells.lastIndex
            }
            if (fromCol > toCol || fromCol >= cells.size) {
                lines.add("")
                continue
            }
            val sb = StringBuilder(toCol - fromCol + 1)
            for (c in fromCol..toCol) {
                val cell = cells[c]
                if (!cell.wideSpacer) {
                    val raw = cell.text
                    if (raw.isEmpty() || (raw.length == 1 && raw[0] < ' ')) {
                        sb.append(' ')
                    } else {
                        sb.append(raw)
                    }
                }
            }
            lines.add(sb.toString().trimEnd(' '))
        }
        return lines.joinToString("\n")
    }
}

/** 底部极客快捷栏按键语义枚举（对齐 `design-mobile.md` §5.1 全量符号表）。 */
enum class TerminalShortcutKey(
    val label: String,
    val contentDescription: String,
) {
    ESC("Esc", "发送 Escape 键"),
    TAB("Tab", "发送 Tab 补全键"),
    CTRL("Ctrl", "粘滞 Ctrl 修饰键（单击单次，双击常驻）"),
    CTRL_C("Ctrl+C", "发送中断信号 SIGINT"),
    CTRL_D("Ctrl+D", "发送流结束符 EOF"),
    CTRL_L("Ctrl+L", "清屏重绘"),
    ARROW_UP("↑", "上一条历史命令"),
    ARROW_DOWN("↓", "下一条历史命令"),
    ARROW_LEFT("←", "光标左移"),
    ARROW_RIGHT("→", "光标右移"),
    SLASH("/", "输入斜杠 /"),
    DASH("-", "输入连字符 -"),
    PIPE("|", "输入管道符 |"),
    TILDE("~", "输入波浪号 ~"),
    UNDERSCORE("_", "输入下划线 _"),
    ASTERISK("*", "输入通配星号 *"),
    AMPERSAND("&", "输入后台与符号 &"),
    GREATER_THAN(">", "输入重定向符 >"),
}

/** 终端 `Ctrl` 修饰键三态粘滞模型（对齐 `design-mobile.md` §4.4 / §5.1）。 */
enum class TerminalCtrlLatchState {
    IDLE,
    LATCHED,
    LOCKED,
    ;

    /** 当前是否处于激活态（`LATCHED` 或 `LOCKED`）。 */
    val isActive: Boolean
        get() = this != IDLE

    /** 完成一次组合键输入后的下一状态：单次粘滞自动归位 `IDLE`，常驻锁定保持 `LOCKED`。 */
    fun afterComboConsumed(): TerminalCtrlLatchState =
        if (this == LATCHED) IDLE else this
}

/**
 * 计算用户点击快捷栏 `Ctrl` 键后的三态转移：`300ms` 内双击升级为 `LOCKED`，再次单击解除回 `IDLE`。
 */
fun nextTerminalCtrlLatchState(
    current: TerminalCtrlLatchState,
    elapsedSinceLastTapMs: Long,
    doubleTapWindowMs: Long = 300L,
): TerminalCtrlLatchState = when (current) {
    TerminalCtrlLatchState.IDLE -> TerminalCtrlLatchState.LATCHED
    TerminalCtrlLatchState.LATCHED ->
        if (elapsedSinceLastTapMs in 0L..doubleTapWindowMs) {
            TerminalCtrlLatchState.LOCKED
        } else {
            TerminalCtrlLatchState.IDLE
        }
    TerminalCtrlLatchState.LOCKED -> TerminalCtrlLatchState.IDLE
}

/** 软键盘 / 语音输入法缓冲区提交解析结果。 */
data class ImeCommitResult(
    val bytesToSend: ByteArray,
    val nextBufferText: String,
    val consumeCtrlArmed: Boolean,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ImeCommitResult) return false
        return bytesToSend.contentEquals(other.bytesToSend) &&
            nextBufferText == other.nextBufferText &&
            consumeCtrlArmed == other.consumeCtrlArmed
    }

    override fun hashCode(): Int {
        var result = bytesToSend.contentHashCode()
        result = 31 * result + nextBufferText.hashCode()
        result = 31 * result + consumeCtrlArmed.hashCode()
        return result
    }
}

/**
 * 钳制并量化终端字号至 `[10sp, 20sp]` 区间（保留 0.5sp 步进精度以抑制双指微抖重排）。
 */
fun clampTerminalFontSizeSp(rawSp: Float): Float {
    if (!rawSp.isFinite()) return DEFAULT_TERMINAL_FONT_SP
    val clamped = rawSp.coerceIn(MIN_TERMINAL_FONT_SP, MAX_TERMINAL_FONT_SP)
    return (clamped * 2f).roundToInt() / 2f
}

/**
 * 根据画布像素宽高与等宽单字符宽高计算合法 `(rows, cols)`，对齐桌面端与协议层尺寸边界。
 *
 * 当画布尚未完成首帧测量或传入非正数尺寸时安全回退为标准 `24 × 80`。
 */
fun computeTerminalGridDimensions(
    canvasWidthPx: Float,
    canvasHeightPx: Float,
    cellWidthPx: Float,
    cellHeightPx: Float,
    horizontalPaddingPx: Float = 0f,
    verticalPaddingPx: Float = 0f,
): TerminalGridDimensions {
    if (!canvasWidthPx.isFinite() ||
        !canvasHeightPx.isFinite() ||
        !cellWidthPx.isFinite() ||
        !cellHeightPx.isFinite() ||
        canvasWidthPx <= 0f ||
        canvasHeightPx <= 0f ||
        cellWidthPx <= 1f ||
        cellHeightPx <= 1f
    ) {
        return TerminalGridDimensions(rows = 24, cols = 80)
    }
    val padX = horizontalPaddingPx.coerceAtLeast(0f)
    val padY = verticalPaddingPx.coerceAtLeast(0f)
    val usableWidth = (canvasWidthPx - padX).coerceAtLeast(cellWidthPx * MIN_TERMINAL_COLS)
    val usableHeight = (canvasHeightPx - padY).coerceAtLeast(cellHeightPx * MIN_TERMINAL_ROWS)
    val cols = floor(usableWidth / cellWidthPx).toInt()
        .coerceIn(MIN_TERMINAL_COLS, MAX_TERMINAL_COLS)
    val rows = floor(usableHeight / cellHeightPx).toInt()
        .coerceIn(MIN_TERMINAL_ROWS, MAX_TERMINAL_ROWS)
    return TerminalGridDimensions(rows = rows, cols = cols)
}

/**
 * 将画布内触控点像素坐标映射为钳制后的网格 `(row, col)` 坐标，供长按拖拽选区使用。
 */
fun mapPointToTerminalCell(
    xPx: Float,
    yPx: Float,
    padXPx: Float,
    padYPx: Float,
    cellWidthPx: Float,
    cellHeightPx: Float,
    rows: Int,
    cols: Int,
): TerminalCellCoord {
    val safeRows = rows.coerceAtLeast(1)
    val safeCols = cols.coerceAtLeast(1)
    if (cellWidthPx <= 0f || cellHeightPx <= 0f || !xPx.isFinite() || !yPx.isFinite()) {
        return TerminalCellCoord(0, 0)
    }
    val relX = (xPx - padXPx).coerceAtLeast(0f)
    val relY = (yPx - padYPx).coerceAtLeast(0f)
    val col = floor(relX / cellWidthPx).toInt().coerceIn(0, safeCols - 1)
    val row = floor(relY / cellHeightPx).toInt().coerceIn(0, safeRows - 1)
    return TerminalCellCoord(row = row, col = col)
}

/**
 * 将底部极客快捷栏按键编码为标准 VT/xterm 字节序列；粘滞修饰键 `CTRL` 本身不直接发字节（返回 `null`）。
 */
fun encodeShortcutKey(
    key: TerminalShortcutKey,
    shiftPressed: Boolean = false,
    appCursorMode: Boolean = false,
): ByteArray? = when (key) {
    TerminalShortcutKey.ESC -> byteArrayOf(0x1B)
    TerminalShortcutKey.TAB -> if (shiftPressed) "\u001B[Z".encodeToByteArray() else byteArrayOf(0x09)
    TerminalShortcutKey.CTRL -> null
    TerminalShortcutKey.CTRL_C -> byteArrayOf(0x03)
    TerminalShortcutKey.CTRL_D -> byteArrayOf(0x04)
    TerminalShortcutKey.CTRL_L -> byteArrayOf(0x0C)
    TerminalShortcutKey.ARROW_UP -> (if (appCursorMode) "\u001BOA" else "\u001B[A").encodeToByteArray()
    TerminalShortcutKey.ARROW_DOWN -> (if (appCursorMode) "\u001BOB" else "\u001B[B").encodeToByteArray()
    TerminalShortcutKey.ARROW_RIGHT -> (if (appCursorMode) "\u001BOC" else "\u001B[C").encodeToByteArray()
    TerminalShortcutKey.ARROW_LEFT -> (if (appCursorMode) "\u001BOD" else "\u001B[D").encodeToByteArray()
    TerminalShortcutKey.SLASH -> "/".encodeToByteArray()
    TerminalShortcutKey.DASH -> "-".encodeToByteArray()
    TerminalShortcutKey.PIPE -> "|".encodeToByteArray()
    TerminalShortcutKey.TILDE -> "~".encodeToByteArray()
    TerminalShortcutKey.UNDERSCORE -> "_".encodeToByteArray()
    TerminalShortcutKey.ASTERISK -> "*".encodeToByteArray()
    TerminalShortcutKey.AMPERSAND -> "&".encodeToByteArray()
    TerminalShortcutKey.GREATER_THAN -> ">".encodeToByteArray()
}

/**
 * 将 `Ctrl + 字符` 组合编码为 ASCII C0 控制字节（如 `Ctrl+A -> 0x01`、`Ctrl+C -> 0x03`、`Ctrl+Z -> 0x1A`）。
 */
fun encodeCtrlCharacter(ch: Char): ByteArray? {
    val lower = ch.lowercaseChar()
    if (lower in 'a'..'z') {
        return byteArrayOf((lower.code - 'a'.code + 1).toByte())
    }
    return when (ch) {
        ' ', '@', '2' -> byteArrayOf(0x00)
        '[', '3' -> byteArrayOf(0x1B)
        '\\', '4' -> byteArrayOf(0x1C)
        ']', '5' -> byteArrayOf(0x1D)
        '^', '6' -> byteArrayOf(0x1E)
        '_', '/', '7' -> byteArrayOf(0x1F)
        '?', '8' -> byteArrayOf(0x7F)
        else -> null
    }
}

/**
 * 将物理外接键盘或软键盘非文本功能键编码为 VT/xterm 终端输入字节流。
 */
fun encodeTerminalSpecialKey(
    keyName: String,
    ctrl: Boolean = false,
    alt: Boolean = false,
    shift: Boolean = false,
    unicodeChar: Char? = null,
    appCursorMode: Boolean = false,
): ByteArray? {
    if (ctrl && !alt && unicodeChar != null) {
        encodeCtrlCharacter(unicodeChar)?.let { return it }
    }
    val baseBytes: ByteArray? = when (keyName.lowercase()) {
        "enter", "numpad_enter", "return" -> byteArrayOf(0x0D)
        "backspace", "del_back" -> byteArrayOf(0x7F)
        "tab" -> if (shift) "\u001B[Z".encodeToByteArray() else byteArrayOf(0x09)
        "escape", "esc" -> byteArrayOf(0x1B)
        "dpad_up", "up", "arrow_up" -> (if (appCursorMode) "\u001BOA" else "\u001B[A").encodeToByteArray()
        "dpad_down", "down", "arrow_down" -> (if (appCursorMode) "\u001BOB" else "\u001B[B").encodeToByteArray()
        "dpad_right", "right", "arrow_right" -> (if (appCursorMode) "\u001BOC" else "\u001B[C").encodeToByteArray()
        "dpad_left", "left", "arrow_left" -> (if (appCursorMode) "\u001BOD" else "\u001B[D").encodeToByteArray()
        "move_home", "home" -> "\u001B[H".encodeToByteArray()
        "move_end", "end" -> "\u001B[F".encodeToByteArray()
        "forward_del", "delete" -> "\u001B[3~".encodeToByteArray()
        "insert" -> "\u001B[2~".encodeToByteArray()
        "page_up", "pageup" -> "\u001B[5~".encodeToByteArray()
        "page_down", "pagedown" -> "\u001B[6~".encodeToByteArray()
        "f1" -> "\u001BOP".encodeToByteArray()
        "f2" -> "\u001BOQ".encodeToByteArray()
        "f3" -> "\u001BOR".encodeToByteArray()
        "f4" -> "\u001BOS".encodeToByteArray()
        "f5" -> "\u001B[15~".encodeToByteArray()
        "f6" -> "\u001B[17~".encodeToByteArray()
        "f7" -> "\u001B[18~".encodeToByteArray()
        "f8" -> "\u001B[19~".encodeToByteArray()
        "f9" -> "\u001B[20~".encodeToByteArray()
        "f10" -> "\u001B[21~".encodeToByteArray()
        "f11" -> "\u001B[23~".encodeToByteArray()
        "f12" -> "\u001B[24~".encodeToByteArray()
        else -> unicodeChar?.takeIf { it.code >= 32 }?.toString()?.encodeToByteArray()
    }
    if (baseBytes == null) return null
    return if (alt && baseBytes.isNotEmpty() && baseBytes[0] != 0x1B.toByte()) {
        byteArrayOf(0x1B) + baseBytes
    } else {
        baseBytes
    }
}

/**
 * 解析输入法代理缓冲区变更，完美兼容中文拼音选词、手机语音整句输入与空行退格。
 *
 * 约束：当 `hasActiveComposition == true`（拼音候选词尚未确认上屏）时绝不提前发送半截字母，
 * 待候选词落定后提取全部新增 UTF-8 文本（将 `\n` 规范化为终端回车 `\r`）并重置为哨兵态。
 */
fun decodeImeBufferCommit(
    currentText: String,
    hasActiveComposition: Boolean,
    ctrlArmed: Boolean,
): ImeCommitResult {
    if (hasActiveComposition) {
        return ImeCommitResult(
            bytesToSend = ByteArray(0),
            nextBufferText = currentText,
            consumeCtrlArmed = false,
        )
    }
    if (currentText.isEmpty()) {
        return ImeCommitResult(
            bytesToSend = byteArrayOf(0x7F),
            nextBufferText = TERMINAL_IME_SENTINEL,
            consumeCtrlArmed = false,
        )
    }
    if (currentText == TERMINAL_IME_SENTINEL) {
        return ImeCommitResult(
            bytesToSend = ByteArray(0),
            nextBufferText = TERMINAL_IME_SENTINEL,
            consumeCtrlArmed = false,
        )
    }
    val payload = if (currentText.startsWith(TERMINAL_IME_SENTINEL)) {
        currentText.removePrefix(TERMINAL_IME_SENTINEL)
    } else {
        currentText.replace(TERMINAL_IME_SENTINEL, "")
    }
    if (payload.isEmpty()) {
        return ImeCommitResult(
            bytesToSend = ByteArray(0),
            nextBufferText = TERMINAL_IME_SENTINEL,
            consumeCtrlArmed = false,
        )
    }
    if (ctrlArmed && payload.length == 1) {
        val ctrlBytes = encodeCtrlCharacter(payload[0])
        if (ctrlBytes != null) {
            return ImeCommitResult(
                bytesToSend = ctrlBytes,
                nextBufferText = TERMINAL_IME_SENTINEL,
                consumeCtrlArmed = true,
            )
        }
    }
    val normalized = payload.replace("\r\n", "\r").replace('\n', '\r')
    return ImeCommitResult(
        bytesToSend = normalized.encodeToByteArray(),
        nextBufferText = TERMINAL_IME_SENTINEL,
        consumeCtrlArmed = ctrlArmed,
    )
}
