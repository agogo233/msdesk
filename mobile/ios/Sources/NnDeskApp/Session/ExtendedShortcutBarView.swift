// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 系统输入法（`systemIme`）顶缘吸附 `42pt` 扩展组合键快捷栏与 `SessionKeyInputView` 零双发宿主（`ExtendedShortcutBarView`）：
/// - 左侧横向滚动承载 `Esc, Tab`、`Ctrl, Alt, Win(Cmd), Shift` 三态粘滞键、方向/删除/回车、`Ctrl+C/V/X/Z/A`、`Alt+Tab` 与 `F1..F12`；
/// - 右侧实心分隔固定放置 `[PC 键盘]` 一键切回内置全键盘与 `[收起 ⌄]` 按钮；
/// - 上方按需浮现中文拼音组词（`imeMarkedText`）预览胶囊，确认选词前绝不提前发包。
@MainActor
public struct ExtendedShortcutBarView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: RemoteSessionStore
    public let safeAreaInsets: EdgeInsets

    @State private var hasAcquiredResponderOnce: Bool = false

    public init(
        store: RemoteSessionStore,
        safeAreaInsets: EdgeInsets
    ) {
        self.store = store
        self.safeAreaInsets = safeAreaInsets
    }

    private var isMacRemote: Bool {
        store.snapshot.remoteOs.isMacOS
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let marked = store.imeMarkedText, !marked.isEmpty {
                markedPreviewPill(text: marked)
                    .padding(.leading, max(safeAreaInsets.leading + 8, 10))
            }

            ZStack(alignment: .topLeading) {
                // 1×1pt 极低不透明度挂载 UIKit UITextInput 响应器，保证系统输入法稳定聚焦且零视觉干扰
                SessionKeyInputView(
                    isFirstResponderDesired: store.keyboardMode == .systemIme,
                    isDarkAppearance: true,
                    onCommitText: { text in
                        store.commitImeText(text)
                    },
                    onMarkedTextChanged: { marked in
                        store.setImeMarkedText(marked)
                    },
                    onBackspace: {
                        store.sendBackspaceKey()
                    },
                    onReturnKey: {
                        store.tapShortcutCombo([HidKeyCatalog.enter])
                    },
                    onTabKey: {
                        store.tapShortcutCombo([HidKeyCatalog.tab])
                    },
                    onHardwareHidKey: { hid, pressed, modMask in
                        store.sendHardwareHidKey(hidUsage: hid, pressed: pressed, modifiersMask: modMask)
                    },
                    onFocusStateChanged: { focused in
                        if focused {
                            hasAcquiredResponderOnce = true
                        } else if hasAcquiredResponderOnce && store.keyboardMode == .systemIme {
                            // 用户通过系统键盘右下角收起按钮关闭软键盘时同步归位隐藏模式
                            hasAcquiredResponderOnce = false
                            store.releaseAllModifiersAndLocks()
                            store.setKeyboardMode(.hidden)
                        }
                    }
                )
                .frame(width: 2, height: 2)
                .opacity(0.015)

                shortcutBarRow
            }
        }
        .onDisappear {
            hasAcquiredResponderOnce = false
        }
    }

    private func markedPreviewPill(text: String) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)
        return HStack(spacing: 6) {
            Text("拼音")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(colors.accent)
            Text(text)
                .font(.system(size: CGFloat(metrics.monoSm), weight: .medium, design: .monospaced))
                .foregroundStyle(colors.hudForeground)
                .lineLimit(1)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(shape.fill(colors.hudSurface))
        .overlay(shape.strokeBorder(colors.accent, lineWidth: CGFloat(metrics.hairline)))
    }

    private var shortcutBarRow: some View {
        let primaryMod: SessionModifierKey = isMacRemote ? .win : .ctrl
        let chordPrefix = isMacRemote ? "Cmd+" : "Ctrl+"
        let btnShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)

        return HStack(spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    shortcutKeyChip("Esc") {
                        store.tapShortcutCombo([HidKeyCatalog.escape])
                    }
                    shortcutKeyChip("Tab") {
                        store.tapShortcutCombo([HidKeyCatalog.tab])
                    }

                    barDivider

                    ForEach(SessionModifierKey.allCases, id: \.rawValue) { mod in
                        let state = store.stickyModifiers.state(for: mod)
                        stickyModifierChip(label: mod.label(isMacOS: isMacRemote), state: state) {
                            store.tapModifier(mod)
                        }
                    }

                    barDivider

                    shortcutKeyChip("↑") { store.tapShortcutCombo([HidKeyCatalog.arrowUp]) }
                    shortcutKeyChip("↓") { store.tapShortcutCombo([HidKeyCatalog.arrowDown]) }
                    shortcutKeyChip("←") { store.tapShortcutCombo([HidKeyCatalog.arrowLeft]) }
                    shortcutKeyChip("→") { store.tapShortcutCombo([HidKeyCatalog.arrowRight]) }
                    shortcutKeyChip("Del") { store.tapShortcutCombo([HidKeyCatalog.deleteForward]) }
                    shortcutKeyChip("Enter") { store.tapShortcutCombo([HidKeyCatalog.enter]) }

                    barDivider

                    shortcutKeyChip("\(chordPrefix)C") {
                        store.tapShortcutCombo([primaryMod.hidUsage, HidKeyCatalog.keyC])
                    }
                    shortcutKeyChip("\(chordPrefix)V") {
                        store.tapShortcutCombo([primaryMod.hidUsage, HidKeyCatalog.keyV])
                    }
                    shortcutKeyChip("\(chordPrefix)X") {
                        store.tapShortcutCombo([primaryMod.hidUsage, HidKeyCatalog.keyX])
                    }
                    shortcutKeyChip("\(chordPrefix)Z") {
                        store.tapShortcutCombo([primaryMod.hidUsage, HidKeyCatalog.keyZ])
                    }
                    shortcutKeyChip("\(chordPrefix)A") {
                        store.tapShortcutCombo([primaryMod.hidUsage, HidKeyCatalog.keyA])
                    }
                    shortcutKeyChip("Alt+Tab") {
                        store.tapShortcutCombo([SessionModifierKey.alt.hidUsage, HidKeyCatalog.tab])
                    }

                    barDivider

                    ForEach(1...12, id: \.self) { fn in
                        shortcutKeyChip("F\(fn)") {
                            store.tapShortcutCombo([HidKeyCatalog.functionKey(fn)])
                        }
                    }
                }
                .padding(.vertical, 4)
                .padding(.horizontal, 2)
            }
            .clipped()

            barDivider

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                hasAcquiredResponderOnce = false
                store.setKeyboardMode(.builtinPc)
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "keyboard")
                        .font(.system(size: 13, weight: .semibold))
                    Text("PC 键盘")
                        .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                        .lineLimit(1)
                }
                .foregroundStyle(colors.hudForeground)
                .padding(.horizontal, 9)
                .frame(height: CGFloat(metrics.shortcutKeyVisualHeight))
                .background(btnShape.fill(colors.accentSoft))
                .overlay(btnShape.strokeBorder(colors.accent.opacity(0.65), lineWidth: CGFloat(metrics.hairline)))
                .frame(minHeight: 38)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("切回内置 PC 全键盘")

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                hasAcquiredResponderOnce = false
                store.releaseAllModifiersAndLocks()
                store.setKeyboardMode(.hidden)
            } label: {
                Image(systemName: "keyboard.chevron.compact.down")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(colors.hudForeground)
                    .frame(minWidth: 42, minHeight: CGFloat(metrics.shortcutKeyVisualHeight))
                    .background(btnShape.fill(colors.hudForeground.opacity(0.14)))
                    .overlay(btnShape.strokeBorder(colors.hudBorder, lineWidth: CGFloat(metrics.hairline)))
                    .frame(minHeight: 38)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("收起系统输入法与扩展栏")
        }
        .padding(.leading, max(safeAreaInsets.leading + 6, 8))
        .padding(.trailing, max(safeAreaInsets.trailing + 6, 8))
        .frame(height: CGFloat(metrics.shortcutBarHeight))
        .frame(maxWidth: .infinity)
        .background(colors.hudSurface)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(colors.hudBorder)
                .frame(height: CGFloat(metrics.hairline))
        }
    }

    private func stickyModifierChip(
        label: String,
        state: StickyKeyState,
        action: @escaping () -> Void
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)
        let bg: Color = switch state {
        case .idle: colors.hudForeground.opacity(0.14)
        case .latched: colors.accentSoft
        case .locked: colors.accent
        }
        let border: Color = state == .idle ? colors.hudBorder : colors.accent
        let fg: Color = state == .locked ? colors.primaryForeground : colors.hudForeground

        return Button {
            UIImpactFeedbackGenerator(style: state == .latched ? .medium : .light).impactOccurred()
            action()
        } label: {
            ZStack(alignment: .topTrailing) {
                Text(label)
                    .font(.system(size: CGFloat(metrics.monoXs), weight: .semibold, design: .monospaced))
                    .foregroundStyle(fg)
                    .padding(.horizontal, 8)
                    .frame(minWidth: 46, minHeight: CGFloat(metrics.shortcutKeyVisualHeight))

                if state != .idle {
                    Circle()
                        .fill(state == .locked ? colors.primaryForeground : colors.accent)
                        .frame(width: 5, height: 5)
                        .padding(3)
                }
            }
            .background(shape.fill(bg))
            .overlay(shape.strokeBorder(border, lineWidth: CGFloat(metrics.hairline)))
            .frame(minHeight: 38)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func shortcutKeyChip(_ label: String, action: @escaping () -> Void) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            action()
        } label: {
            Text(label)
                .font(.system(size: CGFloat(metrics.monoXs), weight: .medium, design: .monospaced))
                .foregroundStyle(colors.hudForeground)
                .padding(.horizontal, 8)
                .frame(
                    minWidth: CGFloat(metrics.shortcutKeyMinWidth),
                    minHeight: CGFloat(metrics.shortcutKeyVisualHeight)
                )
                .background(shape.fill(colors.hudForeground.opacity(0.12)))
                .overlay(shape.strokeBorder(colors.hudBorder, lineWidth: CGFloat(metrics.hairline)))
                .frame(minHeight: 38)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var barDivider: some View {
        Rectangle()
            .fill(colors.hudBorder)
            .frame(width: 1, height: 20)
            .padding(.horizontal, 2)
    }
}
#endif
