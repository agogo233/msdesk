// @author kongweiguang
package com.nndesk.mobile.ui.tools

/** 内置紧凑极客终端全键盘按键类型枚举（1:1 对应 `terminal_keyboard_page1.json`）。 */
enum class GeekKeyKind {
    CHAR,
    SPECIAL,
    MOD_SHIFT,
    MOD_CTRL,
    MOD_ALT,
}

/**
 * 内置紧凑极客终端全键盘单键定义模型。
 *
 * 每行键宽权重之和严格等于 `10.0f`，确保 6 行键帽在任意屏幕宽度下等比例严丝合缝对齐。
 */
data class TerminalGeekKeySpec(
    val id: String,
    val primaryLabel: String,
    val shiftLabel: String? = null,
    val kind: GeekKeyKind = GeekKeyKind.CHAR,
    val widthWeight: Float = 1.0f,
    val specialKeyName: String? = null,
    val repeatable: Boolean = false,
) {
    /** 根据当前 `Shift` 是否激活返回键帽展示文案（字母键随 Shift 直观切换大小写）。 */
    fun resolveDisplayLabel(shiftActive: Boolean): String {
        if (kind != GeekKeyKind.CHAR) return primaryLabel
        if (shiftActive && shiftLabel != null) return shiftLabel
        if (primaryLabel.length == 1 && primaryLabel[0] in 'A'..'Z') {
            return if (shiftActive) primaryLabel else primaryLabel.lowercase()
        }
        return primaryLabel
    }
}

/**
 * 6 行 × 10 单位宽紧凑极客终端全键盘布局定义。
 */
val TERMINAL_GEEK_KEYBOARD_ROWS: List<List<TerminalGeekKeySpec>> = listOf(
    // 第 1 行：Esc ` - = \ ; ' , . /
    listOf(
        TerminalGeekKeySpec("esc", "Esc", kind = GeekKeyKind.SPECIAL, specialKeyName = "escape"),
        TerminalGeekKeySpec("grave", "`", shiftLabel = "~"),
        TerminalGeekKeySpec("minus", "-", shiftLabel = "_"),
        TerminalGeekKeySpec("equals", "=", shiftLabel = "+"),
        TerminalGeekKeySpec("backslash", "\\", shiftLabel = "|"),
        TerminalGeekKeySpec("semicolon", ";", shiftLabel = ":"),
        TerminalGeekKeySpec("quote", "'", shiftLabel = "\""),
        TerminalGeekKeySpec("comma", ",", shiftLabel = "<"),
        TerminalGeekKeySpec("period", ".", shiftLabel = ">"),
        TerminalGeekKeySpec("slash", "/", shiftLabel = "?"),
    ),
    // 第 2 行：1..0 含 Shift 符号 !..)
    listOf(
        TerminalGeekKeySpec("1", "1", shiftLabel = "!"),
        TerminalGeekKeySpec("2", "2", shiftLabel = "@"),
        TerminalGeekKeySpec("3", "3", shiftLabel = "#"),
        TerminalGeekKeySpec("4", "4", shiftLabel = "$"),
        TerminalGeekKeySpec("5", "5", shiftLabel = "%"),
        TerminalGeekKeySpec("6", "6", shiftLabel = "^"),
        TerminalGeekKeySpec("7", "7", shiftLabel = "&"),
        TerminalGeekKeySpec("8", "8", shiftLabel = "*"),
        TerminalGeekKeySpec("9", "9", shiftLabel = "("),
        TerminalGeekKeySpec("0", "0", shiftLabel = ")"),
    ),
    // 第 3 行：Q W E R T Y U I O P
    listOf("Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P").map { ch ->
        TerminalGeekKeySpec(ch.lowercase(), ch, shiftLabel = ch)
    },
    // 第 4 行：A S D F G H J K L [
    listOf("A", "S", "D", "F", "G", "H", "J", "K", "L").map { ch ->
        TerminalGeekKeySpec(ch.lowercase(), ch, shiftLabel = ch)
    } + TerminalGeekKeySpec("lbracket", "[", shiftLabel = "{"),
    // 第 5 行：Shift Z X C V B N M ⌫ ]
    listOf(TerminalGeekKeySpec("shift", "Shift", kind = GeekKeyKind.MOD_SHIFT)) +
        listOf("Z", "X", "C", "V", "B", "N", "M").map { ch ->
            TerminalGeekKeySpec(ch.lowercase(), ch, shiftLabel = ch)
        } +
        listOf(
            TerminalGeekKeySpec("backspace", "⌫", kind = GeekKeyKind.SPECIAL, specialKeyName = "backspace", repeatable = true),
            TerminalGeekKeySpec("rbracket", "]", shiftLabel = "}"),
        ),
    // 第 6 行：Ctrl Alt Tab Space(2x) Enter ← ↑ ↓ →
    listOf(
        TerminalGeekKeySpec("ctrl", "Ctrl", kind = GeekKeyKind.MOD_CTRL),
        TerminalGeekKeySpec("alt", "Alt", kind = GeekKeyKind.MOD_ALT),
        TerminalGeekKeySpec("tab", "Tab", kind = GeekKeyKind.SPECIAL, specialKeyName = "tab"),
        TerminalGeekKeySpec("space", "Space", kind = GeekKeyKind.CHAR, widthWeight = 2.0f),
        TerminalGeekKeySpec("enter", "Enter", kind = GeekKeyKind.SPECIAL, specialKeyName = "enter"),
        TerminalGeekKeySpec("left", "←", kind = GeekKeyKind.SPECIAL, specialKeyName = "dpad_left", repeatable = true),
        TerminalGeekKeySpec("up", "↑", kind = GeekKeyKind.SPECIAL, specialKeyName = "dpad_up", repeatable = true),
        TerminalGeekKeySpec("down", "↓", kind = GeekKeyKind.SPECIAL, specialKeyName = "dpad_down", repeatable = true),
        TerminalGeekKeySpec("right", "→", kind = GeekKeyKind.SPECIAL, specialKeyName = "dpad_right", repeatable = true),
    ),
)

/**
 * 将内置极客键盘的非修饰键点击编码为精确 VT/ASCII 字节序列（修饰键自身返回 `null`）。
 */
fun encodeGeekKeyPress(
    spec: TerminalGeekKeySpec,
    shiftActive: Boolean = false,
    ctrlActive: Boolean = false,
    altActive: Boolean = false,
    appCursorMode: Boolean = false,
): ByteArray? = when (spec.kind) {
    GeekKeyKind.MOD_SHIFT, GeekKeyKind.MOD_CTRL, GeekKeyKind.MOD_ALT -> null
    GeekKeyKind.SPECIAL -> encodeTerminalSpecialKey(
        keyName = spec.specialKeyName.orEmpty(),
        ctrl = ctrlActive,
        alt = altActive,
        shift = shiftActive,
        appCursorMode = appCursorMode,
    )
    GeekKeyKind.CHAR -> {
        val ch: Char = when {
            spec.id == "space" -> ' '
            spec.primaryLabel.length == 1 && spec.primaryLabel[0] in 'A'..'Z' ->
                if (shiftActive) spec.primaryLabel[0] else spec.primaryLabel[0].lowercaseChar()
            shiftActive && !spec.shiftLabel.isNullOrEmpty() -> spec.shiftLabel[0]
            else -> spec.primaryLabel[0]
        }
        encodeTerminalSpecialKey(
            keyName = "",
            ctrl = ctrlActive,
            alt = altActive,
            shift = shiftActive,
            unicodeChar = ch,
            appCursorMode = appCursorMode,
        )
    }
}
