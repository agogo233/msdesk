// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 自由拖拽虚拟鼠标快捷悬浮胶囊（`VirtualMouseCapsuleView`）：
/// - 集成拖拽握把、左键单击、左键拖拽锁定开关、高精度连续搓动滚轮、右键单击与一键收起；
/// - **零卡键释放红线**：当胶囊隐藏、销毁、切入 `观看模式` 或会话脱离 `streaming` 时，
///   若左键拖拽锁处于按下态，立即强制补发左键抬起并归零锁定标志。
@MainActor
public struct VirtualMouseCapsuleView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: RemoteSessionStore
    public let containerSize: CGSize
    public let safeAreaInsets: EdgeInsets
    public let hiddenByOverlay: Bool

    @State private var posFractionX: CGFloat = 0.04
    @State private var posFractionY: CGFloat = 0.84
    @State private var dragStartX: CGFloat = 0
    @State private var dragStartY: CGFloat = 0
    @State private var isDraggingCapsule: Bool = false
    @State private var measuredSize: CGSize = CGSize(width: 244, height: 42)
    @State private var lastWheelDragY: CGFloat = 0
    @State private var isDraggingWheel: Bool = false
    @State private var wheelAccumulator = WheelScrollAccumulator(gain: WheelScrollGain.virtualCapsule)

    public init(
        store: RemoteSessionStore,
        containerSize: CGSize,
        safeAreaInsets: EdgeInsets,
        hiddenByOverlay: Bool
    ) {
        self.store = store
        self.containerSize = containerSize
        self.safeAreaInsets = safeAreaInsets
        self.hiddenByOverlay = hiddenByOverlay
    }

    private var canInteract: Bool {
        store.snapshot.phase == .streaming && store.snapshot.interactionMode != .viewOnly
    }

    private var shouldDisplay: Bool {
        store.virtualMouseVisible
            && canInteract
            && !hiddenByOverlay
            && store.activeDrawer == .none
            && containerSize.width > 1
            && containerSize.height > 1
    }

    public var body: some View {
        Group {
            if shouldDisplay {
                capsuleRow
            }
        }
        .onChange(of: shouldDisplay) { _, nowVisible in
            if !nowVisible {
                releaseDragLockIfHeld()
            }
        }
        .onDisappear {
            releaseDragLockIfHeld()
        }
    }

    private var capsuleRow: some View {
        let minX = max(safeAreaInsets.leading + 10, 10)
        let maxX = max(containerSize.width - max(safeAreaInsets.trailing + 10, 10) - measuredSize.width, minX)
        let minY = max(safeAreaInsets.top + 10, 10)
        let maxY = max(containerSize.height - max(safeAreaInsets.bottom + 10, 10) - measuredSize.height, minY)

        let curX = min(max(minX + (maxX - minX) * posFractionX, minX), maxX)
        let curY = min(max(minY + (maxY - minY) * posFractionY, minY), maxY)

        return HStack(spacing: 2) {
            // 1. 自由拖拽握把（保持紧凑视觉，外扩 >= 44x44pt 透明热区防误触穿透）
            Image(systemName: "line.3.horizontal")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(colors.hudForeground.opacity(0.68))
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 2, coordinateSpace: .named("sessionUpperViewport"))
                        .onChanged { value in
                            if !isDraggingCapsule {
                                isDraggingCapsule = true
                                dragStartX = curX
                                dragStartY = curY
                            }
                            let nx = min(max(dragStartX + value.translation.width, minX), maxX)
                            let ny = min(max(dragStartY + value.translation.height, minY), maxY)
                            let spanX = max(maxX - minX, 1.0)
                            let spanY = max(maxY - minY, 1.0)
                            posFractionX = min(max((nx - minX) / spanX, 0), 1)
                            posFractionY = min(max((ny - minY) / spanY, 0), 1)
                        }
                        .onEnded { _ in
                            isDraggingCapsule = false
                        }
                )
                .accessibilityLabel("拖动虚拟鼠标胶囊")

            // 2. 左键单击
            capsuleActionButton(label: "左键", highlighted: false) {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                if store.virtualMouseDragLocked {
                    releaseDragLockIfHeld()
                } else {
                    store.clickMouse(.left, at: nil)
                }
            }

            // 3. 左键拖拽锁定开关（框选文件/跨屏拖窗口神器，内部自动同步左键按下与抬起）
            capsuleActionButton(
                label: store.virtualMouseDragLocked ? "拖拽中" : "拖拽",
                highlighted: store.virtualMouseDragLocked
            ) {
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                store.setVirtualMouseDragLocked(!store.virtualMouseDragLocked)
            }

            // 4. 高精度上下搓动滚轮（轻点向下滚一格，上下滑动连续高刷滚动）
            HStack(spacing: 3) {
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(colors.hudForeground)
                Text("滚轮")
                    .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                    .foregroundStyle(colors.hudForeground)
                    .lineLimit(1)
            }
            .padding(.horizontal, 9)
            .frame(height: 32)
            .background(
                Capsule(style: .continuous)
                    .fill(colors.hudForeground.opacity(0.12))
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(colors.hudBorder, lineWidth: CGFloat(metrics.hairline))
            )
            .frame(minHeight: 44)
            .contentShape(Rectangle())
            .onTapGesture {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                store.sendWheel(deltaX: 0, deltaY: -120, highResolution: true)
            }
            .gesture(
                DragGesture(minimumDistance: 2)
                    .onChanged { value in
                        if !isDraggingWheel {
                            isDraggingWheel = true
                            lastWheelDragY = 0
                            wheelAccumulator.reset()
                        }
                        let dy = value.translation.height - lastWheelDragY
                        lastWheelDragY = value.translation.height
                        if let step = wheelAccumulator.accumulate(dxPts: 0, dyPts: Double(dy)) {
                            store.sendWheel(deltaX: step.deltaX, deltaY: step.deltaY, highResolution: true)
                        }
                    }
                    .onEnded { _ in
                        isDraggingWheel = false
                        lastWheelDragY = 0
                        wheelAccumulator.reset()
                    }
            )
            .accessibilityLabel("虚拟鼠标滚轮")

            // 5. 右键单击
            capsuleActionButton(label: "右键", highlighted: false) {
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                releaseDragLockIfHeld()
                store.clickMouse(.right, at: nil)
            }

            // 6. 关闭隐藏按钮（>= 44x44pt 透明热区）
            Button {
                releaseDragLockIfHeld()
                store.setVirtualMouseVisible(false)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(colors.hudForeground.opacity(0.68))
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("关闭虚拟鼠标胶囊")
        }
        .padding(.horizontal, 4)
        .frame(height: 44)
        .background(
            Capsule(style: .continuous)
                .fill(colors.hudSurface)
                .frame(height: 40)
        )
        .overlay(
            Capsule(style: .continuous)
                .strokeBorder(colors.controlBallBorder, lineWidth: CGFloat(metrics.hairline))
                .frame(height: 40)
        )
        .contentShape(Capsule(style: .continuous))
        // 底板拦截胶囊边缘间隙点击，杜绝误点穿透至底层远控画布
        .onTapGesture {}
        .background(
            GeometryReader { proxy in
                NnDeskPalette.clear
                    .onAppear {
                        if proxy.size.width > 0 { measuredSize = proxy.size }
                    }
                    .onChange(of: proxy.size) { _, next in
                        if next.width > 0 { measuredSize = next }
                    }
            }
        )
        .position(
            x: curX + measuredSize.width * 0.5,
            y: curY + measuredSize.height * 0.5
        )
    }

    private func capsuleActionButton(
        label: String,
        highlighted: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Text(label)
                .font(.system(size: CGFloat(metrics.fontMicro), weight: highlighted ? .semibold : .medium))
                .foregroundStyle(highlighted ? colors.primaryForeground : colors.hudForeground)
                .lineLimit(1)
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(
                    Capsule(style: .continuous)
                        .fill(highlighted ? colors.accent : colors.hudForeground.opacity(0.14))
                )
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(highlighted ? colors.accent : colors.hudBorder, lineWidth: CGFloat(metrics.hairline))
                )
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    /// 隐藏或销毁时若左键锁仍处于激活态，无条件向远端补发左键释放。
    private func releaseDragLockIfHeld() {
        if store.virtualMouseDragLocked {
            store.setVirtualMouseDragLocked(false)
        }
    }
}
#endif
