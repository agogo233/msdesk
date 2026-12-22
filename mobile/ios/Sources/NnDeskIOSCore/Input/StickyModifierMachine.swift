// @author kongweiguang

import Foundation

/// 修饰键三态粘滞枚举（1:1 对齐 `design-mobile.md` §4.4）：
/// - `idle`：未激活；
/// - `latched`：单击触发单次粘滞，配合下一次普通按键或鼠标点击后自动抬起归零；
/// - `locked`：`300ms` 内双击触发常驻锁定，再次单击立即抬起归零。
public enum StickyKeyState: String, Codable, Equatable, Sendable {
    case idle
    case latched
    case locked

    public var isActive: Bool { self != .idle }
}

/// 电脑四大修饰键枚举，内置 USB HID Usage Page `0x07` 扫描码与协议修饰位掩码。
public enum SessionModifierKey: String, CaseIterable, Codable, Hashable, Sendable {
    case ctrl
    case alt
    case win
    case shift

    /// USB HID Usage ID（Left Control `0xE0`, Left Shift `0xE1`, Left Alt `0xE2`, Left GUI `0xE3`）。
    public var hidUsage: Int32 {
        switch self {
        case .ctrl: 0xE0
        case .shift: 0xE1
        case .alt: 0xE2
        case .win: 0xE3
        }
    }

    /// 协议层修饰键位掩码（与 Rust `session/controls.rs` 一致：`1=Shift, 2=Ctrl, 4=Alt, 8=Meta/Win`）。
    public var bitmask: Int32 {
        switch self {
        case .shift: 1 << 0
        case .ctrl: 1 << 1
        case .alt: 1 << 2
        case .win: 1 << 3
        }
    }

    /// Windows / Linux 主机键帽文案。
    public var winLabel: String {
        switch self {
        case .ctrl: "Ctrl"
        case .alt: "Alt"
        case .win: "Win"
        case .shift: "Shift"
        }
    }

    /// 根据受控主机是否为 macOS 返回自适应修饰键名称（`Win -> Cmd`, `Alt -> Opt`）。
    public func label(isMacOS: Bool) -> String {
        guard isMacOS else { return winLabel }
        switch self {
        case .ctrl: return "Ctrl"
        case .alt: return "Opt"
        case .win: return "Cmd"
        case .shift: return "Shift"
        }
    }
}

/// 四大修饰键实时粘滞快照（供键盘与底部扩展快捷栏高亮渲染读取）。
public struct StickyModifierSnapshot: Equatable, Sendable {
    public var ctrl: StickyKeyState
    public var alt: StickyKeyState
    public var win: StickyKeyState
    public var shift: StickyKeyState

    public init(
        ctrl: StickyKeyState = .idle,
        alt: StickyKeyState = .idle,
        win: StickyKeyState = .idle,
        shift: StickyKeyState = .idle
    ) {
        self.ctrl = ctrl
        self.alt = alt
        self.win = win
        self.shift = shift
    }

    public func state(for key: SessionModifierKey) -> StickyKeyState {
        switch key {
        case .ctrl: ctrl
        case .alt: alt
        case .win: win
        case .shift: shift
        }
    }

    public var isShiftActive: Bool { shift.isActive }
    public var isCtrlActive: Bool { ctrl.isActive }
    public var isAltActive: Bool { alt.isActive }
    public var isWinActive: Bool { win.isActive }

    /// 合成当前全部激活修饰键的位掩码。
    public var activeBitmask: Int32 {
        var mask: Int32 = 0
        if ctrl.isActive { mask |= SessionModifierKey.ctrl.bitmask }
        if alt.isActive { mask |= SessionModifierKey.alt.bitmask }
        if win.isActive { mask |= SessionModifierKey.win.bitmask }
        if shift.isActive { mask |= SessionModifierKey.shift.bitmask }
        return mask
    }
}

/// 粘滞键状态机生成的底层键盘线缆指令。
public enum KeyboardWireCommand: Equatable, Sendable {
    case hidKey(hidUsage: Int32, pressed: Bool, modifiersMask: Int32)
    case keyCombo(hidUsages: [Int32])
    case releaseAllModifiers
}

/// 零卡键修饰键三态粘滞状态机（`Idle / Latched / Locked`）。
public struct StickyModifierMachine: Sendable {
    public static let doubleTapLockWindowMs: Int64 = 300

    public private(set) var snapshot: StickyModifierSnapshot = StickyModifierSnapshot()
    private var lastLatchedMs: [SessionModifierKey: Int64] = [:]

    public init() {}

    /// 点击某个粘滞修饰键：
    /// - `Idle` -> `Latched`（下发修饰键 `Pressed`）；
    /// - `Latched` 且距上次点击 `<= 300ms` -> 升格为 `Locked`（保持按下不重复发包）；
    /// - `Latched`（超 300ms）或 `Locked` -> 归位 `Idle`（下发修饰键 `Released`）。
    public mutating func onModifierTap(_ key: SessionModifierKey, nowMs: Int64) -> [KeyboardWireCommand] {
        let current = snapshot.state(for: key)
        switch current {
        case .idle:
            setState(key, .latched)
            lastLatchedMs[key] = nowMs
            return [.hidKey(hidUsage: key.hidUsage, pressed: true, modifiersMask: snapshot.activeBitmask)]

        case .latched:
            let prevMs = lastLatchedMs[key] ?? -10_000
            if nowMs - prevMs <= Self.doubleTapLockWindowMs {
                setState(key, .locked)
                return []
            } else {
                setState(key, .idle)
                return [.hidKey(hidUsage: key.hidUsage, pressed: false, modifiersMask: snapshot.activeBitmask)]
            }

        case .locked:
            setState(key, .idle)
            return [.hidKey(hidUsage: key.hidUsage, pressed: false, modifiersMask: snapshot.activeBitmask)]
        }
    }

    /// 敲击普通 HID 按键：携带当前激活修饰位发送按下与抬起，随后自动释放所有处于 `Latched` 态的单次修饰键。
    public mutating func onOrdinaryKeyTap(hidUsage: Int32, extraShift: Bool = false) -> [KeyboardWireCommand] {
        var commands: [KeyboardWireCommand] = []
        let needTempShift = extraShift && !snapshot.isShiftActive
        var mask = snapshot.activeBitmask
        if needTempShift {
            mask |= SessionModifierKey.shift.bitmask
            commands.append(.hidKey(hidUsage: SessionModifierKey.shift.hidUsage, pressed: true, modifiersMask: mask))
        }

        commands.append(.hidKey(hidUsage: hidUsage, pressed: true, modifiersMask: mask))
        commands.append(.hidKey(hidUsage: hidUsage, pressed: false, modifiersMask: mask))

        if needTempShift {
            let restoredMask = snapshot.activeBitmask
            commands.append(.hidKey(hidUsage: SessionModifierKey.shift.hidUsage, pressed: false, modifiersMask: restoredMask))
        }

        commands.append(contentsOf: consumeLatchedModifiers())
        return commands
    }

    /// 鼠标点击远端桌面后调用：使 `Ctrl + 左键`、`Shift + 左键` 单次组合点击完成后自动释放 `Latched` 修饰键。
    public mutating func onPointerClickCompleted() -> [KeyboardWireCommand] {
        consumeLatchedModifiers()
    }

    /// 触发一键组合胶囊（如 `Ctrl+C`、`Alt+Tab`）：先释放单次粘滞键防串键，再发送原子组合序列。
    public mutating func onChordTap(modifiers: [SessionModifierKey], hidUsage: Int32) -> [KeyboardWireCommand] {
        var commands = consumeLatchedModifiers()
        let usages = modifiers.map(\.hidUsage) + [hidUsage]
        commands.append(.keyCombo(hidUsages: usages))
        return commands
    }

    /// 失焦、退后台、打开抽屉、切观看模式或断线时调用：**清空全部本地粘滞状态并强制下发 `releaseAllModifiers`**。
    public mutating func forceReleaseAll() -> [KeyboardWireCommand] {
        snapshot = StickyModifierSnapshot()
        lastLatchedMs.removeAll()
        return [.releaseAllModifiers]
    }

    private mutating func consumeLatchedModifiers() -> [KeyboardWireCommand] {
        var releases: [KeyboardWireCommand] = []
        for key in SessionModifierKey.allCases where snapshot.state(for: key) == .latched {
            setState(key, .idle)
            releases.append(.hidKey(hidUsage: key.hidUsage, pressed: false, modifiersMask: snapshot.activeBitmask))
        }
        return releases
    }

    private mutating func setState(_ key: SessionModifierKey, _ newState: StickyKeyState) {
        switch key {
        case .ctrl: snapshot.ctrl = newState
        case .alt: snapshot.alt = newState
        case .win: snapshot.win = newState
        case .shift: snapshot.shift = newState
        }
    }
}

/// USB HID Usage Page `0x07` 标准键码真值表与可打印 ASCII 映射工具。
public enum HidKeyCatalog {
    public static let keyA: Int32 = 0x04
    public static let keyC: Int32 = 0x06
    public static let keyD: Int32 = 0x07
    public static let keyS: Int32 = 0x16
    public static let keyV: Int32 = 0x19
    public static let keyX: Int32 = 0x1B
    public static let keyZ: Int32 = 0x1D

    public static let enter: Int32 = 0x28
    public static let escape: Int32 = 0x29
    public static let backspace: Int32 = 0x2A
    public static let tab: Int32 = 0x2B
    public static let space: Int32 = 0x2C
    public static let capsLock: Int32 = 0x39

    public static let f1: Int32 = 0x3A
    public static let insert: Int32 = 0x49
    public static let home: Int32 = 0x4A
    public static let pageUp: Int32 = 0x4B
    public static let deleteForward: Int32 = 0x4C
    public static let end: Int32 = 0x4D
    public static let pageDown: Int32 = 0x4E
    public static let arrowRight: Int32 = 0x4F
    public static let arrowLeft: Int32 = 0x50
    public static let arrowDown: Int32 = 0x51
    public static let arrowUp: Int32 = 0x52

    /// 返回 `F1..F12` 的标准 USB HID 键码。
    public static func functionKey(_ number: Int) -> Int32 {
        let clamped = min(max(number, 1), 12)
        return f1 + Int32(clamped - 1)
    }

    /// 将单个美式键盘可打印 ASCII 字符映射为 `(hidUsage, withShift)`，非单键 ASCII（如中文字符）返回 `nil`。
    public static func resolveAsciiChar(_ ch: Character) -> (hidUsage: Int32, withShift: Bool)? {
        guard let ascii = ch.asciiValue else { return nil }
        switch ascii {
        case UInt8(ascii: "a")...UInt8(ascii: "z"):
            return (Int32(ascii - UInt8(ascii: "a")) + 0x04, false)
        case UInt8(ascii: "A")...UInt8(ascii: "Z"):
            return (Int32(ascii - UInt8(ascii: "A")) + 0x04, true)
        case UInt8(ascii: "1")...UInt8(ascii: "9"):
            return (Int32(ascii - UInt8(ascii: "1")) + 0x1E, false)
        case UInt8(ascii: "0"):
            return (0x27, false)
        case UInt8(ascii: "!"): return (0x1E, true)
        case UInt8(ascii: "@"): return (0x1F, true)
        case UInt8(ascii: "#"): return (0x20, true)
        case UInt8(ascii: "$"): return (0x21, true)
        case UInt8(ascii: "%"): return (0x22, true)
        case UInt8(ascii: "^"): return (0x23, true)
        case UInt8(ascii: "&"): return (0x24, true)
        case UInt8(ascii: "*"): return (0x25, true)
        case UInt8(ascii: "("): return (0x26, true)
        case UInt8(ascii: ")"): return (0x27, true)
        case UInt8(ascii: "\n"), UInt8(ascii: "\r"): return (enter, false)
        case UInt8(ascii: "\t"): return (tab, false)
        case UInt8(ascii: " "): return (space, false)
        case UInt8(ascii: "-"): return (0x2D, false)
        case UInt8(ascii: "_"): return (0x2D, true)
        case UInt8(ascii: "="): return (0x2E, false)
        case UInt8(ascii: "+"): return (0x2E, true)
        case UInt8(ascii: "["): return (0x2F, false)
        case UInt8(ascii: "{"): return (0x2F, true)
        case UInt8(ascii: "]"): return (0x30, false)
        case UInt8(ascii: "}"): return (0x30, true)
        case UInt8(ascii: "\\"): return (0x31, false)
        case UInt8(ascii: "|"): return (0x31, true)
        case UInt8(ascii: ";"): return (0x33, false)
        case UInt8(ascii: ":"): return (0x33, true)
        case UInt8(ascii: "'"): return (0x34, false)
        case UInt8(ascii: "\""): return (0x34, true)
        case UInt8(ascii: "`"): return (0x35, false)
        case UInt8(ascii: "~"): return (0x35, true)
        case UInt8(ascii: ","): return (0x36, false)
        case UInt8(ascii: "<"): return (0x36, true)
        case UInt8(ascii: "."): return (0x37, false)
        case UInt8(ascii: ">"): return (0x37, true)
        case UInt8(ascii: "/"): return (0x38, false)
        case UInt8(ascii: "?"): return (0x38, true)
        default:
            return nil
        }
    }
}
