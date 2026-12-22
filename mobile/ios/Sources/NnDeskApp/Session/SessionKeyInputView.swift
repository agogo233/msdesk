// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import SwiftUI
import UIKit

/// 远控会话专用 UIKit 零双发键盘与中文输入法响应器（`UIControl: UIKeyInput, UITextInput`）。
///
/// 设计原因与根因保障：
/// 1. **空行退格永不吞键**：`hasText` 恒返回 `true` 且内部维护单字符前导哨兵位，彻底杜绝 iOS 系统软键盘在空缓冲下置灰或吞掉 `Backspace`；
/// 2. **中文拼音组词零提前发包**：`setMarkedText` 仅更新本地组词浮窗回调 `onMarkedTextChanged`，绝不向远端主机发送半截拼音字母；
/// 3. **选词上屏与回车原样上屏零双发**：`insertText` 先清空 `markedBuffer` 再单次提交上屏文本；若用户按回车直接确认拼音串触发 `unmarkText`，则仅在 `markedBuffer` 尚未消费时单次提交；
/// 4. **外接物理键盘直通 USB HID `0x07`**：在非拼音组词态下，`pressesBegan` / `pressesEnded` 直接提取 `UIKeyboardHIDUsage` 转发按下/抬起边沿并抑制 `insertText` 回显重发。
@MainActor
public final class SessionKeyInputControl: UIControl, UIKeyInput, UITextInput {
    // MARK: - UITextInputTraits 零自动纠错配置
    public var autocapitalizationType: UITextAutocapitalizationType = .none
    public var autocorrectionType: UITextAutocorrectionType = .no
    public var spellCheckingType: UITextSpellCheckingType = .no
    public var smartQuotesType: UITextSmartQuotesType = .no
    public var smartDashesType: UITextSmartDashesType = .no
    public var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    public var keyboardType: UIKeyboardType = .default
    public var keyboardAppearance: UIKeyboardAppearance = .dark
    public var returnKeyType: UIReturnKeyType = .default
    public var enablesReturnKeyAutomatically: Bool = false
    private var _secureTextEntry: Bool = false
    public var isSecureTextEntry: Bool {
        @objc(isSecureTextEntry) get { _secureTextEntry }
        @objc(setSecureTextEntry:) set { _secureTextEntry = newValue }
    }

    // MARK: - UITextInput 协议属性
    public weak var inputDelegate: (any UITextInputDelegate)?
    public lazy var tokenizer: any UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    public var markedTextStyle: [NSAttributedString.Key: Any]?

    /// 标记 SwiftUI 上层是否期望该响应器持有第一响应者焦点（解决首次挂载 `window == nil` 竞态）。
    public var isFirstResponderDesired: Bool = false

    // MARK: - 业务回调闭包
    public var onCommitText: ((String) -> Void)?
    public var onMarkedTextChanged: ((String?) -> Void)?
    public var onBackspace: (() -> Void)?
    public var onReturnKey: (() -> Void)?
    public var onTabKey: (() -> Void)?
    public var onHardwareHidKey: ((Int32, Bool, Int32) -> Void)?
    public var onFocusStateChanged: ((Bool) -> Void)?

    private static let sentinelPrefix: String = " "
    static let hardwareEchoSuppressWindowSec: TimeInterval = 0.065

    var markedBuffer: String?
    private var markedSelectedRange: NSRange = NSRange(location: 0, length: 0)
    var pressedHardwareUsages: Set<Int32> = []
    var lastHardwareEchoText: String?
    var lastHardwareEchoTimestamp: TimeInterval = 0

    public override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = NnDeskPalette.uiClear
        isOpaque = false
        isAccessibilityElement = true
        accessibilityLabel = "远控键盘输入响应器"
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("SessionKeyInputControl 仅支持纯代码构建")
    }

    public override var canBecomeFirstResponder: Bool {
        true
    }

    /// 首次从隐藏态挂载进视图树完成附着窗口时，若上层期望持焦则立即在主队列唤起系统软键盘。
    public override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil, isFirstResponderDesired, !isFirstResponder else { return }
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.window != nil, self.isFirstResponderDesired, !self.isFirstResponder else { return }
                _ = self.becomeFirstResponder()
            }
        }
    }

    /// 恒返回 `true`，确保系统软键盘在远端输入框为空缓冲时仍随时允许敲击退格键。
    public var hasText: Bool {
        true
    }

    public override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok {
            onFocusStateChanged?(true)
        }
        return ok
    }

    public override func resignFirstResponder() -> Bool {
        releaseTrackedHardwareKeys()
        clearMarkedCompositionSilently()
        let ok = super.resignFirstResponder()
        if ok {
            onFocusStateChanged?(false)
        }
        return ok
    }

    // MARK: - UIKeyInput 核心实现

    /// 处理最终确认上屏的文本（拼音选词、英文单键、语音转文字或第三方输入法提交）。
    public func insertText(_ text: String) {
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)

        guard !text.isEmpty else { return }
        if shouldSuppressHardwareEcho(for: text) {
            return
        }
        routeCommittedString(text)
    }

    /// 处理退格：若当前正处于拼音预编辑组词态，成对通知 `inputDelegate` 并回退组词字符；否则立即向远端发送 `Backspace` HID。
    public func deleteBackward() {
        if var composing = markedBuffer, !composing.isEmpty {
            inputDelegate?.textWillChange(self)
            composing.removeLast()
            let nextMarked = composing.isEmpty ? nil : composing
            markedBuffer = nextMarked
            let utf16Len = nextMarked?.utf16.count ?? 0
            markedSelectedRange = NSRange(location: utf16Len, length: 0)
            inputDelegate?.textDidChange(self)
            onMarkedTextChanged?(nextMarked)
            return
        }
        onBackspace?()
    }

    // MARK: - UITextInput 拼音组词（Marked Text）与范围管理

    private var virtualDocumentText: String {
        Self.sentinelPrefix + (markedBuffer ?? "")
    }

    public var beginningOfDocument: UITextPosition {
        SessionTextPosition(offset: 0)
    }

    public var endOfDocument: UITextPosition {
        SessionTextPosition(offset: virtualDocumentText.utf16.count)
    }

    public var markedTextRange: UITextRange? {
        guard let markedBuffer, !markedBuffer.isEmpty else { return nil }
        return SessionTextRange(startOffset: 1, endOffset: 1 + markedBuffer.utf16.count)
    }

    public var selectedTextRange: UITextRange? {
        get {
            guard let markedBuffer, !markedBuffer.isEmpty else {
                return SessionTextRange(startOffset: 1, endOffset: 1)
            }
            let maxLen = markedBuffer.utf16.count
            let loc = min(max(0, markedSelectedRange.location), maxLen)
            let len = min(max(0, markedSelectedRange.length), maxLen - loc)
            return SessionTextRange(startOffset: 1 + loc, endOffset: 1 + loc + len)
        }
        set {
            guard let range = newValue as? SessionTextRange,
                  let markedBuffer,
                  !markedBuffer.isEmpty
            else {
                markedSelectedRange = NSRange(location: 0, length: 0)
                return
            }
            let maxLen = markedBuffer.utf16.count
            let start = min(max(0, range.startOffset - 1), maxLen)
            let end = min(max(start, range.endOffset - 1), maxLen)
            markedSelectedRange = NSRange(location: start, length: end - start)
        }
    }

    /// 拼音预编辑更新：仅刷新本地组词预览胶囊，绝不提前向远端发送未确认的拼音字母。
    public func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        let normalized = (markedText?.isEmpty == false) ? markedText : nil
        markedBuffer = normalized
        markedSelectedRange = selectedRange
        onMarkedTextChanged?(normalized)
    }

    /// 当用户在拼音输入态按回车直接将原始英文字母串上屏时，UIKit 调用 `unmarkText()` 确认组词。
    public func unmarkText() {
        let pending = markedBuffer
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)
        if let pending, !pending.isEmpty {
            routeCommittedString(pending)
        }
    }

    public func text(in range: UITextRange) -> String? {
        guard let r = range as? SessionTextRange else { return nil }
        let doc = virtualDocumentText as NSString
        let lo = min(max(0, r.startOffset), doc.length)
        let hi = min(max(lo, r.endOffset), doc.length)
        return doc.substring(with: NSRange(location: lo, length: hi - lo))
    }

    /// 兼容滑行输入（QuickPath）、听写与第三方输入法的区间替换提交。
    public func replace(_ range: UITextRange, withText text: String) {
        if text.isEmpty {
            deleteBackward()
            return
        }
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)
        routeCommittedString(text)
    }

    public func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition) -> UITextRange? {
        guard let start = fromPosition as? SessionTextPosition,
              let end = toPosition as? SessionTextPosition
        else {
            return nil
        }
        return SessionTextRange(startOffset: start.offset, endOffset: end.offset)
    }

    public func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
        guard let pos = position as? SessionTextPosition else { return nil }
        let target = pos.offset + offset
        let maxOffset = virtualDocumentText.utf16.count
        guard target >= 0, target <= maxOffset else { return nil }
        return SessionTextPosition(offset: target)
    }

    public func position(
        from position: UITextPosition,
        in direction: UITextLayoutDirection,
        offset: Int
    ) -> UITextPosition? {
        let signed = (direction == .left || direction == .up) ? -offset : offset
        return self.position(from: position, offset: signed)
    }

    public func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
        let lhs = (position as? SessionTextPosition)?.offset ?? 0
        let rhs = (other as? SessionTextPosition)?.offset ?? 0
        if lhs < rhs { return .orderedAscending }
        if lhs > rhs { return .orderedDescending }
        return .orderedSame
    }

    public func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
        let lhs = (from as? SessionTextPosition)?.offset ?? 0
        let rhs = (toPosition as? SessionTextPosition)?.offset ?? 0
        return rhs - lhs
    }

    public func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        guard let r = range as? SessionTextRange else { return nil }
        switch direction {
        case .left, .up:
            return SessionTextPosition(offset: r.startOffset)
        case .right, .down:
            return SessionTextPosition(offset: r.endOffset)
        @unknown default:
            return SessionTextPosition(offset: r.endOffset)
        }
    }

    public func characterRange(
        byExtending position: UITextPosition,
        in direction: UITextLayoutDirection
    ) -> UITextRange? {
        guard let pos = position as? SessionTextPosition else { return nil }
        switch direction {
        case .left, .up:
            return SessionTextRange(startOffset: max(0, pos.offset - 1), endOffset: pos.offset)
        case .right, .down:
            let limit = virtualDocumentText.utf16.count
            return SessionTextRange(startOffset: pos.offset, endOffset: min(limit, pos.offset + 1))
        @unknown default:
            return SessionTextRange(startOffset: pos.offset, endOffset: pos.offset)
        }
    }

    public func baseWritingDirection(
        for position: UITextPosition,
        in direction: UITextStorageDirection
    ) -> NSWritingDirection {
        .leftToRight
    }

    public func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

    public func firstRect(for range: UITextRange) -> CGRect {
        caretRect(for: range.end)
    }

    public func caretRect(for position: UITextPosition) -> CGRect {
        CGRect(x: bounds.midX, y: 0, width: 2, height: max(bounds.height, 24))
    }

    public func selectionRects(for range: UITextRange) -> [UITextSelectionRect] {
        []
    }

    public func closestPosition(to point: CGPoint) -> UITextPosition? {
        endOfDocument
    }

    public func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
        range.end
    }

    public func characterRange(at point: CGPoint) -> UITextRange? {
        SessionTextRange(startOffset: 1, endOffset: 1)
    }

    // MARK: - 内部路由与防重发辅助（外接物理键盘按键分流扩展见 `SessionHardwareKeyboardSupport.swift`）

    private func routeCommittedString(_ text: String) {
        if text == "\n" || text == "\r" {
            onReturnKey?()
        } else if text == "\t" {
            onTabKey?()
        } else {
            onCommitText?(text)
        }
    }

    private func shouldSuppressHardwareEcho(for text: String) -> Bool {
        guard let echoed = lastHardwareEchoText, !echoed.isEmpty else { return false }
        let elapsed = ProcessInfo.processInfo.systemUptime - lastHardwareEchoTimestamp
        if elapsed <= Self.hardwareEchoSuppressWindowSec && echoed == text {
            lastHardwareEchoText = nil
            return true
        }
        return false
    }

    /// 失焦或中断时无条件补发所有按住的物理按键抬起事件，严守零卡键铁律。
    public func releaseTrackedHardwareKeys() {
        guard !pressedHardwareUsages.isEmpty else { return }
        let usages = pressedHardwareUsages
        pressedHardwareUsages.removeAll()
        for usage in usages {
            onHardwareHidKey?(usage, false, 0)
        }
    }

    /// 外部切换键盘模式时静默清空未提交拼音预览。
    public func clearMarkedCompositionSilently() {
        guard markedBuffer != nil else { return }
        inputDelegate?.textWillChange(self)
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        inputDelegate?.textDidChange(self)
        onMarkedTextChanged?(nil)
    }

    /// 将 `UIKeyModifierFlags` 映射为与协议 `ModifierFlags` 一致的 4 位掩码（`Shift=1, Ctrl=2, Alt=4, Meta=8`）。
    public static func modifierBitmask(from flags: UIKeyModifierFlags) -> Int32 {
        var mask: Int32 = 0
        if flags.contains(.shift) { mask |= 1 << 0 }
        if flags.contains(.control) { mask |= 1 << 1 }
        if flags.contains(.alternate) { mask |= 1 << 2 }
        if flags.contains(.command) { mask |= 1 << 3 }
        return mask
    }
}

/// 包装 `SessionKeyInputControl` 的 SwiftUI 桥接视图。
@MainActor
public struct SessionKeyInputView: UIViewRepresentable {
    public let isFirstResponderDesired: Bool
    public let isDarkAppearance: Bool
    public let onCommitText: (String) -> Void
    public let onMarkedTextChanged: (String?) -> Void
    public let onBackspace: () -> Void
    public let onReturnKey: () -> Void
    public let onTabKey: () -> Void
    public let onHardwareHidKey: (Int32, Bool, Int32) -> Void
    public let onFocusStateChanged: (Bool) -> Void

    public init(
        isFirstResponderDesired: Bool,
        isDarkAppearance: Bool = true,
        onCommitText: @escaping (String) -> Void,
        onMarkedTextChanged: @escaping (String?) -> Void,
        onBackspace: @escaping () -> Void,
        onReturnKey: @escaping () -> Void,
        onTabKey: @escaping () -> Void,
        onHardwareHidKey: @escaping (Int32, Bool, Int32) -> Void,
        onFocusStateChanged: @escaping (Bool) -> Void = { _ in }
    ) {
        self.isFirstResponderDesired = isFirstResponderDesired
        self.isDarkAppearance = isDarkAppearance
        self.onCommitText = onCommitText
        self.onMarkedTextChanged = onMarkedTextChanged
        self.onBackspace = onBackspace
        self.onReturnKey = onReturnKey
        self.onTabKey = onTabKey
        self.onHardwareHidKey = onHardwareHidKey
        self.onFocusStateChanged = onFocusStateChanged
    }

    public func makeUIView(context: Context) -> SessionKeyInputControl {
        let control = SessionKeyInputControl(frame: .zero)
        control.keyboardAppearance = isDarkAppearance ? .dark : .light
        control.isFirstResponderDesired = isFirstResponderDesired
        bindCallbacks(to: control)
        return control
    }

    public func updateUIView(_ uiView: SessionKeyInputControl, context: Context) {
        uiView.keyboardAppearance = isDarkAppearance ? .dark : .light
        uiView.isFirstResponderDesired = isFirstResponderDesired
        bindCallbacks(to: uiView)

        if isFirstResponderDesired && !uiView.isFirstResponder {
            DispatchQueue.main.async { [weak uiView] in
                MainActor.assumeIsolated {
                    guard let uiView, uiView.window != nil, uiView.isFirstResponderDesired, !uiView.isFirstResponder else { return }
                    _ = uiView.becomeFirstResponder()
                }
            }
        } else if !isFirstResponderDesired && uiView.isFirstResponder {
            DispatchQueue.main.async { [weak uiView] in
                MainActor.assumeIsolated {
                    guard let uiView, !uiView.isFirstResponderDesired, uiView.isFirstResponder else { return }
                    _ = uiView.resignFirstResponder()
                }
            }
        }
    }

    public static func dismantleUIView(_ uiView: SessionKeyInputControl, coordinator: ()) {
        uiView.releaseTrackedHardwareKeys()
        uiView.clearMarkedCompositionSilently()
        if uiView.isFirstResponder {
            _ = uiView.resignFirstResponder()
        }
    }

    private func bindCallbacks(to control: SessionKeyInputControl) {
        control.onCommitText = onCommitText
        control.onMarkedTextChanged = onMarkedTextChanged
        control.onBackspace = onBackspace
        control.onReturnKey = onReturnKey
        control.onTabKey = onTabKey
        control.onHardwareHidKey = onHardwareHidKey
        control.onFocusStateChanged = onFocusStateChanged
    }
}
#endif
