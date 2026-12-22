// @author kongweiguang

import Foundation

/// 内置紧凑 PC 虚拟全键盘页签枚举（`主键盘` / `Fn·符号` 双页）。
public enum PcKeyboardPage: String, CaseIterable, Codable, Sendable {
    case main
    case fnSymbol

    public var displayTitle: String {
        switch self {
        case .main: "主键盘"
        case .fnSymbol: "Fn · 符号"
        }
    }
}

/// 内置 PC 虚拟键盘单键触发语义。
public enum PcKeyAction: Equatable, Hashable, Sendable {
    case hid(Int32)
    case stickyModifier(SessionModifierKey)
    case capsLock
    case chord(modifiers: [SessionModifierKey], hidUsage: Int32, adaptPrimaryToMacCmd: Bool)
}

/// 内置 PC 虚拟键盘单个键帽定义模型（纯数据建模，1:1 对齐 Android `PcVirtualKeyboardModel.kt`）。
public struct PcKeySpec: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let primaryLabel: String
    public let shiftLabel: String?
    public let macOverrideLabel: String?
    public let weight: Double
    public let isFunctional: Bool
    public let action: PcKeyAction

    public init(
        id: String,
        primaryLabel: String,
        shiftLabel: String? = nil,
        macOverrideLabel: String? = nil,
        weight: Double = 1.0,
        isFunctional: Bool = false,
        action: PcKeyAction
    ) {
        self.id = id
        self.primaryLabel = primaryLabel
        self.shiftLabel = shiftLabel
        self.macOverrideLabel = macOverrideLabel
        self.weight = weight
        self.isFunctional = isFunctional
        self.action = action
    }

    /// 根据当前 `Shift`、`CapsLock` 激活态及远端是否为 macOS 计算实时键帽主标签。
    public func resolveDisplayLabel(
        shiftActive: Bool,
        capsLockOn: Bool,
        isRemoteMacOS: Bool
    ) -> String {
        if isRemoteMacOS, let macOverrideLabel {
            return macOverrideLabel
        }
        if primaryLabel.count == 1, let ch = primaryLabel.first, ch >= "a" && ch <= "z" {
            let upper = shiftActive != capsLockOn
            return upper ? (shiftLabel ?? primaryLabel.uppercased()) : primaryLabel
        }
        if shiftActive, let shiftLabel {
            return shiftLabel
        }
        return primaryLabel
    }

    /// 返回键帽右上角弱提示上档符号（仅在未开启 Shift 且存在非字母上档符号时展示）。
    public func resolveSecondaryHint(shiftActive: Bool) -> String? {
        guard !shiftActive, let shiftLabel else { return nil }
        if primaryLabel.count == 1, let ch = primaryLabel.first, ch >= "a" && ch <= "z" {
            return nil
        }
        return shiftLabel
    }
}

/// 紧凑横屏 PC 虚拟全键盘 5 行双页目录真值表。
public enum PcVirtualKeyboardCatalog {
    /// 主键位页（5 行：`Esc+数字`、`Tab+QWERTY`、`Caps+ASDF+Enter`、`Shift+ZXCV+⌫`、`Ctrl/Win/Alt/Space/方向键`）。
    public static let mainPageRows: [[PcKeySpec]] = [
        [
            funcKey("esc", "Esc", HidKeyCatalog.escape, weight: 1.05),
            charKey("1", "!"), charKey("2", "@"), charKey("3", "#"), charKey("4", "$"), charKey("5", "%"),
            charKey("6", "^"), charKey("7", "&"), charKey("8", "*"), charKey("9", "("), charKey("0", ")"),
        ],
        [
            funcKey("tab", "Tab", HidKeyCatalog.tab, weight: 1.05),
            letterKey("q"), letterKey("w"), letterKey("e"), letterKey("r"), letterKey("t"),
            letterKey("y"), letterKey("u"), letterKey("i"), letterKey("o"), letterKey("p"),
        ],
        [
            PcKeySpec(id: "caps", primaryLabel: "Caps", weight: 1.35, isFunctional: true, action: .capsLock),
            letterKey("a"), letterKey("s"), letterKey("d"), letterKey("f"), letterKey("g"),
            letterKey("h"), letterKey("j"), letterKey("k"), letterKey("l"),
            funcKey("enter", "Enter", HidKeyCatalog.enter, weight: 1.55),
        ],
        [
            modifierKey("shift", .shift, weight: 1.55),
            letterKey("z"), letterKey("x"), letterKey("c"), letterKey("v"),
            letterKey("b"), letterKey("n"), letterKey("m"),
            funcKey("backspace", "⌫", HidKeyCatalog.backspace, weight: 1.55),
        ],
        [
            modifierKey("ctrl", .ctrl, weight: 1.15),
            modifierKey("win", .win, weight: 1.15, macOverride: "Cmd"),
            modifierKey("alt", .alt, weight: 1.15, macOverride: "Opt"),
            PcKeySpec(id: "space", primaryLabel: "Space", weight: 3.25, isFunctional: false, action: .hid(HidKeyCatalog.space)),
            funcKey("left", "←", HidKeyCatalog.arrowLeft, weight: 1.05),
            funcKey("up", "↑", HidKeyCatalog.arrowUp, weight: 1.05),
            funcKey("down", "↓", HidKeyCatalog.arrowDown, weight: 1.05),
            funcKey("right", "→", HidKeyCatalog.arrowRight, weight: 1.05),
        ],
    ]

    /// `Fn · 符号` 页（5 行：`F1..F12`、编程符号、编辑导航键、高频组合胶囊、底部修饰与方向键）。
    public static let fnSymbolPageRows: [[PcKeySpec]] = [
        (1...12).map { fn in
            funcKey("f\(fn)", "F\(fn)", HidKeyCatalog.functionKey(fn), weight: 1.0)
        },
        [
            charKey("`", "~"), charKey("-", "_"), charKey("=", "+"),
            charKey("[", "{"), charKey("]", "}"), charKey("\\", "|"),
            charKey(";", ":"), charKey("'", "\""), charKey(",", "<"),
            charKey(".", ">"), charKey("/", "?"),
        ],
        [
            funcKey("fn_esc", "Esc", HidKeyCatalog.escape, weight: 1.0),
            funcKey("fn_tab", "Tab", HidKeyCatalog.tab, weight: 1.0),
            funcKey("ins", "Ins", HidKeyCatalog.insert, weight: 1.0),
            funcKey("del", "Del", HidKeyCatalog.deleteForward, weight: 1.0),
            funcKey("home", "Home", HidKeyCatalog.home, weight: 1.1),
            funcKey("end", "End", HidKeyCatalog.end, weight: 1.05),
            funcKey("pgup", "PgUp", HidKeyCatalog.pageUp, weight: 1.15),
            funcKey("pgdn", "PgDn", HidKeyCatalog.pageDown, weight: 1.15),
            funcKey("fn_bs", "⌫", HidKeyCatalog.backspace, weight: 1.15),
            funcKey("fn_enter", "Enter", HidKeyCatalog.enter, weight: 1.35),
        ],
        [
            primaryChordKey("chord_c", "C", HidKeyCatalog.keyC),
            primaryChordKey("chord_v", "V", HidKeyCatalog.keyV),
            primaryChordKey("chord_x", "X", HidKeyCatalog.keyX),
            primaryChordKey("chord_z", "Z", HidKeyCatalog.keyZ),
            primaryChordKey("chord_a", "A", HidKeyCatalog.keyA),
            primaryChordKey("chord_s", "S", HidKeyCatalog.keyS),
            PcKeySpec(
                id: "chord_alt_tab",
                primaryLabel: "Alt+Tab",
                weight: 1.25,
                isFunctional: true,
                action: .chord(modifiers: [.alt], hidUsage: HidKeyCatalog.tab, adaptPrimaryToMacCmd: false)
            ),
            PcKeySpec(
                id: "chord_win_d",
                primaryLabel: "Win+D",
                macOverrideLabel: "Cmd+D",
                weight: 1.2,
                isFunctional: true,
                action: .chord(modifiers: [.win], hidUsage: HidKeyCatalog.keyD, adaptPrimaryToMacCmd: false)
            ),
        ],
        [
            modifierKey("fn_ctrl", .ctrl, weight: 1.1),
            modifierKey("fn_win", .win, weight: 1.1, macOverride: "Cmd"),
            modifierKey("fn_alt", .alt, weight: 1.1, macOverride: "Opt"),
            modifierKey("fn_shift", .shift, weight: 1.25),
            PcKeySpec(id: "fn_space", primaryLabel: "Space", weight: 2.4, isFunctional: false, action: .hid(HidKeyCatalog.space)),
            funcKey("fn_left", "←", HidKeyCatalog.arrowLeft, weight: 1.0),
            funcKey("fn_up", "↑", HidKeyCatalog.arrowUp, weight: 1.0),
            funcKey("fn_down", "↓", HidKeyCatalog.arrowDown, weight: 1.0),
            funcKey("fn_right", "→", HidKeyCatalog.arrowRight, weight: 1.0),
        ],
    ]

    /// 获取指定页签的 5 行虚拟键定义。
    public static func rows(for page: PcKeyboardPage) -> [[PcKeySpec]] {
        switch page {
        case .main: mainPageRows
        case .fnSymbol: fnSymbolPageRows
        }
    }

    /// 将键帽点击分发到粘滞键状态机，生成底层 HID 线缆指令。
    public static func dispatchKeySpec(
        _ spec: PcKeySpec,
        stickyMachine: inout StickyModifierMachine,
        isRemoteMacOS: Bool,
        nowMs: Int64,
        onToggleCapsLock: () -> Void = {}
    ) -> [KeyboardWireCommand] {
        switch spec.action {
        case .hid(let hidUsage):
            return stickyMachine.onOrdinaryKeyTap(hidUsage: hidUsage)
        case .stickyModifier(let mod):
            return stickyMachine.onModifierTap(mod, nowMs: nowMs)
        case .capsLock:
            onToggleCapsLock()
            return stickyMachine.onOrdinaryKeyTap(hidUsage: HidKeyCatalog.capsLock)
        case .chord(let modifiers, let hidUsage, let adaptPrimaryToMacCmd):
            let effectiveMods = (adaptPrimaryToMacCmd && isRemoteMacOS)
                ? modifiers.map { $0 == .ctrl ? .win : $0 }
                : modifiers
            return stickyMachine.onChordTap(modifiers: effectiveMods, hidUsage: hidUsage)
        }
    }

    private static func letterKey(_ lower: Character) -> PcKeySpec {
        let hid = HidKeyCatalog.resolveAsciiChar(lower)?.hidUsage ?? HidKeyCatalog.keyA
        let s = String(lower)
        return PcKeySpec(
            id: "key_\(s)",
            primaryLabel: s,
            shiftLabel: s.uppercased(),
            weight: 1.0,
            isFunctional: false,
            action: .hid(hid)
        )
    }

    private static func charKey(_ base: Character, _ shifted: Character) -> PcKeySpec {
        let hid = HidKeyCatalog.resolveAsciiChar(base)?.hidUsage ?? HidKeyCatalog.space
        let code = base.unicodeScalars.first?.value ?? 0
        return PcKeySpec(
            id: "key_\(code)",
            primaryLabel: String(base),
            shiftLabel: String(shifted),
            weight: 1.0,
            isFunctional: false,
            action: .hid(hid)
        )
    }

    private static func funcKey(_ id: String, _ label: String, _ hid: Int32, weight: Double) -> PcKeySpec {
        PcKeySpec(id: id, primaryLabel: label, weight: weight, isFunctional: true, action: .hid(hid))
    }

    private static func modifierKey(
        _ id: String,
        _ mod: SessionModifierKey,
        weight: Double,
        macOverride: String? = nil
    ) -> PcKeySpec {
        PcKeySpec(
            id: id,
            primaryLabel: mod.winLabel,
            macOverrideLabel: macOverride,
            weight: weight,
            isFunctional: true,
            action: .stickyModifier(mod)
        )
    }

    private static func primaryChordKey(_ id: String, _ suffix: String, _ hid: Int32) -> PcKeySpec {
        PcKeySpec(
            id: id,
            primaryLabel: "Ctrl+\(suffix)",
            macOverrideLabel: "Cmd+\(suffix)",
            weight: 1.05,
            isFunctional: true,
            action: .chord(modifiers: [.ctrl], hidUsage: hid, adaptPrimaryToMacCmd: true)
        )
    }
}
