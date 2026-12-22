// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import SwiftUI

/// `nnDesk` 品牌 `2B` 陶瓷白·苹果蓝 1:1 矢量徽标画布。
///
/// 设计原因与约束：
/// - 严格按桌面端 `resources/icons/nndesk-logo.svg` 的 `128×128` 原始贝塞尔控制点逐项复刻：
///   陶瓷白超椭圆底 + 8% 透明度细内描边 + 天青承托横条 + 苹果蓝立体几何 `2` + 右上灵动圆点；
/// - 严守零裸色值红线，全部渐变端点、描边与投影色均从 `@Environment(\.nnDeskColors)` 读取。
@MainActor
public struct NnDesk2BLogoCanvas: View {
    @Environment(\.nnDeskColors) private var colors

    private let size: CGFloat
    private let showBackground: Bool

    public init(size: CGFloat = 24, showBackground: Bool = true) {
        self.size = size
        self.showBackground = showBackground
    }

    public var body: some View {
        Canvas { context, canvasSize in
            let side = min(canvasSize.width, canvasSize.height)
            guard side > 0 else { return }
            let scale = side / 128.0
            let offsetX = (canvasSize.width - side) * 0.5
            let offsetY = (canvasSize.height - side) * 0.5

            func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                CGPoint(x: offsetX + x * scale, y: offsetY + y * scale)
            }

            if showBackground {
                var bgPath = Path()
                bgPath.move(to: pt(64, 6))
                bgPath.addCurve(to: pt(122, 64), control1: pt(101, 6), control2: pt(122, 27))
                bgPath.addCurve(to: pt(64, 122), control1: pt(122, 101), control2: pt(101, 122))
                bgPath.addCurve(to: pt(6, 64), control1: pt(27, 122), control2: pt(6, 101))
                bgPath.addCurve(to: pt(64, 6), control1: pt(6, 27), control2: pt(27, 6))
                bgPath.closeSubpath()

                context.fill(
                    bgPath,
                    with: .linearGradient(
                        Gradient(colors: [colors.logoBgTop, colors.logoBgBottom]),
                        startPoint: pt(64, 6),
                        endPoint: pt(64, 122)
                    )
                )

                var borderPath = Path()
                borderPath.move(to: pt(64, 7))
                borderPath.addCurve(to: pt(121, 64), control1: pt(100.3, 7), control2: pt(121, 27.7))
                borderPath.addCurve(to: pt(64, 121), control1: pt(121, 100.3), control2: pt(100.3, 121))
                borderPath.addCurve(to: pt(7, 64), control1: pt(27.7, 121), control2: pt(7, 100.3))
                borderPath.addCurve(to: pt(64, 7), control1: pt(7, 27.7), control2: pt(27.7, 7))
                borderPath.closeSubpath()

                context.stroke(
                    borderPath,
                    with: .color(colors.logoStroke),
                    lineWidth: max(0.8, 1.5 * scale)
                )
            }

            context.drawLayer { glyphLayer in
                glyphLayer.addFilter(
                    .shadow(
                        color: colors.logoShadow,
                        radius: 4.0 * scale,
                        x: 0,
                        y: 4.0 * scale
                    )
                )

                // 1. 底部天青承托横条
                var barPath = Path()
                barPath.move(to: pt(36, 96))
                barPath.addCurve(to: pt(28, 88), control1: pt(31.6, 96), control2: pt(28, 92.4))
                barPath.addCurve(to: pt(36, 80), control1: pt(28, 83.6), control2: pt(31.6, 80))
                barPath.addLine(to: pt(86, 80))
                barPath.addCurve(to: pt(94, 88), control1: pt(90.4, 80), control2: pt(94, 83.6))
                barPath.addCurve(to: pt(86, 96), control1: pt(94, 92.4), control2: pt(90.4, 96))
                barPath.closeSubpath()

                glyphLayer.fill(
                    barPath,
                    with: .linearGradient(
                        Gradient(colors: [colors.logoBarStart, colors.logoBarEnd]),
                        startPoint: pt(28, 88),
                        endPoint: pt(94, 88)
                    )
                )

                // 2. 主体苹果蓝立体几何 "2"
                var twoPath = Path()
                twoPath.move(to: pt(32, 51))
                twoPath.addCurve(to: pt(57.5, 28), control1: pt(32, 37.2), control2: pt(43.2, 28))
                twoPath.addCurve(to: pt(81, 48.5), control1: pt(71.5, 28), control2: pt(81, 36.4))
                twoPath.addCurve(to: pt(61.8, 73.6), control1: pt(81, 58.6), control2: pt(74.5, 65.4))
                twoPath.addLine(to: pt(46.4, 83.4))
                twoPath.addCurve(to: pt(33.4, 81.2), control1: pt(41.8, 86.3), control2: pt(36.2, 85.4))
                twoPath.addCurve(to: pt(35.9, 69.2), control1: pt(30.8, 77.2), control2: pt(31.9, 71.9))
                twoPath.addLine(to: pt(53.2, 58))
                twoPath.addCurve(to: pt(64, 45.8), control1: pt(60.8, 53), control2: pt(64, 49.8))
                twoPath.addCurve(to: pt(54.6, 38.6), control1: pt(64, 41.4), control2: pt(60.2, 38.6))
                twoPath.addCurve(to: pt(43.8, 46.8), control1: pt(48.8, 38.6), control2: pt(45, 41.8))
                twoPath.addCurve(to: pt(35.2, 52.4), control1: pt(42.8, 50.8), control2: pt(39, 53.2))
                twoPath.addCurve(to: pt(32, 51), control1: pt(33.2, 52), control2: pt(32, 51.8))
                twoPath.closeSubpath()

                glyphLayer.fill(
                    twoPath,
                    with: .linearGradient(
                        Gradient(colors: [colors.logoMainStart, colors.logoMainEnd]),
                        startPoint: pt(34, 28),
                        endPoint: pt(80, 86)
                    )
                )

                // 3. 右上灵动圆点 (cx=91, cy=37, r=9)
                let dotRect = CGRect(
                    x: offsetX + 82.0 * scale,
                    y: offsetY + 28.0 * scale,
                    width: 18.0 * scale,
                    height: 18.0 * scale
                )
                let dotPath = Path(ellipseIn: dotRect)
                glyphLayer.fill(
                    dotPath,
                    with: .linearGradient(
                        Gradient(colors: [colors.logoDotStart, colors.logoDotEnd]),
                        startPoint: pt(84, 28),
                        endPoint: pt(98, 46)
                    )
                )
            }
        }
        .frame(width: size, height: size)
        .accessibilityLabel("nnDesk 品牌徽标")
    }
}
#endif
