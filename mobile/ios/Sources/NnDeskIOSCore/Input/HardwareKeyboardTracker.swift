// @author kongweiguang

import Foundation

/// 外接物理键盘（`GCKeyboard` / `UIPresses`）单次边沿事件的仲裁结果。
public enum HardwareKeyboardEventDecision: Equatable, Sendable {
    /// 拦截丢弃（如失焦/输入法打字期间的按下、未配对的幽灵抬起或已被新视图接管的旧回调）。
    case ignore
    /// 放行下发远端 HID 事件。
    case forward(hidUsage: Int32, pressed: Bool, modifiersMask: Int32, notifyExternalKeyboard: Bool)
}

/// 零 UIKit 依赖的外接妙控/蓝牙物理键盘按键跟踪与全局单例所有权仲裁器。
///
/// 根因保障：
/// 1. **非修饰普通键全量跟踪（`pressedHidUsages`）**：按下的普通键（`0x04...0xDF`）全部入集；
///    一旦失焦、打开工具抽屉、切入观看模式、切入 `systemIme` 或退后台，立即排空补发全部 `HID keyUp` 并联动 `releaseAllModifiers()`；
/// 2. **幽灵 `keyUp` 零放行**：当 `!isCanvasFirstResponderDesired`（如正在 `systemIme` 中文拼音或弹窗内输入）时，
///    仅对确实位于 `pressedHidUsages`（或已跟踪修饰键集）中的按键放行配对 `keyUp` 并移除，彻底阻断串视图误发；
/// 3. **`GCKeyboard.coalesced` 实例令牌守卫**：全局单例回调绑定视图 `UUID` 令牌，`dismantleUIView` 仅在令牌匹配自身时才允许置 `nil`，
///    防止 SwiftUI 先建新视图再拆旧视图时误清空新视图的物理键盘处理器。
public struct HardwareKeyboardTracker: Equatable, Sendable {
    public let ownerToken: UUID
    /// 当前已按下且尚未释放的非修饰普通键 USB HID Usage 集合（`0x04...0xDF`）。
    public private(set) var pressedHidUsages: Set<Int32> = []
    /// 当前已按下且尚未释放的物理修饰键 USB HID Usage 集合（`0xE0...0xE7`）。
    public private(set) var pressedModifierHidUsages: Set<Int32> = []

    public init(ownerToken: UUID = UUID()) {
        self.ownerToken = ownerToken
    }

    /// 判断是否为合法键盘 USB HID Usage（`0x04...0xE7`）。
    public static func isValidHidUsage(_ rawHid: Int32) -> Bool {
        (0x04...0xE7).contains(rawHid)
    }

    /// 判断是否为左右 `Ctrl / Shift / Alt / GUI` 修饰键（`0xE0...0xE7`）。
    public static func isModifierHidUsage(_ rawHid: Int32) -> Bool {
        (0xE0...0xE7).contains(rawHid)
    }

    /// 声明接管全局 `GCKeyboard.coalesced?.keyboardInput` 回调所有权。
    public static func claimOwnership(for token: UUID, activeOwnerToken: inout UUID?) {
        activeOwnerToken = token
    }

    /// 视图销毁时尝试归还全局 `GCKeyboard` 回调所有权；仅当当前活跃令牌等于自身时返回 `true`（允许置 `keyChangedHandler = nil`）。
    public static func releaseOwnershipIfMatching(token: UUID, activeOwnerToken: inout UUID?) -> Bool {
        guard activeOwnerToken == token else { return false }
        activeOwnerToken = nil
        return true
    }

    /// 仲裁一次物理按键按下/抬起事件。
    public mutating func handleKeyChanged(
        rawHid: Int32,
        pressed: Bool,
        modifiersMask: Int32,
        isCanvasFirstResponderDesired: Bool,
        interactionMode: SessionInteractionMode,
        activeOwnerToken: UUID? = nil
    ) -> HardwareKeyboardEventDecision {
        guard Self.isValidHidUsage(rawHid) else { return .ignore }
        if let activeOwnerToken, activeOwnerToken != ownerToken {
            return .ignore
        }

        let isModifier = Self.isModifierHidUsage(rawHid)
        if pressed {
            guard isCanvasFirstResponderDesired, interactionMode != .viewOnly else {
                return .ignore
            }
            if isModifier {
                pressedModifierHidUsages.insert(rawHid)
            } else {
                pressedHidUsages.insert(rawHid)
            }
            return .forward(
                hidUsage: rawHid,
                pressed: true,
                modifiersMask: modifiersMask,
                notifyExternalKeyboard: true
            )
        }

        // keyUp 分支：无论是失焦态（`!isCanvasFirstResponderDesired`）还是重获焦点态，
        // 严格只对本视图已记录按下的按键放行配对 keyUp，彻底拦截在其他输入框内按下后抬起的幽灵 keyUp。
        if isModifier {
            guard pressedModifierHidUsages.remove(rawHid) != nil else {
                return .ignore
            }
        } else {
            guard pressedHidUsages.remove(rawHid) != nil else {
                return .ignore
            }
        }
        let effectiveMask = isCanvasFirstResponderDesired ? modifiersMask : 0
        return .forward(
            hidUsage: rawHid,
            pressed: false,
            modifiersMask: effectiveMask,
            notifyExternalKeyboard: false
        )
    }

    /// 失焦、打开抽屉、切观看模式、切 `systemIme` 或退后台时排空全部已跟踪按键，返回需补发的普通键 `HID keyUp` 升序列表。
    public mutating func drainTrackedOrdinaryKeyUps() -> [Int32] {
        let pendingOrdinary = pressedHidUsages.sorted()
        pressedHidUsages.removeAll()
        pressedModifierHidUsages.removeAll()
        return pendingOrdinary
    }

    /// 当前是否存在任何尚未释放的物理普通键或修饰键。
    public var hasTrackedPressedKeys: Bool {
        !pressedHidUsages.isEmpty || !pressedModifierHidUsages.isEmpty
    }
}
