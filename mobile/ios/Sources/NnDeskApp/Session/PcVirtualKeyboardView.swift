// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 内置半透明紧凑 PC 虚拟全键盘（`PcVirtualKeyboardView`）：
/// - 横屏高度严格控制在约 `36%–38%` 屏高，避免系统输入法遮挡大半远端桌面且杜绝英文命令被中文候选词劫持；
/// - 支持 `主键盘` / `Fn · 符号` 双页秒切、数字行与符号键随 `Shift` 动态显示上档符号（未按 Shift 右上角弱标提示）、
///   `Win/Cmd` 与 `Alt/Opt` 随 macOS 主机自适应、三态粘滞高亮（`Idle / Latched / Locked`）与 `Caps` 锁定指示；
/// - 顶栏右侧常驻 `🌐 中 / 系统输入法` 一键切换与 `收起 ⌨` 按钮。
@MainActor
public struct PcVirtualKeyboardView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: RemoteSessionStore
    public let containerSize: CGSize
    public let safeAreaInsets: EdgeInsets

    public init(
        store: RemoteSessionStore,
        containerSize: CGSize,
        safeAreaInsets: EdgeInsets
    ) {
        self.store = store
        self.containerSize = containerSize
        self.safeAreaInsets = safeAreaInsets
    }

    /// 计算键盘内容区（不含底部安全边距）的目标高度，横屏占视口约 `37%`。
    public static func preferredContentHeight(for containerSize: CGSize, ratio: Double = 0.37) -> CGFloat {
        let isLandscape = containerSize.width >= containerSize.height
        if isLandscape {
            let raw = containerSize.height * CGFloat(ratio)
            let maxCap: CGFloat = containerSize.height >= 700 ? 244 : 196
            return min(max(raw, 146), maxCap)
        } else {
            let raw = containerSize.height * 0.32
            return min(max(raw, 214), 266)
        }
    }

    public var body: some View {
        let contentHeight = Self.preferredContentHeight(
            for: containerSize,
            ratio: metrics.pcKeyboardLandscapeHeightRatio
        )
        let rows = PcVirtualKeyboardCatalog.rows(for: store.pcKeyboardPage)
        let isMacRemote = store.snapshot.remoteOs.isMacOS
        let shiftActive = store.stickyModifiers.isShiftActive

        VStack(spacing: 3) {
            topToolbar

            GeometryReader { geo in
                let rowSpacing: CGFloat = 3
                let totalRowGaps = rowSpacing * CGFloat(max(rows.count - 1, 0))
                let rowHeight = max((geo.size.height - totalRowGaps) / CGFloat(max(rows.count, 1)), 20)

                VStack(spacing: rowSpacing) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, rowSpecs in
                        proportionalKeyRow(
                            specs: rowSpecs,
                            availableWidth: geo.size.width,
                            rowHeight: rowHeight,
                            shiftActive: shiftActive,
                            isMacRemote: isMacRemote
                        )
                    }
                }
            }
        }
        .padding(.top, 4)
        .padding(.bottom, max(safeAreaInsets.bottom, 5))
        .padding(.leading, max(safeAreaInsets.leading + 6, 8))
        .padding(.trailing, max(safeAreaInsets.trailing + 6, 8))
        .frame(height: contentHeight + max(safeAreaInsets.bottom, 5) + 4)
        .frame(maxWidth: .infinity)
        .background(colors.hudSurface)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(colors.hudBorder)
                .frame(height: CGFloat(metrics.hairline))
        }
    }

    private var topToolbar: some View {
        let tabShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)

        return HStack(spacing: 8) {
            // 左侧：主键盘 | Fn · 符号 双页切换胶囊（热区 >= 36pt）
            HStack(spacing: 2) {
                ForEach(PcKeyboardPage.allCases, id: \.rawValue) { page in
                    let selected = store.pcKeyboardPage == page
                    Button {
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                        store.setPcKeyboardPage(page)
                    } label: {
                        Text(page.displayTitle)
                            .font(.system(size: CGFloat(metrics.fontMicro), weight: selected ? .semibold : .medium))
                            .foregroundStyle(selected ? colors.primaryForeground : colors.hudForeground.opacity(0.78))
                            .padding(.horizontal, 11)
                            .frame(height: 28)
                            .background(
                                RoundedRectangle(cornerRadius: 5, style: .continuous)
                                    .fill(selected ? colors.accent : NnDeskPalette.clear)
                            )
                            .frame(minHeight: 36)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 2)
            .frame(height: 32)
            .background(tabShape.fill(colors.hudForeground.opacity(0.08)))
            .overlay(tabShape.strokeBorder(colors.hudBorder, lineWidth: CGFloat(metrics.hairline)))

            Spacer(minLength: 4)

            // 右侧：🌐 中 / 系统输入法 + 收起 ⌨（点击热区严格 >= 36pt）
            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                store.setKeyboardMode(.systemIme)
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "globe")
                        .font(.system(size: 12, weight: .semibold))
                    Text("中 / 系统输入法")
                        .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                        .lineLimit(1)
                }
                .foregroundStyle(colors.hudForeground)
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(tabShape.fill(colors.accentSoft))
                .overlay(tabShape.strokeBorder(colors.accent.opacity(0.68), lineWidth: CGFloat(metrics.hairline)))
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("切换中文或系统输入法")

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                store.releaseAllModifiersAndLocks()
                store.setKeyboardMode(.hidden)
            } label: {
                HStack(spacing: 3) {
                    Text("收起")
                        .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                    Image(systemName: "keyboard.chevron.compact.down")
                        .font(.system(size: 12, weight: .semibold))
                }
                .foregroundStyle(colors.hudForeground)
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(tabShape.fill(colors.hudForeground.opacity(0.12)))
                .overlay(tabShape.strokeBorder(colors.hudBorder, lineWidth: CGFloat(metrics.hairline)))
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("收起虚拟键盘")
        }
        .frame(height: 36)
    }

    private func proportionalKeyRow(
        specs: [PcKeySpec],
        availableWidth: CGFloat,
        rowHeight: CGFloat,
        shiftActive: Bool,
        isMacRemote: Bool
    ) -> some View {
        let gap: CGFloat = 3
        let totalGaps = gap * CGFloat(max(specs.count - 1, 0))
        let usableWidth = max(availableWidth - totalGaps, 1)
        let totalWeight = max(specs.reduce(0.0) { $0 + $1.weight }, 0.001)

        return HStack(spacing: gap) {
            ForEach(specs) { spec in
                let keyWidth = usableWidth * CGFloat(spec.weight / totalWeight)
                pcKeyCap(
                    spec: spec,
                    width: keyWidth,
                    height: rowHeight,
                    shiftActive: shiftActive,
                    isMacRemote: isMacRemote
                )
            }
        }
    }

    private func pcKeyCap(
        spec: PcKeySpec,
        width: CGFloat,
        height: CGFloat,
        shiftActive: Bool,
        isMacRemote: Bool
    ) -> some View {
        let stickyState: StickyKeyState? = {
            if case .stickyModifier(let mod) = spec.action {
                return store.stickyModifiers.state(for: mod)
            }
            return nil
        }()
        let isCapsKey: Bool = {
            if case .capsLock = spec.action { return true }
            return false
        }()
        let isToggleActive = isCapsKey && store.capsLockOn
        let mainLabel = spec.resolveDisplayLabel(
            shiftActive: shiftActive,
            capsLockOn: store.capsLockOn,
            isRemoteMacOS: isMacRemote
        )
        let secondaryHint = spec.resolveSecondaryHint(shiftActive: shiftActive)

        let bg: Color = {
            if stickyState == .locked { return colors.accent }
            if stickyState == .latched || isToggleActive { return colors.accentSoft }
            return spec.isFunctional
                ? colors.hudForeground.opacity(0.08)
                : colors.hudForeground.opacity(0.15)
        }()
        let borderColor: Color = {
            if stickyState == .locked || stickyState == .latched || isToggleActive {
                return colors.accent
            }
            return colors.hudBorder
        }()
        let fgColor: Color = (stickyState == .locked) ? colors.primaryForeground : colors.hudForeground
        let keyShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)
        let fontSize: CGFloat = (mainLabel.count <= 2 && !spec.isFunctional)
            ? CGFloat(metrics.monoSm)
            : CGFloat(metrics.monoXs)

        return Button {
            if stickyState == .latched {
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            } else {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
            }
            store.tapPcKey(spec)
        } label: {
            ZStack {
                Text(mainLabel)
                    .font(.system(size: fontSize, weight: .medium, design: .monospaced))
                    .foregroundStyle(fgColor)
                    .lineLimit(1)
                    .minimumScaleFactor(0.72)
                    .padding(.horizontal, 2)

                if let secondaryHint {
                    VStack {
                        HStack {
                            Spacer(minLength: 0)
                            Text(secondaryHint)
                                .font(.system(size: 9, weight: .regular))
                                .foregroundStyle(colors.hudForeground.opacity(0.46))
                                .padding(.top, 1.5)
                                .padding(.trailing, 3)
                        }
                        Spacer(minLength: 0)
                    }
                }

                if (stickyState != nil && stickyState != .idle) || isToggleActive {
                    VStack {
                        HStack {
                            Spacer(minLength: 0)
                            Circle()
                                .fill(stickyState == .locked ? colors.primaryForeground : colors.accent)
                                .frame(width: 4.5, height: 4.5)
                                .padding(.top, 2.5)
                                .padding(.trailing, 2.5)
                        }
                        Spacer(minLength: 0)
                    }
                }
            }
            .frame(width: max(width, 14), height: height)
            .background(keyShape.fill(bg))
            .overlay(keyShape.strokeBorder(borderColor, lineWidth: CGFloat(metrics.hairline)))
            .contentShape(keyShape)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("按键 \(mainLabel)")
    }
}
#endif
