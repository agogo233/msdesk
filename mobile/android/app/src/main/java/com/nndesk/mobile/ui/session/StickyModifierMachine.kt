// @author kongweiguang
package com.nndesk.mobile.ui.session

/**
 * 电脑扩展栏修饰键的三态粘滞状态（严格对齐 `design-mobile.md` §4.4）：
 * - [Idle]：未激活常态；
 * - [Latched]：单击单次粘滞（触发下一个普通键或鼠标组合点击后自动释放回 [Idle]）；
 * - [Locked]：`DOUBLE_TAP_LOCK_WINDOW_MS` 内双击常驻锁定（支持连续多次组合，再次单击释放回 [Idle]）。
 */
enum class StickyModifierState {
    Idle,
    Latched,
    Locked,
}

/**
 * 四大标准电脑修饰键定义：其位掩码与 USB HID Usage Page `0x07` 键码同桌面端 `protocol/src/input.rs`
 * （`SHIFT=1<<0`, `CTRL=1<<1`, `ALT=1<<2`, `META=1<<3`）及 `hid.rs`（`0xE0..0xE3`）逐位严格对齐。
 */
enum class SessionModifierKey(
    val hidUsage: Int,
    val flagBit: Int,
    val winLabel: String,
    val macLabel: String,
) {
    Ctrl(hidUsage = 0xE0, flagBit = 1 shl 1, winLabel = "Ctrl", macLabel = "Ctrl"),
    Alt(hidUsage = 0xE2, flagBit = 1 shl 2, winLabel = "Alt", macLabel = "Opt"),
    Win(hidUsage = 0xE3, flagBit = 1 shl 3, winLabel = "Win", macLabel = "Cmd"),
    Shift(hidUsage = 0xE1, flagBit = 1 shl 0, winLabel = "Shift", macLabel = "Shift");

    /**
     * 根据远端主机系统返回符合直觉的键帽文案（连接 macOS 时 `Win` 展示为 `Cmd`）。
     */
    fun displayLabel(isRemoteMacOs: Boolean): String = if (isRemoteMacOs) macLabel else winLabel
}

/**
 * 粘滞键与软/硬键盘调度器输出的确定性线缆指令序列，保证按下与释放严格成对且零幽灵卡键。
 */
sealed interface KeyboardWireCommand {
    data class HidKey(
        val hidUsage: Int,
        val pressed: Boolean,
        val modifiersMask: Int,
    ) : KeyboardWireCommand

    data class UnicodeText(val text: String) : KeyboardWireCommand

    data object ReleaseAllModifiers : KeyboardWireCommand
}

/**
 * 电脑组合键三态粘滞状态机（`StickyModifierMachine`）：
 * 1. 单击修饰键：`Idle -> Latched`，立即向远端下发修饰键 `Pressed`；
 * 2. 在 `DOUBLE_TAP_LOCK_WINDOW_MS`（`300ms`）内再次点击同一修饰键：`Latched -> Locked`（保持远端按下态，不重复发包）；
 * 3. 超过双击窗口后再次点击 `Latched` 键，或单击 `Locked` 键：立即下发 `Released` 并归位 `Idle`；
 * 4. 敲击任意普通键、输入法提交 ASCII 字符、或完成一次鼠标点击（如 `Ctrl + 左键` 多选文件）：
 *    所有处于 `Latched` 的修饰键在本次动作完成后自动下发 `Released` 归位 `Idle`，而 `Locked` 修饰键继续保持；
 * 5. 失焦、退后台、弹出控制中心/工具抽屉、切换观看模式或断线重连时，调用 [forceReleaseAll] 清零状态并下发 `ReleaseAllModifiers`。
 */
class StickyModifierMachine(
    private val doubleTapLockWindowMs: Long = DOUBLE_TAP_LOCK_WINDOW_MS,
) {
    private val states = LinkedHashMap<SessionModifierKey, StickyModifierState>().apply {
        SessionModifierKey.entries.forEach { put(it, StickyModifierState.Idle) }
    }
    private val latchedAtMs = HashMap<SessionModifierKey, Long>()

    /**
     * 返回当前全部四个修饰键的不可变状态快照，供 Compose 扩展栏实时高亮渲染。
     */
    fun snapshot(): Map<SessionModifierKey, StickyModifierState> = LinkedHashMap(states)

    /**
     * 查询单个修饰键当前的粘滞状态。
     */
    fun stateOf(key: SessionModifierKey): StickyModifierState =
        states[key] ?: StickyModifierState.Idle

    /**
     * 计算当前所有处于 [StickyModifierState.Latched] 或 [StickyModifierState.Locked] 的协议修饰键位掩码。
     */
    fun activeModifierMask(): Int {
        var mask = 0
        for ((key, st) in states) {
            if (st != StickyModifierState.Idle) {
                mask = mask or key.flagBit
            }
        }
        return mask
    }

    /**
     * 当前是否存在任一已激活（单次粘滞或常驻锁定）的修饰键。
     */
    fun hasActiveModifiers(): Boolean = activeModifierMask() != 0

    /**
     * 处理用户点击扩展栏修饰键胶囊（`Ctrl / Alt / Win / Shift`）。
     */
    fun onModifierTap(key: SessionModifierKey, nowMs: Long): List<KeyboardWireCommand> {
        return when (stateOf(key)) {
            StickyModifierState.Idle -> {
                states[key] = StickyModifierState.Latched
                latchedAtMs[key] = nowMs
                listOf(
                    KeyboardWireCommand.HidKey(
                        hidUsage = key.hidUsage,
                        pressed = true,
                        modifiersMask = activeModifierMask(),
                    ),
                )
            }
            StickyModifierState.Latched -> {
                val firstTap = latchedAtMs[key] ?: 0L
                if (nowMs >= firstTap && (nowMs - firstTap) <= doubleTapLockWindowMs) {
                    states[key] = StickyModifierState.Locked
                    emptyList()
                } else {
                    states[key] = StickyModifierState.Idle
                    latchedAtMs.remove(key)
                    listOf(
                        KeyboardWireCommand.HidKey(
                            hidUsage = key.hidUsage,
                            pressed = false,
                            modifiersMask = activeModifierMask(),
                        ),
                    )
                }
            }
            StickyModifierState.Locked -> {
                states[key] = StickyModifierState.Idle
                latchedAtMs.remove(key)
                listOf(
                    KeyboardWireCommand.HidKey(
                        hidUsage = key.hidUsage,
                        pressed = false,
                        modifiersMask = activeModifierMask(),
                    ),
                )
            }
        }
    }

    /**
     * 触发单个普通 HID 按键（如 `Esc`、`Tab`、方向键、`F1-F12` 或软键盘单 ASCII 字符）：
     * 携带当前粘滞修饰键掩码成对发送 `Pressed + Released`，随后自动释放全部 `Latched` 单次粘滞键。
     */
    fun onOrdinaryKeyTap(
        hidUsage: Int,
        implicitShift: Boolean = false,
    ): List<KeyboardWireCommand> {
        val out = mutableListOf<KeyboardWireCommand>()
        val shiftAlreadyHeld = stateOf(SessionModifierKey.Shift) != StickyModifierState.Idle
        val needTempShift = implicitShift && !shiftAlreadyHeld

        var effectiveMask = activeModifierMask()
        if (needTempShift) {
            effectiveMask = effectiveMask or SessionModifierKey.Shift.flagBit
            out += KeyboardWireCommand.HidKey(
                hidUsage = SessionModifierKey.Shift.hidUsage,
                pressed = true,
                modifiersMask = effectiveMask,
            )
        }

        out += KeyboardWireCommand.HidKey(
            hidUsage = hidUsage,
            pressed = true,
            modifiersMask = effectiveMask,
        )
        out += KeyboardWireCommand.HidKey(
            hidUsage = hidUsage,
            pressed = false,
            modifiersMask = effectiveMask,
        )

        if (needTempShift) {
            effectiveMask = effectiveMask and SessionModifierKey.Shift.flagBit.inv()
            out += KeyboardWireCommand.HidKey(
                hidUsage = SessionModifierKey.Shift.hidUsage,
                pressed = false,
                modifiersMask = effectiveMask,
            )
        }

        out += releaseLatchedModifiersInternal()
        return out
    }

    /**
     * 触发一键快捷组合胶囊（如 `Ctrl+C`、`Ctrl+V`、`Ctrl+Z`、`Alt+Tab`）：
     * 对尚未处于激活态的修饰键临时补发按下与释放，并对已处于 `Latched` 态的单次粘滞键一并归位，确保零卡键。
     */
    fun onChordTap(
        chordModifiers: List<SessionModifierKey>,
        hidUsage: Int,
    ): List<KeyboardWireCommand> {
        val out = mutableListOf<KeyboardWireCommand>()
        val tempPressed = mutableListOf<SessionModifierKey>()
        var runningMask = activeModifierMask()

        for (mod in chordModifiers) {
            if (stateOf(mod) == StickyModifierState.Idle) {
                tempPressed += mod
                runningMask = runningMask or mod.flagBit
                out += KeyboardWireCommand.HidKey(
                    hidUsage = mod.hidUsage,
                    pressed = true,
                    modifiersMask = runningMask,
                )
            }
        }

        out += KeyboardWireCommand.HidKey(
            hidUsage = hidUsage,
            pressed = true,
            modifiersMask = runningMask,
        )
        out += KeyboardWireCommand.HidKey(
            hidUsage = hidUsage,
            pressed = false,
            modifiersMask = runningMask,
        )

        for (mod in tempPressed.asReversed()) {
            runningMask = runningMask and mod.flagBit.inv()
            out += KeyboardWireCommand.HidKey(
                hidUsage = mod.hidUsage,
                pressed = false,
                modifiersMask = runningMask,
            )
        }

        out += releaseLatchedModifiersInternal()
        return out
    }

    /**
     * 处理来自系统软键盘（IME）提交的字符串：
     * - 单个可映射 ASCII 字符：优先转为标准 USB HID 键码（使 `Ctrl` 粘滞后在手机软键盘敲 `f` 能精准触发远端 `Ctrl+F` 快捷键）；
     * - 中文整句、Emoji 或多字符词组：先释放单次粘滞修饰键，再走可靠 `UnicodeText` 文本通道原样上屏。
     */
    fun onSoftInputText(committed: String): List<KeyboardWireCommand> {
        if (committed.isEmpty()) return emptyList()
        if (committed.length == 1) {
            val ch = committed[0]
            val asciiSpec = HidKeyCatalog.resolveAsciiChar(ch)
            if (asciiSpec != null) {
                // 若当前已激活 Ctrl/Alt/Win 组合，忽略大写隐式 Shift 以免把 Ctrl+c 误发成 Ctrl+Shift+C（除非确为大写输入且无其他修饰键）
                val nonShiftHeld = (activeModifierMask() and SessionModifierKey.Shift.flagBit.inv()) != 0
                val useImplicitShift = asciiSpec.needsShift && (!nonShiftHeld || !ch.isLetter())
                return onOrdinaryKeyTap(
                    hidUsage = asciiSpec.hidUsage,
                    implicitShift = useImplicitShift,
                )
            }
        }
        val out = mutableListOf<KeyboardWireCommand>()
        out += releaseLatchedModifiersInternal()
        out += KeyboardWireCommand.UnicodeText(committed)
        return out
    }

    /**
     * 当用户在远端桌面上完成一次鼠标左/右键点击后调用：
     * 自动释放所有处于单次粘滞（`Latched`）状态的修饰键，使 `Ctrl + 单击多选`、`Shift + 单击连选` 自然顺手。
     */
    fun onPointerClickCompleted(): List<KeyboardWireCommand> = releaseLatchedModifiersInternal()

    /**
     * 强制防卡键重置：无条件清空全部四个修饰键的粘滞/常驻状态，并输出底层 `ReleaseAllModifiers` 兜底指令。
     */
    fun forceReleaseAll(): List<KeyboardWireCommand> {
        for (key in SessionModifierKey.entries) {
            states[key] = StickyModifierState.Idle
        }
        latchedAtMs.clear()
        return listOf(KeyboardWireCommand.ReleaseAllModifiers)
    }

    private fun releaseLatchedModifiersInternal(): List<KeyboardWireCommand> {
        val toRelease = SessionModifierKey.entries.filter { states[it] == StickyModifierState.Latched }
        if (toRelease.isEmpty()) return emptyList()
        val out = mutableListOf<KeyboardWireCommand>()
        for (mod in toRelease.asReversed()) {
            states[mod] = StickyModifierState.Idle
            latchedAtMs.remove(mod)
            out += KeyboardWireCommand.HidKey(
                hidUsage = mod.hidUsage,
                pressed = false,
                modifiersMask = activeModifierMask(),
            )
        }
        return out
    }

    companion object {
        const val DOUBLE_TAP_LOCK_WINDOW_MS: Long = 300L
    }
}

/**
 * USB HID Usage Page `0x07` 键码常量表、ASCII 字符转换与 Android 物理 `KeyEvent` 键码映射枢纽。
 * 完全纯整型定义，不耦合 Android UI 运行时，可在 JVM 单测中全覆盖核验。
 */
object HidKeyCatalog {
    const val ESCAPE: Int = 0x29
    const val TAB: Int = 0x2B
    const val ENTER: Int = 0x28
    const val BACKSPACE: Int = 0x2A
    const val DELETE: Int = 0x4C
    const val INSERT: Int = 0x49
    const val HOME: Int = 0x4A
    const val END: Int = 0x4D
    const val PAGE_UP: Int = 0x4B
    const val PAGE_DOWN: Int = 0x4E
    const val SPACE: Int = 0x2C

    const val ARROW_RIGHT: Int = 0x4F
    const val ARROW_LEFT: Int = 0x50
    const val ARROW_DOWN: Int = 0x51
    const val ARROW_UP: Int = 0x52

    const val KEY_A: Int = 0x04
    const val KEY_C: Int = 0x06
    const val KEY_V: Int = 0x19
    const val KEY_X: Int = 0x1B
    const val KEY_Z: Int = 0x1D

    const val F1: Int = 0x3A
    const val F12: Int = 0x45

    const val CONTROL_LEFT: Int = 0xE0
    const val SHIFT_LEFT: Int = 0xE1
    const val ALT_LEFT: Int = 0xE2
    const val META_LEFT: Int = 0xE3
    const val CONTROL_RIGHT: Int = 0xE4
    const val SHIFT_RIGHT: Int = 0xE5
    const val ALT_RIGHT: Int = 0xE6
    const val META_RIGHT: Int = 0xE7

    data class AsciiHidSpec(
        val hidUsage: Int,
        val needsShift: Boolean,
    )

    /**
     * 返回 `F1..F12`（`index` 为 `1..12`）对应的标准 USB HID Usage ID。
     */
    fun functionKey(number: Int): Int {
        require(number in 1..12) { "仅支持 F1..F12 功能键: $number" }
        return F1 + (number - 1)
    }

    /**
     * 将单字节可打印 ASCII 字符（含换行/退格/制表）解析为美式标准 ANSI 键盘的 `(hidUsage, needsShift)`。
     * 非 ASCII 字符（如中文、全角标点）返回 `null` 以便自动分流至 `UnicodeText` 通道。
     */
    fun resolveAsciiChar(ch: Char): AsciiHidSpec? {
        return when (ch) {
            in 'a'..'z' -> AsciiHidSpec(KEY_A + (ch - 'a'), needsShift = false)
            in 'A'..'Z' -> AsciiHidSpec(KEY_A + (ch - 'A'), needsShift = true)
            in '1'..'9' -> AsciiHidSpec(0x1E + (ch - '1'), needsShift = false)
            '0' -> AsciiHidSpec(0x27, needsShift = false)
            '\n', '\r' -> AsciiHidSpec(ENTER, needsShift = false)
            '\b' -> AsciiHidSpec(BACKSPACE, needsShift = false)
            '\t' -> AsciiHidSpec(TAB, needsShift = false)
            ' ' -> AsciiHidSpec(SPACE, needsShift = false)
            '!' -> AsciiHidSpec(0x1E, needsShift = true)
            '@' -> AsciiHidSpec(0x1F, needsShift = true)
            '#' -> AsciiHidSpec(0x20, needsShift = true)
            '$' -> AsciiHidSpec(0x21, needsShift = true)
            '%' -> AsciiHidSpec(0x22, needsShift = true)
            '^' -> AsciiHidSpec(0x23, needsShift = true)
            '&' -> AsciiHidSpec(0x24, needsShift = true)
            '*' -> AsciiHidSpec(0x25, needsShift = true)
            '(' -> AsciiHidSpec(0x26, needsShift = true)
            ')' -> AsciiHidSpec(0x27, needsShift = true)
            '-' -> AsciiHidSpec(0x2D, needsShift = false)
            '_' -> AsciiHidSpec(0x2D, needsShift = true)
            '=' -> AsciiHidSpec(0x2E, needsShift = false)
            '+' -> AsciiHidSpec(0x2E, needsShift = true)
            '[' -> AsciiHidSpec(0x2F, needsShift = false)
            '{' -> AsciiHidSpec(0x2F, needsShift = true)
            ']' -> AsciiHidSpec(0x30, needsShift = false)
            '}' -> AsciiHidSpec(0x30, needsShift = true)
            '\\' -> AsciiHidSpec(0x31, needsShift = false)
            '|' -> AsciiHidSpec(0x31, needsShift = true)
            ';' -> AsciiHidSpec(0x33, needsShift = false)
            ':' -> AsciiHidSpec(0x33, needsShift = true)
            '\'' -> AsciiHidSpec(0x34, needsShift = false)
            '"' -> AsciiHidSpec(0x34, needsShift = true)
            '`' -> AsciiHidSpec(0x35, needsShift = false)
            '~' -> AsciiHidSpec(0x35, needsShift = true)
            ',' -> AsciiHidSpec(0x36, needsShift = false)
            '<' -> AsciiHidSpec(0x36, needsShift = true)
            '.' -> AsciiHidSpec(0x37, needsShift = false)
            '>' -> AsciiHidSpec(0x37, needsShift = true)
            '/' -> AsciiHidSpec(0x38, needsShift = false)
            '?' -> AsciiHidSpec(0x38, needsShift = true)
            else -> null
        }
    }

    /**
     * 将 Android `android.view.KeyEvent.KEYCODE_*` 物理硬件按键码映射为 USB HID Usage Page `0x07`，
     * 支持蓝牙/USB 键盘全键位直通。未识别的系统音量/电源键返回 `null` 交还 Android 系统处理。
     */
    fun androidKeyCodeToHid(keyCode: Int): Int? {
        return when (keyCode) {
            in 29..54 -> KEY_A + (keyCode - 29) // KEYCODE_A(29)..KEYCODE_Z(54)
            in 8..16 -> 0x1E + (keyCode - 8)    // KEYCODE_1(8)..KEYCODE_9(16)
            7 -> 0x27                            // KEYCODE_0
            66, 160 -> ENTER                     // KEYCODE_ENTER / NUMPAD_ENTER
            111 -> ESCAPE                        // KEYCODE_ESCAPE
            67 -> BACKSPACE                      // KEYCODE_DEL (Backspace)
            112 -> DELETE                        // KEYCODE_FORWARD_DEL
            61 -> TAB                            // KEYCODE_TAB
            62 -> SPACE                          // KEYCODE_SPACE
            19 -> ARROW_UP                       // KEYCODE_DPAD_UP
            20 -> ARROW_DOWN                     // KEYCODE_DPAD_DOWN
            21 -> ARROW_LEFT                     // KEYCODE_DPAD_LEFT
            22 -> ARROW_RIGHT                    // KEYCODE_DPAD_RIGHT
            122 -> HOME                          // KEYCODE_MOVE_HOME
            123 -> END                           // KEYCODE_MOVE_END
            92 -> PAGE_UP                        // KEYCODE_PAGE_UP
            93 -> PAGE_DOWN                      // KEYCODE_PAGE_DOWN
            124 -> INSERT                        // KEYCODE_INSERT
            in 131..142 -> F1 + (keyCode - 131)  // KEYCODE_F1(131)..KEYCODE_F12(142)
            113 -> CONTROL_LEFT                  // KEYCODE_CTRL_LEFT
            114 -> CONTROL_RIGHT                 // KEYCODE_CTRL_RIGHT
            59 -> SHIFT_LEFT                     // KEYCODE_SHIFT_LEFT
            60 -> SHIFT_RIGHT                    // KEYCODE_SHIFT_RIGHT
            57 -> ALT_LEFT                       // KEYCODE_ALT_LEFT
            58 -> ALT_RIGHT                      // KEYCODE_ALT_RIGHT
            117 -> META_LEFT                     // KEYCODE_META_LEFT
            118 -> META_RIGHT                    // KEYCODE_META_RIGHT
            69 -> 0x2D                           // KEYCODE_MINUS
            70 -> 0x2E                           // KEYCODE_EQUALS
            71 -> 0x2F                           // KEYCODE_LEFT_BRACKET
            72 -> 0x30                           // KEYCODE_RIGHT_BRACKET
            73 -> 0x31                           // KEYCODE_BACKSLASH
            74 -> 0x33                           // KEYCODE_SEMICOLON
            75 -> 0x34                           // KEYCODE_APOSTROPHE
            68 -> 0x35                           // KEYCODE_GRAVE
            55 -> 0x36                           // KEYCODE_COMMA
            56 -> 0x37                           // KEYCODE_PERIOD
            76 -> 0x38                           // KEYCODE_SLASH
            115 -> 0x39                          // KEYCODE_CAPS_LOCK
            else -> null
        }
    }
}
