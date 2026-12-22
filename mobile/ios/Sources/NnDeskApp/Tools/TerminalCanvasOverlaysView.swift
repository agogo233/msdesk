// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import NnDeskIOSPlatform
import SwiftUI

/// 终端画布悬浮交互辅助胶囊层（中文拼音组词预览、二维选区一键复制、回到底部胶囊与字号缩放 HUD）。
@MainActor
struct TerminalCanvasOverlaysView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable var store: TerminalStore
    let clampedFontPt: CGFloat
    let showZoomHud: Bool
    let onCopySuccessToast: () -> Void

    var body: some View {
        ZStack {
            if let marked = store.imeMarkedText, !marked.isEmpty {
                markedCompositionOverlay(text: marked)
            }

            if store.selection != nil {
                selectionCopyOverlay
            }

            if let grid = store.activeGrid, grid.scrollOffset > 0 {
                scrollToBottomPill(offset: grid.scrollOffset)
            }

            if showZoomHud {
                zoomIndicatorPill
            }
        }
    }

    private func markedCompositionOverlay(text: String) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)
        return VStack {
            Spacer()
            HStack {
                Text(text)
                    .font(.system(size: CGFloat(metrics.monoSm), weight: .medium, design: .monospaced))
                    .foregroundStyle(colors.foreground)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(shape.fill(colors.popupSurface))
                    .overlay(shape.strokeBorder(colors.accent, lineWidth: CGFloat(metrics.hairline)))
                Spacer()
            }
            .padding(10)
        }
    }

    private var selectionCopyOverlay: some View {
        VStack {
            HStack {
                Spacer()
                HStack(spacing: 6) {
                    Button {
                        let copied = store.extractSelectedText()
                        if !copied.isEmpty {
                            IosPasteboardBridge.writePlainText(copied)
                            onCopySuccessToast()
                        }
                        store.setSelection(nil)
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "doc.on.doc")
                                .font(.system(size: 12, weight: .semibold))
                            Text("复制选中")
                                .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                        }
                        .foregroundStyle(colors.primaryForeground)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(Capsule(style: .continuous).fill(colors.accent))
                    }
                    .buttonStyle(.plain)

                    Button {
                        store.setSelection(nil)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(colors.muted)
                            .frame(width: 28, height: 28)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("取消选区")
                }
                .padding(4)
                .background(Capsule(style: .continuous).fill(colors.popupSurface))
                .overlay(Capsule(style: .continuous).strokeBorder(colors.popupBorder, lineWidth: 1))
                .padding(10)
            }
            Spacer()
        }
    }

    private func scrollToBottomPill(offset: Int32) -> some View {
        VStack {
            Spacer()
            HStack {
                Spacer()
                Button {
                    store.scrollToBottom()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.down")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(colors.accent)
                        Text("回到底部 (\(offset))")
                            .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                            .foregroundStyle(colors.foreground)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .background(Capsule(style: .continuous).fill(colors.popupSurface))
                    .overlay(Capsule(style: .continuous).strokeBorder(colors.popupBorder, lineWidth: 1))
                }
                .buttonStyle(.plain)
                .padding(12)
            }
        }
    }

    private var zoomIndicatorPill: some View {
        VStack {
            Spacer()
            HStack {
                Spacer()
                Text(String(format: "终端字号 %.1f pt", clampedFontPt))
                    .font(.system(size: CGFloat(metrics.monoSm), weight: .semibold, design: .monospaced))
                    .foregroundStyle(colors.hudForeground)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(Capsule(style: .continuous).fill(colors.hudSurface))
                    .overlay(Capsule(style: .continuous).strokeBorder(colors.hudBorder, lineWidth: 1))
                Spacer()
            }
            Spacer()
        }
        .allowsHitTesting(false)
    }
}
#endif
