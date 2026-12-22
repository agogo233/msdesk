// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 远程终端专用 UIKit 零双发 `UITextInput` 响应器（同时支撑系统中文输入法组词与外接硬件键盘 VT 序列直发）。
///
/// 设计原因与约束：
/// - 终端命令行极其敏感：任何系统自动大写、自动句号、智能引号或双发字符都会直接破坏 Shell 命令执行；
/// - `hasText` 恒为 `true` 确保空命令行敲退格仍能向远端 PTY 发送 `0x7F`（删除 Shell 自身行缓冲或触发响铃）；
/// - `setMarkedText` 仅在终端左下角渲染中文组词预览浮窗，待 `insertText` / `unmarkText` 确认后精确单次写入 PTY；
/// - 外接物理键盘（Magic Keyboard / 蓝牙键盘）方向键、功能键、`Ctrl+字母` 通过 `pressesBegan` 直接编码为标准 VT/xterm 字节流。
@MainActor
public final class TerminalKeyInputControl: UIControl, UIKeyInput, UITextInput {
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

    public weak var inputDelegate: (any UITextInputDelegate)?
    public lazy var tokenizer: any UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    public var markedTextStyle: [NSAttributedString.Key: Any]?
    public var isFirstResponderDesired: Bool = false
    /// 是否处于终端 Alternate Screen 应用光标模式（`vim` / `tmux` / `htop` 下方向键发送 `ESC O A..D`）。
    public var appCursorMode: Bool = false

    public var onCommitText: ((String) -> Void)?
    public var onMarkedTextChanged: ((String?) -> Void)?
    public var onBackspace: (() -> Void)?
    public var onSendRawBytes: ((Data) -> Void)?
    public var onFocusStateChanged: ((Bool) -> Void)?

    private static let sentinelPrefix: String = " "
    private static let hardwareSuppressWindowSec: TimeInterval = 0.065

    private var markedBuffer: String?
    private var markedSelectedRange: NSRange = NSRange(location: 0, length: 0)
    private var lastHardwareEcho: String?
    private var lastHardwareTimestamp: TimeInterval = 0

    public override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = NnDeskPalette.uiClear
        isOpaque = false
        isAccessibilityElement = true
        accessibilityLabel = "远程终端输入响应器"
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("TerminalKeyInputControl 仅支持纯代码构建")
    }

    public override var canBecomeFirstResponder: Bool { true }
    public var hasText: Bool { true }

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

    public override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok {
            onFocusStateChanged?(true)
        }
        return ok
    }

    public override func resignFirstResponder() -> Bool {
        clearMarkedCompositionSilently()
        let ok = super.resignFirstResponder()
        if ok {
            onFocusStateChanged?(false)
        }
        return ok
    }

    // MARK: - UIKeyInput

    public func insertText(_ text: String) {
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)

        guard !text.isEmpty else { return }
        if shouldSuppressHardwareEcho(for: text) {
            return
        }
        commitNormalizedText(text)
    }

    public func deleteBackward() {
        if var composing = markedBuffer, !composing.isEmpty {
            inputDelegate?.textWillChange(self)
            composing.removeLast()
            let nextMarked = composing.isEmpty ? nil : composing
            markedBuffer = nextMarked
            let len = nextMarked?.utf16.count ?? 0
            markedSelectedRange = NSRange(location: len, length: 0)
            inputDelegate?.textDidChange(self)
            onMarkedTextChanged?(nextMarked)
            return
        }
        onBackspace?()
    }

    // MARK: - UITextInput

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

    public func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        let normalized = (markedText?.isEmpty == false) ? markedText : nil
        markedBuffer = normalized
        markedSelectedRange = selectedRange
        onMarkedTextChanged?(normalized)
    }

    public func unmarkText() {
        let pending = markedBuffer
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)
        if let pending, !pending.isEmpty {
            commitNormalizedText(pending)
        }
    }

    public func text(in range: UITextRange) -> String? {
        guard let r = range as? SessionTextRange else { return nil }
        let doc = virtualDocumentText as NSString
        let lo = min(max(0, r.startOffset), doc.length)
        let hi = min(max(lo, r.endOffset), doc.length)
        return doc.substring(with: NSRange(location: lo, length: hi - lo))
    }

    public func replace(_ range: UITextRange, withText text: String) {
        if text.isEmpty {
            deleteBackward()
            return
        }
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        onMarkedTextChanged?(nil)
        commitNormalizedText(text)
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
        let limit = virtualDocumentText.utf16.count
        guard target >= 0, target <= limit else { return nil }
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
        CGRect(x: 12, y: max(0, bounds.height - 28), width: 2, height: 20)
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

    // MARK: - 外接物理键盘 VT100 / xterm 直发

    public override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if let markedBuffer, !markedBuffer.isEmpty {
            super.pressesBegan(presses, with: event)
            return
        }

        var unhandled: Set<UIPress> = []
        for press in presses {
            guard let key = press.key else {
                unhandled.insert(press)
                continue
            }
            if let vtBytes = Self.encodeHardwareTerminalPress(key: key, appCursorMode: appCursorMode) {
                if !key.characters.isEmpty {
                    lastHardwareEcho = key.characters
                    lastHardwareTimestamp = ProcessInfo.processInfo.systemUptime
                }
                onSendRawBytes?(vtBytes)
            } else {
                unhandled.insert(press)
            }
        }
        if !unhandled.isEmpty {
            super.pressesBegan(unhandled, with: event)
        }
    }

    /// 将物理按键编码为精确终端控制序列；复用 `TerminalGeekKeyboardCatalog` 统一支持 Alternate Screen (`appCursorMode`) 与 `Ctrl/Alt/Shift + 方向键`。
    private static func encodeHardwareTerminalPress(key: UIKey, appCursorMode: Bool) -> Data? {
        let flags = key.modifierFlags
        let hasCtrl = flags.contains(.control)
        let hasAlt = flags.contains(.alternate)
        let hasShift = flags.contains(.shift)

        let mappedSpecial: String? = switch key.keyCode {
        case .keyboardEscape: "escape"
        case .keyboardTab: "tab"
        case .keyboardReturnOrEnter, .keypadEnter: "enter"
        case .keyboardDeleteOrBackspace: "backspace"
        case .keyboardUpArrow: "arrow_up"
        case .keyboardDownArrow: "arrow_down"
        case .keyboardRightArrow: "arrow_right"
        case .keyboardLeftArrow: "arrow_left"
        default: nil
        }
        if let specialName = mappedSpecial {
            let encoded = TerminalGeekKeyboardCatalog.encodeSpecialOrModifiedKey(
                specialKeyName: specialName,
                ctrl: hasCtrl,
                alt: hasAlt,
                shift: hasShift,
                appCursorMode: appCursorMode
            )
            return encoded.isEmpty ? nil : encoded
        }
        switch key.keyCode {
        case .keyboardDeleteForward: return Data([0x1B, 0x5B, 0x33, 0x7E])
        case .keyboardHome: return Data([0x1B, 0x5B, 0x48])
        case .keyboardEnd: return Data([0x1B, 0x5B, 0x46])
        case .keyboardPageUp: return Data([0x1B, 0x5B, 0x35, 0x7E])
        case .keyboardPageDown: return Data([0x1B, 0x5B, 0x36, 0x7E])
        default: break
        }

        let baseChars = key.charactersIgnoringModifiers
        if hasCtrl, let scalar = baseChars.unicodeScalars.first, scalar.isASCII {
            let encoded = TerminalGeekKeyboardCatalog.encodeSpecialOrModifiedKey(
                unicodeChar: Character(scalar),
                ctrl: true,
                alt: hasAlt,
                shift: hasShift,
                appCursorMode: appCursorMode
            )
            return encoded.isEmpty ? nil : encoded
        }
        if hasAlt, !baseChars.isEmpty {
            var out = Data([0x1B])
            out.append(contentsOf: key.characters.utf8)
            return out
        }
        return nil
    }

    private func commitNormalizedText(_ text: String) {
        if text == "\n" {
            onSendRawBytes?(Data([0x0D]))
        } else {
            onCommitText?(text)
        }
    }

    private func shouldSuppressHardwareEcho(for text: String) -> Bool {
        guard let echoed = lastHardwareEcho, !echoed.isEmpty else { return false }
        let elapsed = ProcessInfo.processInfo.systemUptime - lastHardwareTimestamp
        if elapsed <= Self.hardwareSuppressWindowSec && echoed == text {
            lastHardwareEcho = nil
            return true
        }
        return false
    }

    public func clearMarkedCompositionSilently() {
        guard markedBuffer != nil else { return }
        inputDelegate?.textWillChange(self)
        markedBuffer = nil
        markedSelectedRange = NSRange(location: 0, length: 0)
        inputDelegate?.textDidChange(self)
        onMarkedTextChanged?(nil)
    }
}

/// 包装 `TerminalKeyInputControl` 的 SwiftUI 桥接组件。
@MainActor
public struct TerminalKeyInputView: UIViewRepresentable {
    public let isFirstResponderDesired: Bool
    public let isDarkAppearance: Bool
    public let appCursorMode: Bool
    public let onCommitText: (String) -> Void
    public let onMarkedTextChanged: (String?) -> Void
    public let onBackspace: () -> Void
    public let onSendRawBytes: (Data) -> Void
    public let onFocusStateChanged: (Bool) -> Void

    public init(
        isFirstResponderDesired: Bool, isDarkAppearance: Bool = true, appCursorMode: Bool = false,
        onCommitText: @escaping (String) -> Void, onMarkedTextChanged: @escaping (String?) -> Void,
        onBackspace: @escaping () -> Void, onSendRawBytes: @escaping (Data) -> Void,
        onFocusStateChanged: @escaping (Bool) -> Void = { _ in }
    ) {
        self.isFirstResponderDesired = isFirstResponderDesired; self.isDarkAppearance = isDarkAppearance
        self.appCursorMode = appCursorMode
        self.onCommitText = onCommitText; self.onMarkedTextChanged = onMarkedTextChanged
        self.onBackspace = onBackspace; self.onSendRawBytes = onSendRawBytes
        self.onFocusStateChanged = onFocusStateChanged
    }

    public func makeUIView(context: Context) -> TerminalKeyInputControl {
        let control = TerminalKeyInputControl(frame: .zero)
        control.keyboardAppearance = isDarkAppearance ? .dark : .light
        control.isFirstResponderDesired = isFirstResponderDesired
        control.appCursorMode = appCursorMode
        bindCallbacks(to: control)
        return control
    }

    public func updateUIView(_ uiView: TerminalKeyInputControl, context: Context) {
        uiView.keyboardAppearance = isDarkAppearance ? .dark : .light
        uiView.isFirstResponderDesired = isFirstResponderDesired
        uiView.appCursorMode = appCursorMode
        bindCallbacks(to: uiView)

        if isFirstResponderDesired != uiView.isFirstResponder {
            DispatchQueue.main.async { [weak uiView] in
                MainActor.assumeIsolated {
                    guard let uiView else { return }
                    if uiView.isFirstResponderDesired, uiView.window != nil, !uiView.isFirstResponder {
                        _ = uiView.becomeFirstResponder()
                    } else if !uiView.isFirstResponderDesired, uiView.isFirstResponder {
                        _ = uiView.resignFirstResponder()
                    }
                }
            }
        }
    }

    public static func dismantleUIView(_ uiView: TerminalKeyInputControl, coordinator: ()) {
        uiView.clearMarkedCompositionSilently()
        if uiView.isFirstResponder {
            _ = uiView.resignFirstResponder()
        }
    }

    private func bindCallbacks(to control: TerminalKeyInputControl) {
        control.onCommitText = onCommitText
        control.onMarkedTextChanged = onMarkedTextChanged
        control.onBackspace = onBackspace
        control.onSendRawBytes = onSendRawBytes
        control.onFocusStateChanged = onFocusStateChanged
    }
}
#endif
