// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import AVFoundation
import CoreGraphics
import NnDeskIOSCore
import NnDeskIOSMedia
import SwiftUI
import UIKit

/// 直接以 `AVSampleBufferDisplayLayer` 作为根 CALayer 的轻量宿主视图。
@MainActor
public final class SampleBufferLayerStageView: UIView {
    public override class var layerClass: AnyClass {
        AVSampleBufferDisplayLayer.self
    }

    /// 强类型访问底层 `AVSampleBufferDisplayLayer`（仅交由 `SampleBufferVideoRendererEngine` 通过 `sampleBufferRenderer` 喂帧）。
    public var sampleBufferLayer: AVSampleBufferDisplayLayer {
        // swiftlint:disable:next force_cast
        layer as! AVSampleBufferDisplayLayer
    }

    public override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = NnDeskPalette.uiClear
        isOpaque = false
        isUserInteractionEnabled = false
        sampleBufferLayer.videoGravity = .resizeAspect
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("SampleBufferLayerStageView 仅支持纯代码初始化")
    }
}

/// 保持硬解图层基准边界恒定、通过 `CGAffineTransform` 实现无级缩放与键盘避让上移的视频承载容器。
///
/// 设计原因与根因保障：
/// - 若在双指捏合缩放或弹起底部键盘时直接修改 `AVSampleBufferDisplayLayer` 的 `frame/bounds`，
///   会诱发 CoreAnimation 重排与解码器缓冲区抖动，甚至把 16:9 远端桌面缩成邮票大小；
/// - 本容器让内部 `stageView` 始终维持 `1.0x` 全屏等比基准尺寸（`fittedVideoRect`），
///   仅用仿射矩阵 `CGAffineTransform(a: scale, b: 0, c: 0, d: scale, tx: panX, ty: effectiveTranslateY)` 平移缩放，
///   确保屏幕成像矩形与 `SessionViewportMath.transformedVideoRect` 达到 `0.0pt` 像素级重合，且硬解器零重建。
@MainActor
public final class SampleBufferVideoContainerView: UIView {
    public let stageView = SampleBufferLayerStageView(frame: .zero)
    private var lastBaseSize: CGSize = .zero
    private var lastContainerSize: CGSize = .zero

    public override init(frame: CGRect) {
        super.init(frame: frame)
        clipsToBounds = true
        isOpaque = true
        isUserInteractionEnabled = false
        addSubview(stageView)
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("SampleBufferVideoContainerView 仅支持纯代码初始化")
    }

    /// 同步视口几何状态至基准尺寸与硬件合成仿射变换矩阵。
    public func applyViewport(_ viewport: SessionViewportState, backdropColor: UIColor) {
        if backgroundColor != backdropColor {
            backgroundColor = backdropColor
        }

        let fullContainer = CGSize(
            width: max(viewport.containerSize.width, 1.0),
            height: max(viewport.containerSize.height, 1.0)
        )
        let baseRect = SessionViewportMath.fittedVideoRect(
            container: viewport.containerSize,
            videoWidth: viewport.videoWidth,
            videoHeight: viewport.videoHeight
        )
        let targetBaseSize = CGSize(
            width: max(baseRect.width, 1.0),
            height: max(baseRect.height, 1.0)
        )

        if abs(targetBaseSize.width - lastBaseSize.width) > 0.5
            || abs(targetBaseSize.height - lastBaseSize.height) > 0.5
            || abs(fullContainer.width - lastContainerSize.width) > 0.5
            || abs(fullContainer.height - lastContainerSize.height) > 0.5
        {
            // 更新未变换 bounds 前先暂时还原单位矩阵，遵守 UIKit `frame` 未定义约束
            let savedTransform = stageView.transform
            stageView.transform = .identity
            stageView.bounds = CGRect(origin: .zero, size: targetBaseSize)
            stageView.center = CGPoint(x: fullContainer.width * 0.5, y: fullContainer.height * 0.5)
            stageView.transform = savedTransform
            lastBaseSize = targetBaseSize
            lastContainerSize = fullContainer
        }

        let scale = CGFloat(viewport.scale)
        let tx = CGFloat(viewport.panX)
        let ty = CGFloat(viewport.effectiveTranslateY)
        let targetTransform = CGAffineTransform(a: scale, b: 0, c: 0, d: scale, tx: tx, ty: ty)
        if stageView.transform != targetTransform {
            stageView.transform = targetTransform
        }
    }
}

/// 包装 `AVSampleBufferDisplayLayer` 零拷贝硬件渲染管线的 SwiftUI 代表视图。
///
/// 严格遵守 iOS 17+ 门禁：本层绝不直接调用已废弃的旧图层送帧接口，
/// 统一将 `sampleBufferLayer` 绑定至 `SampleBufferVideoRendererEngine` 内部的 `sampleBufferRenderer`。
@MainActor
public struct SampleBufferVideoView: UIViewRepresentable {
    @Environment(\.nnDeskColors) private var colors

    public let viewport: SessionViewportState
    public let videoRenderer: any VideoRendererEngineProtocol

    public init(
        viewport: SessionViewportState,
        videoRenderer: any VideoRendererEngineProtocol
    ) {
        self.viewport = viewport
        self.videoRenderer = videoRenderer
    }

    @MainActor
    public final class Coordinator {
        weak var boundEngine: SampleBufferVideoRendererEngine?
        weak var boundLayer: AVSampleBufferDisplayLayer?
    }

    public func makeCoordinator() -> Coordinator {
        Coordinator()
    }

    public func makeUIView(context: Context) -> SampleBufferVideoContainerView {
        let view = SampleBufferVideoContainerView(frame: .zero)
        let layer = view.stageView.sampleBufferLayer
        if let engine = videoRenderer as? SampleBufferVideoRendererEngine {
            engine.attachDisplayLayer(layer)
            context.coordinator.boundEngine = engine
            context.coordinator.boundLayer = layer
        }
        view.applyViewport(viewport, backdropColor: colors.uiVideoCanvasBackdrop)
        return view
    }

    public func updateUIView(_ uiView: SampleBufferVideoContainerView, context: Context) {
        let layer = uiView.stageView.sampleBufferLayer
        if let engine = videoRenderer as? SampleBufferVideoRendererEngine,
           context.coordinator.boundEngine !== engine || context.coordinator.boundLayer !== layer
        {
            context.coordinator.boundEngine?.detachDisplayLayer(context.coordinator.boundLayer)
            engine.attachDisplayLayer(layer)
            context.coordinator.boundEngine = engine
            context.coordinator.boundLayer = layer
        }
        uiView.applyViewport(viewport, backdropColor: colors.uiVideoCanvasBackdrop)
    }

    public static func dismantleUIView(_ uiView: SampleBufferVideoContainerView, coordinator: Coordinator) {
        coordinator.boundEngine?.detachDisplayLayer(coordinator.boundLayer ?? uiView.stageView.sampleBufferLayer)
        coordinator.boundEngine = nil
        coordinator.boundLayer = nil
    }
}
#endif
