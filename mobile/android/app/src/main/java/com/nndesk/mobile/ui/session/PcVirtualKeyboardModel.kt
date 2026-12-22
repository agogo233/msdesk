// @author kongweiguang
package com.nndesk.mobile.ui.session

/**
 * 远控会话虚拟键盘展示模式：
 * - [HIDDEN]：底部键盘与快捷栏均收起，远端桌面独占全屏；
 * - [BUILTIN_PC]：默认推荐！呼出内置半透紧凑 PC 虚拟全键盘（仅占底约 36%，不被拼音劫持）；
 * - [SYSTEM_IME]：唤起手机系统输入法（打中文整句/语音输入）并紧贴其顶缘展示紧凑快捷扩展栏。
 */
enum class SessionKeyboardMode {
    HIDDEN,
    BUILTIN_PC,
    SYSTEM_IME,
}

/**
 * 内置紧凑 PC 虚拟全键盘页签枚举。
 */
enum class PcKeyboardPage {
    MAIN,
    FN_SYMBOL,
}

/**
 * 内置 PC 虚拟键盘单键语义规格，纯数据建模以便在 JVM 单测中精确断言键位覆盖与 Shift 映射。
 */
sealed interface PcKeyAction {
    /** 普通 HID 按键（自动携带当前粘滞修饰键，若处于 Shift 态则远端真实收到 Shift+HID）。 */
    data class Hid(val hidUsage: Int) : PcKeyAction

    /** 三态粘滞修饰键（Ctrl / Alt / Win / Shift）。 */
    data class StickyModifier(val modifier: SessionModifierKey) : PcKeyAction

    /** Caps Lock 大小写锁定键（发送 HID 0x39 并翻转本地指示态）。 */
    data object CapsLock : PcKeyAction

    /** 一键触发组合键（如 `Ctrl+C`、`Alt+Tab`、`Win+D`，连接 macOS 时主键位自动切换为 `Cmd`）。 */
    data class Chord(
        val modifiers: List<SessionModifierKey>,
        val hidUsage: Int,
        val adaptPrimaryToMacCmd: Boolean = false,
    ) : PcKeyAction
}

/**
 * 单个虚拟键帽的布局权重、主/上档文案与触发动作定义。
 */
data class PcKeySpec(
    val id: String,
    val primaryLabel: String,
    val shiftLabel: String? = null,
    val macOverrideLabel: String? = null,
    val weight: Float = 1.0f,
    val isFunctional: Boolean = false,
    val action: PcKeyAction,
) {
    /**
     * 根据当前 Shift 激活态、CapsLock 激活态及远端是否为 macOS 计算实时键帽主文字：
     * - 数字与符号键（如 `1..0`、`` ` - = [ ] \ ; ' , . / ``）：当 `shiftActive == true` 时自动切换为 `! @ # $ % ^ & * ( )` 等上档符号；
     * - 字母键（`a..z`）：当 `shiftActive xor capsLockOn` 为真时显示大写 `A..Z`；
     * - 平台相关键（如 `Win` / `Ctrl+C`）：连接 macOS 时自动展示 `Cmd` / `Cmd+C`。
     */
    fun resolveDisplayLabel(
        shiftActive: Boolean,
        capsLockOn: Boolean,
        isRemoteMacOs: Boolean,
    ): String {
        if (isRemoteMacOs && macOverrideLabel != null) {
            return macOverrideLabel
        }
        val isSingleAsciiLetter = primaryLabel.length == 1 && primaryLabel[0] in 'a'..'z'
        if (isSingleAsciiLetter) {
            val upper = shiftActive xor capsLockOn
            return if (upper) shiftLabel ?: primaryLabel.uppercase() else primaryLabel
        }
        if (shiftActive && shiftLabel != null) {
            return shiftLabel
        }
        return primaryLabel
    }

    /**
     * 返回键帽右上角弱提示的副符号（仅当未激活 Shift 且存在非字母上档符号时展示，辅助盲敲）。
     */
    fun resolveSecondaryHint(shiftActive: Boolean): String? {
        if (shiftActive || shiftLabel == null) return null
        val isSingleAsciiLetter = primaryLabel.length == 1 && primaryLabel[0] in 'a'..'z'
        return if (isSingleAsciiLetter) null else shiftLabel
    }
}

/**
 * 紧凑横屏 PC 虚拟全键盘键位目录真值表。
 */
object PcVirtualKeyboardCatalog {
    const val HID_CAPS_LOCK: Int = 0x39
    const val HID_KEY_D: Int = 0x07
    const val HID_KEY_S: Int = 0x16

    /**
     * 主键位页（5 行紧凑布局）：
     * - Row 1: `Esc 1 2 3 4 5 6 7 8 9 0`（Shift 态自动显示 `! @ # $ % ^ & * ( )`）
     * - Row 2: `Tab q w e r t y u i o p`
     * - Row 3: `Caps a s d f g h j k l Enter`
     * - Row 4: `Shift z x c v b n m ⌫`
     * - Row 5: `Ctrl Win Alt Space ← ↑ ↓ →`
     */
    val mainPageRows: List<List<PcKeySpec>> = listOf(
        // Row 1: Esc + 1..0
        listOf(
            funcKey("esc", "Esc", HidKeyCatalog.ESCAPE, weight = 1.05f),
            charKey('1', '!'),
            charKey('2', '@'),
            charKey('3', '#'),
            charKey('4', '$'),
            charKey('5', '%'),
            charKey('6', '^'),
            charKey('7', '&'),
            charKey('8', '*'),
            charKey('9', '('),
            charKey('0', ')'),
        ),
        // Row 2: Tab + q..p
        listOf(
            funcKey("tab", "Tab", HidKeyCatalog.TAB, weight = 1.05f),
            letterKey('q'),
            letterKey('w'),
            letterKey('e'),
            letterKey('r'),
            letterKey('t'),
            letterKey('y'),
            letterKey('u'),
            letterKey('i'),
            letterKey('o'),
            letterKey('p'),
        ),
        // Row 3: Caps + a..l + Enter
        listOf(
            PcKeySpec(
                id = "caps",
                primaryLabel = "Caps",
                weight = 1.35f,
                isFunctional = true,
                action = PcKeyAction.CapsLock,
            ),
            letterKey('a'),
            letterKey('s'),
            letterKey('d'),
            letterKey('f'),
            letterKey('g'),
            letterKey('h'),
            letterKey('j'),
            letterKey('k'),
            letterKey('l'),
            funcKey("enter", "Enter", HidKeyCatalog.ENTER, weight = 1.55f),
        ),
        // Row 4: Shift + z..m + ⌫
        listOf(
            modifierKey("shift", SessionModifierKey.Shift, weight = 1.55f),
            letterKey('z'),
            letterKey('x'),
            letterKey('c'),
            letterKey('v'),
            letterKey('b'),
            letterKey('n'),
            letterKey('m'),
            funcKey("backspace", "⌫", HidKeyCatalog.BACKSPACE, weight = 1.55f),
        ),
        // Row 5: Ctrl Win Alt Space ← ↑ ↓ →
        listOf(
            modifierKey("ctrl", SessionModifierKey.Ctrl, weight = 1.15f),
            modifierKey("win", SessionModifierKey.Win, weight = 1.15f, macOverride = "Cmd"),
            modifierKey("alt", SessionModifierKey.Alt, weight = 1.15f, macOverride = "Opt"),
            PcKeySpec(
                id = "space",
                primaryLabel = "Space",
                weight = 3.25f,
                isFunctional = false,
                action = PcKeyAction.Hid(HidKeyCatalog.SPACE),
            ),
            funcKey("left", "←", HidKeyCatalog.ARROW_LEFT, weight = 1.05f),
            funcKey("up", "↑", HidKeyCatalog.ARROW_UP, weight = 1.05f),
            funcKey("down", "↓", HidKeyCatalog.ARROW_DOWN, weight = 1.05f),
            funcKey("right", "→", HidKeyCatalog.ARROW_RIGHT, weight = 1.05f),
        ),
    )

    /**
     * 功能 / 符号 / 组合扩展页（5 行一屏全覆盖，底部保留修饰与方向键）：
     * - Row 1: `F1 – F12`
     * - Row 2: `` ` - = [ ] \ ; ' , . / ``（Shift 态自动显示 `~ _ + { } | : " < > ?`）
     * - Row 3: `Esc Tab Ins Del Home End PgUp PgDn ⌫ Enter`
     * - Row 4: `Ctrl+C Ctrl+V Ctrl+X Ctrl+Z Ctrl+A Ctrl+S Alt+Tab Win+D`
     * - Row 5: `Ctrl Win Alt Shift Space ← ↑ ↓ →`
     */
    val fnSymbolPageRows: List<List<PcKeySpec>> = listOf(
        // Row 1: F1..F12
        (1..12).map { fn ->
            funcKey("f$fn", "F$fn", HidKeyCatalog.functionKey(fn), weight = 1.0f)
        },
        // Row 2: 全套编程与路径符号键
        listOf(
            charKey('`', '~'),
            charKey('-', '_'),
            charKey('=', '+'),
            charKey('[', '{'),
            charKey(']', '}'),
            charKey('\\', '|'),
            charKey(';', ':'),
            charKey('\'', '"'),
            charKey(',', '<'),
            charKey('.', '>'),
            charKey('/', '?'),
        ),
        // Row 3: 编辑与导航控制键
        listOf(
            funcKey("fn_esc", "Esc", HidKeyCatalog.ESCAPE, weight = 1.0f),
            funcKey("fn_tab", "Tab", HidKeyCatalog.TAB, weight = 1.0f),
            funcKey("ins", "Ins", HidKeyCatalog.INSERT, weight = 1.0f),
            funcKey("del", "Del", HidKeyCatalog.DELETE, weight = 1.0f),
            funcKey("home", "Home", HidKeyCatalog.HOME, weight = 1.1f),
            funcKey("end", "End", HidKeyCatalog.END, weight = 1.05f),
            funcKey("pgup", "PgUp", HidKeyCatalog.PAGE_UP, weight = 1.15f),
            funcKey("pgdn", "PgDn", HidKeyCatalog.PAGE_DOWN, weight = 1.15f),
            funcKey("fn_bs", "⌫", HidKeyCatalog.BACKSPACE, weight = 1.15f),
            funcKey("fn_enter", "Enter", HidKeyCatalog.ENTER, weight = 1.35f),
        ),
        // Row 4: 高频电脑快捷键胶囊
        listOf(
            primaryChordKey("chord_c", "C", HidKeyCatalog.KEY_C),
            primaryChordKey("chord_v", "V", HidKeyCatalog.KEY_V),
            primaryChordKey("chord_x", "X", HidKeyCatalog.KEY_X),
            primaryChordKey("chord_z", "Z", HidKeyCatalog.KEY_Z),
            primaryChordKey("chord_a", "A", HidKeyCatalog.KEY_A),
            primaryChordKey("chord_s", "S", HID_KEY_S),
            PcKeySpec(
                id = "chord_alt_tab",
                primaryLabel = "Alt+Tab",
                weight = 1.25f,
                isFunctional = true,
                action = PcKeyAction.Chord(listOf(SessionModifierKey.Alt), HidKeyCatalog.TAB),
            ),
            PcKeySpec(
                id = "chord_win_d",
                primaryLabel = "Win+D",
                macOverrideLabel = "Cmd+D",
                weight = 1.2f,
                isFunctional = true,
                action = PcKeyAction.Chord(listOf(SessionModifierKey.Win), HID_KEY_D),
            ),
        ),
        // Row 5: 常驻粘滞修饰键 + 空格 + 方向键
        listOf(
            modifierKey("fn_ctrl", SessionModifierKey.Ctrl, weight = 1.1f),
            modifierKey("fn_win", SessionModifierKey.Win, weight = 1.1f, macOverride = "Cmd"),
            modifierKey("fn_alt", SessionModifierKey.Alt, weight = 1.1f, macOverride = "Opt"),
            modifierKey("fn_shift", SessionModifierKey.Shift, weight = 1.25f),
            PcKeySpec(
                id = "fn_space",
                primaryLabel = "Space",
                weight = 2.4f,
                isFunctional = false,
                action = PcKeyAction.Hid(HidKeyCatalog.SPACE),
            ),
            funcKey("fn_left", "←", HidKeyCatalog.ARROW_LEFT, weight = 1.0f),
            funcKey("fn_up", "↑", HidKeyCatalog.ARROW_UP, weight = 1.0f),
            funcKey("fn_down", "↓", HidKeyCatalog.ARROW_DOWN, weight = 1.0f),
            funcKey("fn_right", "→", HidKeyCatalog.ARROW_RIGHT, weight = 1.0f),
        ),
    )

    fun rowsForPage(page: PcKeyboardPage): List<List<PcKeySpec>> =
        when (page) {
            PcKeyboardPage.MAIN -> mainPageRows
            PcKeyboardPage.FN_SYMBOL -> fnSymbolPageRows
        }

    /**
     * 解析点击内置 PC 键盘某键帽时对应的 [StickyModifierMachine] 线缆指令，
     * 确保 Shift 粘滞态敲 `1..0` 或符号键时真实下发带 `MOD_SHIFT` 的 HID 扫描码并在单击粘滞后自动释放。
     */
    fun dispatchKeySpec(
        spec: PcKeySpec,
        stickyMachine: StickyModifierMachine,
        isRemoteMacOs: Boolean,
        nowMs: Long,
        onToggleCapsLock: () -> Unit = {},
    ): List<KeyboardWireCommand> {
        return when (val act = spec.action) {
            is PcKeyAction.Hid -> stickyMachine.onOrdinaryKeyTap(hidUsage = act.hidUsage)
            is PcKeyAction.StickyModifier -> stickyMachine.onModifierTap(act.modifier, nowMs)
            PcKeyAction.CapsLock -> {
                onToggleCapsLock()
                stickyMachine.onOrdinaryKeyTap(hidUsage = HID_CAPS_LOCK)
            }
            is PcKeyAction.Chord -> {
                val effectiveMods = if (act.adaptPrimaryToMacCmd && isRemoteMacOs) {
                    act.modifiers.map { if (it == SessionModifierKey.Ctrl) SessionModifierKey.Win else it }
                } else {
                    act.modifiers
                }
                stickyMachine.onChordTap(effectiveMods, act.hidUsage)
            }
        }
    }

    private fun letterKey(lower: Char): PcKeySpec {
        val hid = HidKeyCatalog.resolveAsciiChar(lower)!!.hidUsage
        return PcKeySpec(
            id = "key_$lower",
            primaryLabel = lower.toString(),
            shiftLabel = lower.uppercaseChar().toString(),
            weight = 1.0f,
            isFunctional = false,
            action = PcKeyAction.Hid(hid),
        )
    }

    private fun charKey(base: Char, shifted: Char): PcKeySpec {
        val hid = HidKeyCatalog.resolveAsciiChar(base)!!.hidUsage
        return PcKeySpec(
            id = "key_${base.code}",
            primaryLabel = base.toString(),
            shiftLabel = shifted.toString(),
            weight = 1.0f,
            isFunctional = false,
            action = PcKeyAction.Hid(hid),
        )
    }

    private fun funcKey(id: String, label: String, hid: Int, weight: Float): PcKeySpec =
        PcKeySpec(
            id = id,
            primaryLabel = label,
            weight = weight,
            isFunctional = true,
            action = PcKeyAction.Hid(hid),
        )

    private fun modifierKey(
        id: String,
        mod: SessionModifierKey,
        weight: Float,
        macOverride: String? = null,
    ): PcKeySpec =
        PcKeySpec(
            id = id,
            primaryLabel = mod.winLabel,
            macOverrideLabel = macOverride,
            weight = weight,
            isFunctional = true,
            action = PcKeyAction.StickyModifier(mod),
        )

    private fun primaryChordKey(id: String, suffix: String, hid: Int): PcKeySpec =
        PcKeySpec(
            id = id,
            primaryLabel = "Ctrl+$suffix",
            macOverrideLabel = "Cmd+$suffix",
            weight = 1.05f,
            isFunctional = true,
            action = PcKeyAction.Chord(
                modifiers = listOf(SessionModifierKey.Ctrl),
                hidUsage = hid,
                adaptPrimaryToMacCmd = true,
            ),
        )
}
