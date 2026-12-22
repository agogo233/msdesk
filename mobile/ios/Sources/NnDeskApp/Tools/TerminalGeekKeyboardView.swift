// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 内置 `6 × 10` 等宽极客终端全键盘（`TerminalGeekKeyboardView`）：
/// - 每行键宽权重之和恒为 `10.0`，在任意 iPhone / iPad 横竖屏宽度下严丝合缝对齐；
/// - 零英文自动纠错、零候选词劫持，直发 VT100 / xterm 字节序列；
/// - `Shift / Ctrl / Alt` 均支持单击单次粘滞（`Latched`）与 `300ms` 双击常驻锁定（`Locked`）；
/// - 退格键 `⌫` 与四向方向键 `← ↑ ↓ →` 支持按住自动连发（`380ms` 首延 + `65ms` 连发间隔）；
/// - 顶栏一键秒切 `[🌐 中 / 系统输入法]` 与 `[收起 ⌄]`。
@MainActor
public struct TerminalGeekKeyboardView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: TerminalStore
    public let isEnabled: Bool
    public let isCompactLandscape: Bool
    public let onSwitchToSystemIme: () -> Void
    public let onCollapseKeyboard: () -> Void

    public init(
        store: TerminalStore,
        isEnabled: Bool,
        isCompactLandscape: Bool,
        onSwitchToSystemIme: @escaping () -> Void,
        onCollapseKeyboard: @escaping () -> Void
    ) {
        self.store = store
        self.isEnabled = isEnabled
        self.isCompactLandscape = isCompactLandscape
        self.onSwitchToSystemIme = onSwitchToSystemIme
        self.onCollapseKeyboard = onCollapseKeyboard
    }

    public var body: some View {
        let rowHeight: CGFloat = isCompactLandscape ? 29 : 36
        let rowGap: CGFloat = isCompactLandscape ? 3 : 4
        let keyGap: CGFloat = isCompactLandscape ? 3 : 3.5
        let rows = TerminalGeekKeyboardCatalog.rows

        VStack(spacing: rowGap) {
            controlHeaderStrip

            ForEach(Array(rows.enumerated()), id: \.offset) { _, rowSpecs in
                GeometryReader { proxy in
                    let totalGaps = keyGap * CGFloat(max(rowSpecs.count - 1, 0))
                    let usableW = max(proxy.size.width - totalGaps, 1)
                    let totalWeight = max(rowSpecs.reduce(0.0) { $0 + $1.widthWeight }, 0.001)

                    HStack(spacing: keyGap) {
                        ForEach(rowSpecs) { spec in
                            let keyW = usableW * CGFloat(spec.widthWeight / totalWeight)
                            GeekKeyCapView(
                                spec: spec,
                                width: keyW,
                                height: rowHeight,
                                shiftActive: store.stickyModifiers.isShiftActive,
                                modifierState: resolveModifierState(for: spec),
                                isEnabled: isEnabled
                            ) {
                                triggerKey(spec)
                            }
                        }
                    }
                }
                .frame(height: rowHeight)
            }
        }
        .padding(.horizontal, 5)
        .padding(.vertical, 5)
        .background(colors.sidebar)
        .overlay(alignment: .top) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private var controlHeaderStrip: some View {
        let activeBadges = activeModifierBadgeTitles
        return HStack(spacing: 6) {
            HStack(spacing: 4) {
                if activeBadges.isEmpty {
                    Text("终端全键盘 · 无自动纠错")
                        .font(.system(size: CGFloat(metrics.fontMicro)))
                        .foregroundStyle(colors.muted)
                        .lineLimit(1)
                } else {
                    ForEach(activeBadges, id: \.self) { badge in
                        Text(badge)
                            .font(.system(size: CGFloat(metrics.fontMicro), weight: .semibold))
                            .foregroundStyle(colors.accent)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(Capsule(style: .continuous).fill(colors.accentSoft))
                            .overlay(
                                Capsule(style: .continuous)
                                    .strokeBorder(colors.accent, lineWidth: CGFloat(metrics.hairline))
                            )
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                onSwitchToSystemIme()
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "globe")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(colors.accent)
                    Text("中 / 系统输入法")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                        .foregroundStyle(colors.foreground)
                        .lineLimit(1)
                }
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(Capsule(style: .continuous).fill(colors.surface))
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(colors.borderStrong, lineWidth: CGFloat(metrics.hairline))
                )
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("切换中文或系统输入法")

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                onCollapseKeyboard()
            } label: {
                HStack(spacing: 2) {
                    Text("收起")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                    Image(systemName: "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                }
                .foregroundStyle(colors.muted)
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(Capsule(style: .continuous).fill(colors.surfaceSubtle))
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline))
                )
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("收起极客全键盘")
        }
        .frame(height: 38)
    }

    private var activeModifierBadgeTitles: [String] {
        var list: [String] = []
        let mods = store.stickyModifiers
        if mods.ctrl.isActive { list.append(mods.ctrl == .locked ? "Ctrl 锁定" : "Ctrl 单次") }
        if mods.alt.isActive { list.append(mods.alt == .locked ? "Alt 锁定" : "Alt 单次") }
        if mods.shift.isActive { list.append(mods.shift == .locked ? "Shift 锁定" : "Shift 单次") }
        return list
    }

    private func resolveModifierState(for spec: TerminalGeekKeySpec) -> StickyKeyState {
        switch spec.kind {
        case .modCtrl: store.stickyModifiers.ctrl
        case .modAlt: store.stickyModifiers.alt
        case .modShift: store.stickyModifiers.shift
        case .char, .special: .idle
        }
    }

    private func triggerKey(_ spec: TerminalGeekKeySpec) {
        guard isEnabled else { return }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        switch spec.kind {
        case .modCtrl:
            store.tapModifier(.ctrl)
        case .modAlt:
            store.tapModifier(.alt)
        case .modShift:
            store.tapModifier(.shift)
        case .char, .special:
            store.tapGeekKey(spec)
        }
    }
}

/// 单枚极客全键盘按键组件（支持 Shift 右上副标提示与退格/方向键长按连续重复触发）。
@MainActor
private struct GeekKeyCapView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    let spec: TerminalGeekKeySpec
    let width: CGFloat
    let height: CGFloat
    let shiftActive: Bool
    let modifierState: StickyKeyState
    let isEnabled: Bool
    let onTrigger: () -> Void

    @State private var isPressingRepeatable: Bool = false
    @State private var repeatTask: Task<Void, Never>?

    private var isModifier: Bool {
        spec.kind == .modCtrl || spec.kind == .modAlt || spec.kind == .modShift
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)
        let label = spec.resolveDisplayLabel(shiftActive: shiftActive)
        let showHint = !shiftActive
            && spec.kind == .char
            && spec.shiftLabel != nil
            && spec.shiftLabel != spec.primaryLabel

        let bg: Color = {
            if isModifier && modifierState == .locked { return colors.accent }
            if isModifier && modifierState == .latched { return colors.accentSoft }
            if isModifier || spec.kind == .special { return colors.surfaceSubtle }
            return colors.surface
        }()
        let border: Color = (isModifier && modifierState.isActive) ? colors.accent : colors.borderStrong
        let fg: Color = {
            guard isEnabled else { return colors.subtle }
            if isModifier && modifierState == .locked { return colors.primaryForeground }
            if isModifier && modifierState == .latched { return colors.accent }
            if spec.id == "enter" { return colors.accent }
            return colors.foreground
        }()

        let content = ZStack {
            HStack(spacing: 2) {
                Text(label)
                    .font(
                        .system(
                            size: label.count >= 3 ? 10.5 : CGFloat(metrics.monoSm),
                            weight: .semibold,
                            design: .monospaced
                        )
                    )
                    .foregroundStyle(fg)
                    .lineLimit(1)
                    .minimumScaleFactor(0.75)

                if isModifier && modifierState == .locked {
                    Image(systemName: "lock.fill")
                        .font(.system(size: 8.5, weight: .bold))
                        .foregroundStyle(fg)
                }
            }

            if showHint, let shiftText = spec.shiftLabel {
                VStack {
                    HStack {
                        Spacer(minLength: 0)
                        Text(shiftText)
                            .font(.system(size: 9, weight: .regular, design: .monospaced))
                            .foregroundStyle(colors.subtle)
                            .padding(.top, 1)
                            .padding(.trailing, 2.5)
                    }
                    Spacer(minLength: 0)
                }
            }

            if isModifier && modifierState == .latched {
                VStack {
                    HStack {
                        Spacer(minLength: 0)
                        Circle()
                            .fill(colors.accent)
                            .frame(width: 4, height: 4)
                            .padding(2.5)
                    }
                    Spacer(minLength: 0)
                }
            }
        }
        .frame(width: max(width, 14), height: height)
        .background(shape.fill(bg))
        .overlay(shape.strokeBorder(border, lineWidth: CGFloat(metrics.hairline)))
        .contentShape(shape)

        if spec.repeatable && isEnabled {
            content
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { _ in
                            guard !isPressingRepeatable else { return }
                            isPressingRepeatable = true
                            onTrigger()
                            repeatTask?.cancel()
                            repeatTask = Task { @MainActor in
                                try? await Task.sleep(nanoseconds: 380_000_000)
                                while !Task.isCancelled && isPressingRepeatable {
                                    onTrigger()
                                    try? await Task.sleep(nanoseconds: 65_000_000)
                                }
                            }
                        }
                        .onEnded { _ in
                            stopRepeat()
                        }
                )
                .onDisappear {
                    stopRepeat()
                }
                .accessibilityLabel("终端键 \(spec.primaryLabel)")
        } else {
            Button(action: onTrigger) {
                content
            }
            .buttonStyle(.plain)
            .disabled(!isEnabled)
            .accessibilityLabel("终端键 \(spec.primaryLabel)")
        }
    }

    private func stopRepeat() {
        isPressingRepeatable = false
        repeatTask?.cancel()
        repeatTask = nil
    }
}
#endif
