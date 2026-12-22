// @author kongweiguang

import Foundation

/// 远控会话系统输入法（IME）与物理外接键盘去重仲裁输出。
public enum SessionImeSubmission: Equatable, Sendable {
    case wireCommands([KeyboardWireCommand])
    case unicodeText(String)
}

/// 根治 iOS 中文输入法拼音组词双发、空缓冲吞退格与外接硬件键盘同帧重复提交的纯状态机。
///
/// 设计约束（对应架构挑刺大坑 #4）：
/// - `setMarkedText` 期间仅记录组词预览 `markedText`，**绝不向远端发送任何未上屏拼音字母**；
/// - `insertText` 触发时清空 `markedText`：若当前存在激活的 `Ctrl / Alt / Win` 粘滞键且输入为单个 ASCII 字符，
///   自动转为对应的 HID 组合键（如系统键盘下点 `Ctrl` 再敲 `c` 真实触发远端 `Ctrl+C`）；
///   若为纯单键可打印 ASCII 且无组词上下文，可走 HID 或 UnicodeText；整句中文直接单次发送 `UnicodeText`；
/// - 物理硬件键 `pressesBegan` 已直发 HID 时，在 `hardwareSuppressWindowMs`（`35ms`）窗口内拦截 UIKit 顺带派发的重复 `insertText`！
public struct ImeInputArbiter: Sendable {
    public static let hardwareSuppressWindowMs: Int64 = 35

    public private(set) var markedText: String?
    private var lastHardwareAsciiChar: Character?
    private var lastHardwareKeyMs: Int64 = -10_000

    public init() {}

    /// 更新拼音/日文候选组词预览文本（绝不发包）。
    public mutating func updateMarkedText(_ raw: String?) {
        if let raw, !raw.isEmpty {
            markedText = raw
        } else {
            markedText = nil
        }
    }

    /// 取消组词态。
    public mutating func unmarkText() {
        markedText = nil
    }

    /// 记录硬件键盘直接按下的 HID 键，用于抑制同帧 UIKit `UIKeyInput.insertText` 造成的双发字符。
    public mutating func recordHardwareKeyPress(equivalentChar: Character?, nowMs: Int64) {
        lastHardwareAsciiChar = equivalentChar
        lastHardwareKeyMs = nowMs
    }

    /// 处理 `UIKeyInput.insertText(_:)` 最终上屏文本，返回精确单次远端输入指令。
    public mutating func commitInsertText(
        _ text: String,
        stickyMachine: inout StickyModifierMachine,
        nowMs: Int64
    ) -> [SessionImeSubmission] {
        markedText = nil
        guard !text.isEmpty else { return [] }

        // 拦截外接蓝牙/妙控键盘已通过 `pressesBegan` 发送过 HID 的同帧重复单字符。
        if text.count == 1,
           let ch = text.first,
           ch == lastHardwareAsciiChar,
           nowMs - lastHardwareKeyMs <= Self.hardwareSuppressWindowMs
        {
            lastHardwareAsciiChar = nil
            return []
        }

        if text == "\n" || text == "\r" {
            return [.wireCommands(stickyMachine.onOrdinaryKeyTap(hidUsage: HidKeyCatalog.enter))]
        }
        if text == "\t" {
            return [.wireCommands(stickyMachine.onOrdinaryKeyTap(hidUsage: HidKeyCatalog.tab))]
        }

        // 若单字符 ASCII 且存在粘滞修饰键（如 Ctrl / Alt / Win / Shift），走标准 HID 扫描码保证快捷键 100% 生效。
        if text.count == 1,
           let ch = text.first,
           let combo = HidKeyCatalog.resolveAsciiChar(ch),
           stickyMachine.snapshot.activeBitmask != 0
        {
            // 存在非 Shift 粘滞修饰键（Ctrl/Alt/Win）且输入为字母时，屏蔽软键盘首字母自动大写带来的隐式 Shift，
            // 防止「点 Ctrl 再敲自动大写的 C」被误发为 Ctrl+Shift+C。
            let snap = stickyMachine.snapshot
            let hasNonShiftMod = snap.isCtrlActive || snap.isAltActive || snap.isWinActive
            let effectiveExtraShift = (hasNonShiftMod && ch.isLetter) ? false : combo.withShift
            let cmds = stickyMachine.onOrdinaryKeyTap(hidUsage: combo.hidUsage, extraShift: effectiveExtraShift)
            return [.wireCommands(cmds)]
        }

        // 多字符或中文词组上屏前先释放单次粘滞修饰键，防止远端在按住 Ctrl/Alt/Win 状态下收到 Unicode 注入导致吞字或误触快捷键。
        var results: [SessionImeSubmission] = []
        let releaseCmds = stickyMachine.onPointerClickCompleted()
        if !releaseCmds.isEmpty {
            results.append(.wireCommands(releaseCmds))
        }
        results.append(.unicodeText(text))
        return results
    }

    /// 处理 `UIKeyInput.deleteBackward()`：组词中由系统自行消化；非组词态恒发送 HID Backspace（空缓冲亦永不失效）。
    public mutating func handleDeleteBackward(
        stickyMachine: inout StickyModifierMachine
    ) -> [KeyboardWireCommand] {
        if markedText != nil {
            return []
        }
        return stickyMachine.onOrdinaryKeyTap(hidUsage: HidKeyCatalog.backspace)
    }
}

// MARK: - 远程终端输入仲裁与 6×10 极客全键盘目录

/// 终端底部快捷栏常用动作枚举。
public enum TerminalShortcutAction: Equatable, Hashable, Sendable {
    case esc
    case tab
    case ctrlC
    case ctrlD
    case ctrlL
    case arrowUp
    case arrowDown
    case arrowLeft
    case arrowRight
    case symbol(String)
}

/// 内置紧凑极客终端全键盘按键种类（1:1 对齐 Android `GeekKeyKind`）。
public enum GeekKeyKind: String, Codable, Equatable, Sendable {
    case char
    case special
    case modShift
    case modCtrl
    case modAlt
}

/// 内置 6×10 极客终端全键盘单键模型（每行宽度权重之和严格为 `10.0`）。
public struct TerminalGeekKeySpec: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let primaryLabel: String
    public let shiftLabel: String?
    public let kind: GeekKeyKind
    public let widthWeight: Double
    public let specialKeyName: String?
    public let repeatable: Bool

    public init(
        id: String,
        primaryLabel: String,
        shiftLabel: String? = nil,
        kind: GeekKeyKind = .char,
        widthWeight: Double = 1.0,
        specialKeyName: String? = nil,
        repeatable: Bool = false
    ) {
        self.id = id
        self.primaryLabel = primaryLabel
        self.shiftLabel = shiftLabel
        self.kind = kind
        self.widthWeight = widthWeight
        self.specialKeyName = specialKeyName
        self.repeatable = repeatable
    }

    /// 按当前 `Shift` 状态解析键帽展示字符。
    public func resolveDisplayLabel(shiftActive: Bool) -> String {
        guard kind == .char else { return primaryLabel }
        if shiftActive, let shiftLabel { return shiftLabel }
        if primaryLabel.count == 1, let ch = primaryLabel.first, ch >= "A" && ch <= "Z" {
            return shiftActive ? primaryLabel : primaryLabel.lowercased()
        }
        return primaryLabel
    }
}

/// 终端 VT100 / xterm 字节序列编码器与 6×10 极客键盘目录。
public enum TerminalGeekKeyboardCatalog {
    /// 6 行 × 10 权重网格的内置紧凑极客终端键盘目录。
    public static let rows: [[TerminalGeekKeySpec]] = [
        [
            TerminalGeekKeySpec(id: "esc", primaryLabel: "Esc", kind: .special, specialKeyName: "escape"),
            TerminalGeekKeySpec(id: "grave", primaryLabel: "`", shiftLabel: "~"),
            TerminalGeekKeySpec(id: "minus", primaryLabel: "-", shiftLabel: "_"),
            TerminalGeekKeySpec(id: "equals", primaryLabel: "=", shiftLabel: "+"),
            TerminalGeekKeySpec(id: "backslash", primaryLabel: "\\", shiftLabel: "|"),
            TerminalGeekKeySpec(id: "semicolon", primaryLabel: ";", shiftLabel: ":"),
            TerminalGeekKeySpec(id: "quote", primaryLabel: "'", shiftLabel: "\""),
            TerminalGeekKeySpec(id: "comma", primaryLabel: ",", shiftLabel: "<"),
            TerminalGeekKeySpec(id: "period", primaryLabel: ".", shiftLabel: ">"),
            TerminalGeekKeySpec(id: "slash", primaryLabel: "/", shiftLabel: "?"),
        ],
        [
            TerminalGeekKeySpec(id: "1", primaryLabel: "1", shiftLabel: "!"),
            TerminalGeekKeySpec(id: "2", primaryLabel: "2", shiftLabel: "@"),
            TerminalGeekKeySpec(id: "3", primaryLabel: "3", shiftLabel: "#"),
            TerminalGeekKeySpec(id: "4", primaryLabel: "4", shiftLabel: "$"),
            TerminalGeekKeySpec(id: "5", primaryLabel: "5", shiftLabel: "%"),
            TerminalGeekKeySpec(id: "6", primaryLabel: "6", shiftLabel: "^"),
            TerminalGeekKeySpec(id: "7", primaryLabel: "7", shiftLabel: "&"),
            TerminalGeekKeySpec(id: "8", primaryLabel: "8", shiftLabel: "*"),
            TerminalGeekKeySpec(id: "9", primaryLabel: "9", shiftLabel: "("),
            TerminalGeekKeySpec(id: "0", primaryLabel: "0", shiftLabel: ")"),
        ],
        ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"].map { ch in
            TerminalGeekKeySpec(id: ch.lowercased(), primaryLabel: ch, shiftLabel: ch)
        },
        ["A", "S", "D", "F", "G", "H", "J", "K", "L"].map { ch in
            TerminalGeekKeySpec(id: ch.lowercased(), primaryLabel: ch, shiftLabel: ch)
        } + [TerminalGeekKeySpec(id: "lbracket", primaryLabel: "[", shiftLabel: "{")],
        [TerminalGeekKeySpec(id: "shift", primaryLabel: "Shift", kind: .modShift)]
            + ["Z", "X", "C", "V", "B", "N", "M"].map { ch in
                TerminalGeekKeySpec(id: ch.lowercased(), primaryLabel: ch, shiftLabel: ch)
            }
            + [
                TerminalGeekKeySpec(id: "backspace", primaryLabel: "⌫", kind: .special, specialKeyName: "backspace", repeatable: true),
                TerminalGeekKeySpec(id: "rbracket", primaryLabel: "]", shiftLabel: "}"),
            ],
        [
            TerminalGeekKeySpec(id: "ctrl", primaryLabel: "Ctrl", kind: .modCtrl),
            TerminalGeekKeySpec(id: "alt", primaryLabel: "Alt", kind: .modAlt),
            TerminalGeekKeySpec(id: "tab", primaryLabel: "Tab", kind: .special, specialKeyName: "tab"),
            TerminalGeekKeySpec(id: "space", primaryLabel: "Space", kind: .char, widthWeight: 2.0),
            TerminalGeekKeySpec(id: "enter", primaryLabel: "Enter", kind: .special, specialKeyName: "enter"),
            TerminalGeekKeySpec(id: "left", primaryLabel: "←", kind: .special, specialKeyName: "arrow_left", repeatable: true),
            TerminalGeekKeySpec(id: "up", primaryLabel: "↑", kind: .special, specialKeyName: "arrow_up", repeatable: true),
            TerminalGeekKeySpec(id: "down", primaryLabel: "↓", kind: .special, specialKeyName: "arrow_down", repeatable: true),
            TerminalGeekKeySpec(id: "right", primaryLabel: "→", kind: .special, specialKeyName: "arrow_right", repeatable: true),
        ],
    ]

    /// 将终端特殊键或带修饰位的字符编码为标准 VT / xterm 字节序列。
    public static func encodeSpecialOrModifiedKey(
        specialKeyName: String = "",
        unicodeChar: Character? = nil,
        ctrl: Bool = false,
        alt: Bool = false,
        shift: Bool = false,
        appCursorMode: Bool = false
    ) -> Data {
        var bytes: [UInt8] = []
        if alt {
            bytes.append(0x1B)
        }

        if !specialKeyName.isEmpty {
            let xtermMod = 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0)
            switch specialKeyName {
            case "escape": return Data([0x1B])
            case "enter": return Data(bytes + [0x0D])
            case "backspace": return Data(bytes + [0x7F])
            case "tab":
                return shift ? Data([0x1B, 0x5B, 0x5A]) : Data(bytes + [0x09])
            case "arrow_up", "dpad_up":
                return encodeCursorKey(finalByte: 0x41, xtermMod: xtermMod, appCursorMode: appCursorMode)
            case "arrow_down", "dpad_down":
                return encodeCursorKey(finalByte: 0x42, xtermMod: xtermMod, appCursorMode: appCursorMode)
            case "arrow_right", "dpad_right":
                return encodeCursorKey(finalByte: 0x43, xtermMod: xtermMod, appCursorMode: appCursorMode)
            case "arrow_left", "dpad_left":
                return encodeCursorKey(finalByte: 0x44, xtermMod: xtermMod, appCursorMode: appCursorMode)
            default:
                break
            }
        }

        if let ch = unicodeChar {
            if ctrl, let ascii = ch.asciiValue {
                let upper = (ascii >= UInt8(ascii: "a") && ascii <= UInt8(ascii: "z"))
                    ? (ascii - 32)
                    : ascii
                if upper >= 0x40 && upper <= 0x5F {
                    bytes.append(upper & 0x1F)
                    return Data(bytes)
                } else if ch == " " {
                    bytes.append(0x00)
                    return Data(bytes)
                }
            }
            bytes.append(contentsOf: String(ch).utf8)
        }
        return Data(bytes)
    }

    /// 将极客全键盘按键点击编码为精确 PTY 标准输入字节流（修饰键自身返回 `nil`）。
    public static func encodeKeyPress(
        _ spec: TerminalGeekKeySpec,
        shiftActive: Bool = false,
        ctrlActive: Bool = false,
        altActive: Bool = false,
        appCursorMode: Bool = false
    ) -> Data? {
        switch spec.kind {
        case .modShift, .modCtrl, .modAlt:
            return nil
        case .special:
            return encodeSpecialOrModifiedKey(
                specialKeyName: spec.specialKeyName ?? "",
                ctrl: ctrlActive,
                alt: altActive,
                shift: shiftActive,
                appCursorMode: appCursorMode
            )
        case .char:
            let ch: Character = if spec.id == "space" {
                " "
            } else if spec.primaryLabel.count == 1,
                      let c = spec.primaryLabel.first,
                      c >= "A" && c <= "Z"
            {
                shiftActive ? c : Character(spec.primaryLabel.lowercased())
            } else if shiftActive, let s = spec.shiftLabel?.first {
                s
            } else {
                spec.primaryLabel.first ?? " "
            }
            return encodeSpecialOrModifiedKey(
                unicodeChar: ch,
                ctrl: ctrlActive,
                alt: altActive,
                shift: shiftActive,
                appCursorMode: appCursorMode
            )
        }
    }

    /// 编码底部终端快捷栏动作。
    public static func encodeShortcut(_ action: TerminalShortcutAction, appCursorMode: Bool = false) -> Data {
        switch action {
        case .esc: Data([0x1B])
        case .tab: Data([0x09])
        case .ctrlC: Data([0x03])
        case .ctrlD: Data([0x04])
        case .ctrlL: Data([0x0C])
        case .arrowUp: encodeCursorKey(finalByte: 0x41, xtermMod: 1, appCursorMode: appCursorMode)
        case .arrowDown: encodeCursorKey(finalByte: 0x42, xtermMod: 1, appCursorMode: appCursorMode)
        case .arrowRight: encodeCursorKey(finalByte: 0x43, xtermMod: 1, appCursorMode: appCursorMode)
        case .arrowLeft: encodeCursorKey(finalByte: 0x44, xtermMod: 1, appCursorMode: appCursorMode)
        case .symbol(let s): Data(s.utf8)
        }
    }

    private static func encodeCursorKey(finalByte: UInt8, xtermMod: Int, appCursorMode: Bool) -> Data {
        if xtermMod > 1 {
            return Data("\u{1B}[1;\(xtermMod)".utf8) + Data([finalByte])
        }
        let prefix: UInt8 = appCursorMode ? 0x4F : 0x5B
        return Data([0x1B, prefix, finalByte])
    }
}

/// 远程终端系统输入法组词防双发仲裁器。
public struct TerminalInputArbiter: Sendable {
    public private(set) var markedText: String?
    private var lastHardwareSeqMs: Int64 = -10_000
    private var lastHardwareChar: Character?

    public init() {}

    public mutating func setMarkedText(_ raw: String?) {
        markedText = (raw?.isEmpty == false) ? raw : nil
    }

    public mutating func recordHardwareChar(_ ch: Character?, nowMs: Int64) {
        lastHardwareChar = ch
        lastHardwareSeqMs = nowMs
    }

    /// 将交互式终端输入或粘贴文本中的 `\r\n` 与 `\n` 统一归一为标准 PTY 回车 `\r` (`0x0D`)，
    /// 确保 Windows ConPTY 与 Unix PTY 在收到整行命令或多行脚本粘贴时可靠触发回车执行。
    public static func normalizeLineEndingsForPty(_ raw: String) -> String {
        raw.replacingOccurrences(of: "\r\n", with: "\r")
            .replacingOccurrences(of: "\n", with: "\r")
    }

    /// 仅在 `insertText` 最终上屏时编码为 UTF-8 / Ctrl 控制序列，彻底根治中文拼音组词回显双发。
    public mutating func commitText(
        _ text: String,
        ctrlActive: Bool,
        altActive: Bool,
        nowMs: Int64
    ) -> Data? {
        markedText = nil
        guard !text.isEmpty else { return nil }
        if text.count == 1,
           let ch = text.first,
           ch == lastHardwareChar,
           nowMs - lastHardwareSeqMs <= ImeInputArbiter.hardwareSuppressWindowMs
        {
            lastHardwareChar = nil
            return nil
        }

        if text == "\n" || text == "\r" || text == "\r\n" {
            return Data([0x0D])
        }
        if text.count == 1, let ch = text.first, (ctrlActive || altActive) {
            return TerminalGeekKeyboardCatalog.encodeSpecialOrModifiedKey(
                unicodeChar: ch,
                ctrl: ctrlActive,
                alt: altActive
            )
        }
        return Data(Self.normalizeLineEndingsForPty(text).utf8)
    }
}
