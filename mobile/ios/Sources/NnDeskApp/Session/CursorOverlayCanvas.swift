// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import CoreGraphics
import Foundation
import NnDeskIOSCore
import SwiftUI

/// 本地 `0ms` 高对比内置矢量光标形态分类。
public enum BuiltinCursorShapeKind: Sendable {
    case arrow
    case ibeam
    case hand
    case crosshair
}

/// 触屏直点模式（`directTouch`）点击瞬间的轻量视觉反馈涟漪状态。
public struct DirectTouchRippleSnapshot: Equatable, Sendable {
    public let point: CGPoint
    public let progress: Double

    public init(point: CGPoint, progress: Double) {
        self.point = point
        self.progress = min(max(progress, 0.0), 1.0)
    }
}

/// 远端自定义 RGBA32 光标纹理按 `shapeId` 缓存项，避免滑动期间每帧重复构造 `CGImage`。
private struct CachedCursorImage: Sendable {
    let shapeId: Int64
    let width: Int32
    let height: Int32
    let rgbaPixels: Data
    let image: CGImage
}

/// `0ms` 零延迟本地光标与触点反馈画布（`CursorOverlayCanvas`）。
///
/// 设计原因与体验保障：
/// 1. 在 `mousePointer` 模式或外接物理鼠标激活时，直接消费本地即时更新的 `cursorNormalized` 坐标在同一 VSync 帧内绘制，
///    无需等待网络往返且绝不产生双光标重影；
/// 2. 当远端下发有效 RGBA32 自定义光标位图（`cursor.hasValidCustomBitmap`）时，精确扣减 `(hotspotX, hotspotY)` 绘制；
///    否则按热点几何特征自动回退渲染锐利抗锯齿内置矢量箭头 / I-Beam / 手型 / 十字光标；
/// 3. 与 `SampleBufferVideoView` 共置于同一 `.clipped()` 上层可视容器内，确保键盘弹起时本地光标绝不越界穿透到下方键盘按键上；
/// 4. 全程仅消费 `@Environment(\.nnDeskColors)` 语义令牌与 `NnDeskPalette.cgImageFromRgbaBytes`，零裸色值构造。
@MainActor
public struct CursorOverlayCanvas: View {
    @Environment(\.nnDeskColors) private var colors

    public let interactionMode: SessionInteractionMode
    public let externalMouseActive: Bool
    public let cursorNormalized: NormalizedPoint
    public let remoteCursor: CursorSnapshot
    public let viewport: SessionViewportState
    public let touchRipple: DirectTouchRippleSnapshot?

    @State private var cachedBitmap: CachedCursorImage?

    public init(
        interactionMode: SessionInteractionMode,
        externalMouseActive: Bool,
        cursorNormalized: NormalizedPoint,
        remoteCursor: CursorSnapshot,
        viewport: SessionViewportState,
        touchRipple: DirectTouchRippleSnapshot? = nil
    ) {
        self.interactionMode = interactionMode
        self.externalMouseActive = externalMouseActive
        self.cursorNormalized = cursorNormalized
        self.remoteCursor = remoteCursor
        self.viewport = viewport
        self.touchRipple = touchRipple
    }

    private var shouldShowCursor: Bool {
        // Rust 将视频内嵌、远端隐藏及重连复位统一映射为 visible=false。
        // shapeId=0 不能重新开启回退箭头，否则 SCK/PipeWire 视频内光标会与本地箭头重影。
        switch interactionMode {
        case .viewOnly:
            return false
        case .mousePointer:
            return remoteCursor.visible
        case .directTouch, .touchScroll:
            return externalMouseActive && remoteCursor.visible
        }
    }

    public var body: some View {
        Canvas { context, _ in
            if let ripple = touchRipple, interactionMode.usesAbsoluteTouchTarget {
                drawTouchRipple(in: &context, ripple: ripple)
            }

            guard shouldShowCursor else { return }
            let videoRect = SessionViewportMath.transformedVideoRect(state: viewport)
            guard videoRect.width > 1.0, videoRect.height > 1.0 else { return }

            let tipVp = SessionViewportMath.normalizedToViewPoint(state: viewport, norm: cursorNormalized)
            let tip = CGPoint(x: tipVp.x, y: tipVp.y)

            if let cached = cachedBitmap,
               cached.shapeId == remoteCursor.shapeId,
               cached.width == remoteCursor.width,
               cached.height == remoteCursor.height,
               cached.rgbaPixels == remoteCursor.rgbaPixels,
               remoteCursor.visible
            {
                let remoteW = Double(max(viewport.videoWidth, 1))
                let rawPixelScale = videoRect.width / remoteW
                let effectiveScale = max(rawPixelScale, 0.72)
                let drawW = Double(remoteCursor.width) * effectiveScale
                let drawH = Double(remoteCursor.height) * effectiveScale
                let drawX = tipVp.x - Double(remoteCursor.hotspotX) * effectiveScale
                let drawY = tipVp.y - Double(remoteCursor.hotspotY) * effectiveScale
                let dstRect = CGRect(x: drawX, y: drawY, width: max(drawW, 1.0), height: max(drawH, 1.0))

                let swiftImage = Image(decorative: cached.image, scale: 1.0, orientation: .up)
                context.draw(swiftImage, in: dstRect)
            } else {
                let kind = Self.inferBuiltinCursorKind(from: remoteCursor)
                drawBuiltinVectorCursor(in: &context, kind: kind, tip: tip, baseSize: 22.0)
            }
        }
        .allowsHitTesting(false)
        .onAppear {
            refreshCachedBitmapIfNeeded()
        }
        .onChange(of: remoteCursor.shapeId) { _, _ in
            refreshCachedBitmapIfNeeded()
        }
        .onChange(of: remoteCursor.visible) { _, _ in
            refreshCachedBitmapIfNeeded()
        }
        .onChange(of: remoteCursor.rgbaPixels) { _, _ in
            refreshCachedBitmapIfNeeded()
        }
    }

    /// 仅在远端光标身份、像素内容或可见性变更时重建 `CGImage` 缓存。
    private func refreshCachedBitmapIfNeeded() {
        guard remoteCursor.visible, remoteCursor.hasValidCustomBitmap else {
            cachedBitmap = nil
            return
        }
        if let existing = cachedBitmap,
           existing.shapeId == remoteCursor.shapeId,
           existing.width == remoteCursor.width,
           existing.height == remoteCursor.height,
           existing.rgbaPixels == remoteCursor.rgbaPixels
        {
            return
        }
        if let cgImg = NnDeskPalette.cgImageFromRgbaBytes(
            remoteCursor.rgbaPixels,
            width: Int(remoteCursor.width),
            height: Int(remoteCursor.height)
        ) {
            cachedBitmap = CachedCursorImage(
                shapeId: remoteCursor.shapeId,
                width: remoteCursor.width,
                height: remoteCursor.height,
                rgbaPixels: remoteCursor.rgbaPixels,
                image: cgImg
            )
        } else {
            cachedBitmap = nil
        }
    }

    /// 根据远端光标尺寸与热点位置推断最匹配的本地内置矢量光标形状。
    public static func inferBuiltinCursorKind(from cursor: CursorSnapshot) -> BuiltinCursorShapeKind {
        guard cursor.width > 0, cursor.height > 0 else { return .arrow }
        let hx = cursor.hotspotX
        let hy = cursor.hotspotY
        let cx = cursor.width / 2
        let cy = cursor.height / 2

        if abs(hx - cx) <= 3 && abs(hy - cy) <= 3 && cursor.height > cursor.width + 4 {
            return .ibeam
        }
        if abs(hx - cx) <= 2 && abs(hy - cy) <= 2 && abs(cursor.width - cursor.height) <= 4 && hx >= 8 {
            return .crosshair
        }
        if hy <= 4 && hx >= cursor.width / 5 && hx <= cursor.width / 2 && hx >= 4 {
            return .hand
        }
        return .arrow
    }

    /// 绘制高对比度内置矢量光标（外层深色描边 + 内层亮白填充，热点 `0.0pt` 严格锚定 `tip`）。
    private func drawBuiltinVectorCursor(
        in context: inout GraphicsContext,
        kind: BuiltinCursorShapeKind,
        tip: CGPoint,
        baseSize: CGFloat
    ) {
        let s = max(baseSize, 14.0)
        switch kind {
        case .arrow:
            var path = Path()
            path.move(to: tip)
            path.addLine(to: CGPoint(x: tip.x, y: tip.y + s * 0.92))
            path.addLine(to: CGPoint(x: tip.x + s * 0.24, y: tip.y + s * 0.70))
            path.addLine(to: CGPoint(x: tip.x + s * 0.40, y: tip.y + s * 1.04))
            path.addLine(to: CGPoint(x: tip.x + s * 0.53, y: tip.y + s * 0.97))
            path.addLine(to: CGPoint(x: tip.x + s * 0.37, y: tip.y + s * 0.64))
            path.addLine(to: CGPoint(x: tip.x + s * 0.66, y: tip.y + s * 0.64))
            path.closeSubpath()

            context.stroke(
                path,
                with: .color(colors.cursorStroke),
                style: StrokeStyle(lineWidth: max(s * 0.11, 2.0), lineCap: .round, lineJoin: .round)
            )
            context.fill(path, with: .color(colors.cursorFill))

        case .ibeam:
            let halfH = s * 0.48
            let barW = s * 0.24
            var path = Path()
            path.move(to: CGPoint(x: tip.x, y: tip.y - halfH))
            path.addLine(to: CGPoint(x: tip.x, y: tip.y + halfH))
            path.move(to: CGPoint(x: tip.x - barW, y: tip.y - halfH))
            path.addLine(to: CGPoint(x: tip.x + barW, y: tip.y - halfH))
            path.move(to: CGPoint(x: tip.x - barW, y: tip.y + halfH))
            path.addLine(to: CGPoint(x: tip.x + barW, y: tip.y + halfH))

            context.stroke(
                path,
                with: .color(colors.cursorStroke),
                style: StrokeStyle(lineWidth: max(s * 0.15, 3.0), lineCap: .round)
            )
            context.stroke(
                path,
                with: .color(colors.cursorFill),
                style: StrokeStyle(lineWidth: max(s * 0.07, 1.5), lineCap: .round)
            )

        case .hand:
            var path = Path()
            path.move(to: CGPoint(x: tip.x - s * 0.08, y: tip.y + s * 0.46))
            path.addLine(to: CGPoint(x: tip.x - s * 0.08, y: tip.y + s * 0.06))
            path.addLine(to: tip)
            path.addLine(to: CGPoint(x: tip.x + s * 0.09, y: tip.y + s * 0.06))
            path.addLine(to: CGPoint(x: tip.x + s * 0.09, y: tip.y + s * 0.36))
            path.addLine(to: CGPoint(x: tip.x + s * 0.42, y: tip.y + s * 0.36))
            path.addLine(to: CGPoint(x: tip.x + s * 0.46, y: tip.y + s * 0.84))
            path.addLine(to: CGPoint(x: tip.x + s * 0.04, y: tip.y + s * 0.94))
            path.addLine(to: CGPoint(x: tip.x - s * 0.24, y: tip.y + s * 0.62))
            path.addLine(to: CGPoint(x: tip.x - s * 0.16, y: tip.y + s * 0.50))
            path.closeSubpath()

            context.stroke(
                path,
                with: .color(colors.cursorStroke),
                style: StrokeStyle(lineWidth: max(s * 0.11, 2.0), lineJoin: .round)
            )
            context.fill(path, with: .color(colors.cursorFill))

        case .crosshair:
            let arm = s * 0.45
            var path = Path()
            path.move(to: CGPoint(x: tip.x - arm, y: tip.y))
            path.addLine(to: CGPoint(x: tip.x + arm, y: tip.y))
            path.move(to: CGPoint(x: tip.x, y: tip.y - arm))
            path.addLine(to: CGPoint(x: tip.x, y: tip.y + arm))

            context.stroke(
                path,
                with: .color(colors.cursorStroke),
                style: StrokeStyle(lineWidth: max(s * 0.14, 3.0), lineCap: .round)
            )
            context.stroke(
                path,
                with: .color(colors.cursorFill),
                style: StrokeStyle(lineWidth: max(s * 0.06, 1.5), lineCap: .round)
            )
        }
    }

    private func drawTouchRipple(in context: inout GraphicsContext, ripple: DirectTouchRippleSnapshot) {
        let p = CGFloat(ripple.progress)
        let alpha = Double(1.0 - p) * 0.65
        guard alpha > 0.02 else { return }
        let maxR: CGFloat = 20.0
        let radius = maxR * (0.35 + 0.65 * p)
        let rect = CGRect(
            x: ripple.point.x - radius,
            y: ripple.point.y - radius,
            width: radius * 2.0,
            height: radius * 2.0
        )
        let circle = Path(ellipseIn: rect)
        context.fill(circle, with: .color(colors.accent.opacity(alpha * 0.35)))
        context.stroke(
            circle,
            with: .color(colors.primaryForeground.opacity(alpha)),
            lineWidth: 2.0
        )
    }
}
#endif
