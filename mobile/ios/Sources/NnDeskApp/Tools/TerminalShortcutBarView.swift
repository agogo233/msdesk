// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 远程终端底部 `42pt` 极客快捷栏（`TerminalShortcutBarView`，对齐 `design-mobile.md` §5.1）：
/// - 左起排布 `Esc | Tab | Ctrl(三态粘滞) | Ctrl+C | Ctrl+D | Ctrl+L | ↑ ↓ ← → | / - | ~ _ * & >`；
/// - **根治右侧按钮重叠残影**：左侧横向滚动区严格 `.clipped()` 并在右边缘叠加 `28pt` 同色多段实心渐隐遮罩，
///   右侧切换按钮区铺设 100% 不透明 `colors.sidebar` 实心底与 `1pt` 贯通细分隔线，绝不露出半截按键残影。
@MainActor
public struct TerminalShortcutBarView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: TerminalStore
    public let isEnabled: Bool
    public let onToggleKeyboard: () -> Void
    public let onSwitchToGeekKeyboard: () -> Void

    private struct ShortcutChipItem: Identifiable {
        let id: String
        let label: String
        let isCtrlLatch: Bool
        let isInterrupt: Bool
        let action: TerminalShortcutAction?
    }

    private static let orderedItems: [ShortcutChipItem] = [
        ShortcutChipItem(id: "esc", label: "Esc", isCtrlLatch: false, isInterrupt: false, action: .esc),
        ShortcutChipItem(id: "tab", label: "Tab", isCtrlLatch: false, isInterrupt: false, action: .tab),
        ShortcutChipItem(id: "ctrl", label: "Ctrl", isCtrlLatch: true, isInterrupt: false, action: nil),
        ShortcutChipItem(id: "ctrl_c", label: "Ctrl+C", isCtrlLatch: false, isInterrupt: true, action: .ctrlC),
        ShortcutChipItem(id: "ctrl_d", label: "Ctrl+D", isCtrlLatch: false, isInterrupt: false, action: .ctrlD),
        ShortcutChipItem(id: "ctrl_l", label: "Ctrl+L", isCtrlLatch: false, isInterrupt: false, action: .ctrlL),
        ShortcutChipItem(id: "up", label: "↑", isCtrlLatch: false, isInterrupt: false, action: .arrowUp),
        ShortcutChipItem(id: "down", label: "↓", isCtrlLatch: false, isInterrupt: false, action: .arrowDown),
        ShortcutChipItem(id: "left", label: "←", isCtrlLatch: false, isInterrupt: false, action: .arrowLeft),
        ShortcutChipItem(id: "right", label: "→", isCtrlLatch: false, isInterrupt: false, action: .arrowRight),
        ShortcutChipItem(id: "sym_slash", label: "/", isCtrlLatch: false, isInterrupt: false, action: .symbol("/")),
        ShortcutChipItem(id: "sym_dash", label: "-", isCtrlLatch: false, isInterrupt: false, action: .symbol("-")),
        ShortcutChipItem(id: "sym_pipe", label: "|", isCtrlLatch: false, isInterrupt: false, action: .symbol("|")),
        ShortcutChipItem(id: "sym_tilde", label: "~", isCtrlLatch: false, isInterrupt: false, action: .symbol("~")),
        ShortcutChipItem(id: "sym_under", label: "_", isCtrlLatch: false, isInterrupt: false, action: .symbol("_")),
        ShortcutChipItem(id: "sym_star", label: "*", isCtrlLatch: false, isInterrupt: false, action: .symbol("*")),
        ShortcutChipItem(id: "sym_amp", label: "&", isCtrlLatch: false, isInterrupt: false, action: .symbol("&")),
        ShortcutChipItem(id: "sym_gt", label: ">", isCtrlLatch: false, isInterrupt: false, action: .symbol(">")),
    ]

    public init(
        store: TerminalStore,
        isEnabled: Bool,
        onToggleKeyboard: @escaping () -> Void,
        onSwitchToGeekKeyboard: @escaping () -> Void
    ) {
        self.store = store
        self.isEnabled = isEnabled
        self.onToggleKeyboard = onToggleKeyboard
        self.onSwitchToGeekKeyboard = onSwitchToGeekKeyboard
    }

    public var body: some View {
        let isKeyboardOpen = store.keyboardMode != .hidden

        HStack(spacing: 0) {
            ZStack(alignment: .trailing) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        ForEach(Self.orderedItems) { item in
                            shortcutCap(item)
                        }
                    }
                    .padding(.leading, 8)
                    .padding(.trailing, 26)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .clipped()

                // 右边缘 28pt 同色多段实心渐隐遮罩（最右侧 8pt 100% 不透明），彻底遮蔽滚过边界的残碎键框
                LinearGradient(
                    stops: [
                        .init(color: colors.sidebar.opacity(0.0), location: 0.0),
                        .init(color: colors.sidebar.opacity(0.84), location: 0.55),
                        .init(color: colors.sidebar, location: 0.78),
                        .init(color: colors.sidebar, location: 1.0),
                    ],
                    startPoint: .leading,
                    endPoint: .trailing
                )
                .frame(width: 28)
                .padding(.vertical, CGFloat(metrics.hairline))
                .allowsHitTesting(false)
            }

            // 贯通高度 1pt 分隔线
            Rectangle()
                .fill(colors.border)
                .frame(width: CGFloat(metrics.hairline))

            // 右侧 100% 实心遮罩键盘切换区
            HStack(spacing: 4) {
                if store.keyboardMode == .systemIme {
                    let pillShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)
                    Button {
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                        onSwitchToGeekKeyboard()
                    } label: {
                        Text("极客键盘")
                            .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                            .foregroundStyle(colors.accent)
                            .lineLimit(1)
                            .padding(.horizontal, 10)
                            .frame(height: 32)
                            .background(pillShape.fill(colors.accentSoft))
                            .overlay(pillShape.strokeBorder(colors.accent, lineWidth: CGFloat(metrics.hairline)))
                            .frame(minHeight: 38)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.leading, 6)
                }

                Button {
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    onToggleKeyboard()
                } label: {
                    Image(systemName: isKeyboardOpen ? "keyboard.chevron.compact.down" : "keyboard")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(isKeyboardOpen ? colors.accent : colors.muted)
                        .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.shortcutBarHeight))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isKeyboardOpen ? "收起虚拟键盘" : "展开极客终端全键盘")
            }
            .background(colors.sidebar)
        }
        .frame(height: CGFloat(metrics.shortcutBarHeight))
        .frame(maxWidth: .infinity)
        .background(colors.sidebar)
        .overlay(alignment: .top) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private func shortcutCap(_ item: ShortcutChipItem) -> some View {
        let ctrlState = store.stickyModifiers.ctrl
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)

        let bg: Color = {
            if item.isCtrlLatch {
                switch ctrlState {
                case .locked: return colors.accent
                case .latched: return colors.accentSoft
                case .idle: return colors.surface
                }
            }
            return item.isInterrupt ? colors.dangerSoft : colors.surface
        }()
        let border: Color = {
            if item.isCtrlLatch && ctrlState.isActive { return colors.accent }
            if item.isInterrupt { return colors.danger.opacity(0.35) }
            return colors.borderStrong
        }()
        let fg: Color = {
            guard isEnabled else { return colors.subtle }
            if item.isCtrlLatch {
                switch ctrlState {
                case .locked: return colors.primaryForeground
                case .latched: return colors.accent
                case .idle: return colors.foreground
                }
            }
            return item.isInterrupt ? colors.danger : colors.foreground
        }()

        return Button {
            guard isEnabled else { return }
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            if item.isCtrlLatch {
                store.tapModifier(.ctrl)
            } else if let action = item.action {
                store.tapShortcut(action)
            }
        } label: {
            ZStack(alignment: .topTrailing) {
                HStack(spacing: 3) {
                    Text(item.label)
                        .font(.system(size: CGFloat(metrics.monoSm), weight: .medium, design: .monospaced))
                        .foregroundStyle(fg)
                        .lineLimit(1)

                    if item.isCtrlLatch && ctrlState == .locked {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(fg)
                    }
                }
                .padding(.horizontal, 8)
                .frame(minWidth: CGFloat(metrics.shortcutKeyMinWidth), minHeight: 32)

                if item.isCtrlLatch && ctrlState == .latched {
                    Circle()
                        .fill(colors.accent)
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
        .disabled(!isEnabled)
    }
}
#endif
