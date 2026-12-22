// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import QuartzCore
import UIKit
import UIKit.UIGestureRecognizerSubclass

/// 被动式首毫秒触控急停观察器（`MomentumBrakeTouchObserver`）：
/// - `cancelsTouchesInView / delaysTouchesBegan / delaysTouchesEnded` 全置 `false`，且在 `touchesBegan` 首毫秒立即置 `.failed`，
///   绝不阻塞或延迟宿主视图与其他手势识别器；
/// - 当「单指滚屏」处于 `CADisplayLink` 惯性滑行中时，手指刚落下的第一毫秒即刻触发刹停并置 `touchBrakedMomentum = true`。
@MainActor
final class MomentumBrakeTouchObserver: UIGestureRecognizer {
    var onFingerTouchDown: (() -> Void)?

    override init(target: Any?, action: Selector?) {
        super.init(target: target, action: action)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesBegan(touches, with: event)
        if touches.contains(where: { $0.type != .indirectPointer }) {
            onFingerTouchDown?()
        }
        state = .failed
    }
}

/// 弱引用转发代理，消除 `CADisplayLink` 强引用 `target` 导致的视图内存泄漏闭环。
@MainActor
final class MomentumDisplayLinkProxy: NSObject {
    weak var owner: TouchGestureHostUIView?

    init(owner: TouchGestureHostUIView) {
        self.owner = owner
    }

    @objc func tick(_ link: CADisplayLink) {
        guard let owner else {
            link.invalidate()
            return
        }
        owner.handleMomentumDisplayLinkTick(link)
    }
}

// MARK: - TouchGestureHostUIView 惯性帧驱动、外接鼠标按键同步与动作分发扩展

extension TouchGestureHostUIView {
    /// 首毫秒触控落下急停入口（由 `MomentumBrakeTouchObserver` 与 `touchesBegan` 双路幂等触发）。
    func handleMomentumBrakeTouchDown() {
        if gestureMachine.brakeMomentumOnTouchDown() {
            stopMomentumDisplayLink()
        }
    }

    /// 无条件终止当前惯性滑行并销毁 `CADisplayLink`。
    func stopMomentumCoasting() {
        gestureMachine.stopMomentum()
        stopMomentumDisplayLink()
    }

    func startMomentumDisplayLinkIfNeeded() {
        guard gestureMachine.isMomentumCoasting, momentumDisplayLink == nil else { return }
        let proxy = MomentumDisplayLinkProxy(owner: self)
        let link = CADisplayLink(target: proxy, selector: #selector(MomentumDisplayLinkProxy.tick(_:)))
        link.add(to: .main, forMode: .common)
        momentumDisplayLink = link
    }

    func stopMomentumDisplayLink() {
        momentumDisplayLink?.invalidate()
        momentumDisplayLink = nil
    }

    /// `CADisplayLink` 每帧回调（兼容 60Hz 与 120Hz ProMotion 帧率无关指数衰减）。
    func handleMomentumDisplayLinkTick(_ link: CADisplayLink) {
        guard let store,
              window != nil,
              store.snapshot.phase == .streaming,
              store.snapshot.interactionMode != .viewOnly,
              store.keyboardMode == .hidden,
              store.activeDrawer == .none
        else {
            stopMomentumCoasting()
            return
        }
        let outputs = gestureMachine.onMomentumTick(
            timestampSec: link.timestamp,
            mode: store.snapshot.interactionMode
        )
        if !outputs.isEmpty {
            dispatchOutputs(outputs)
        }
        if !gestureMachine.isMomentumCoasting {
            stopMomentumDisplayLink()
        }
    }

    // MARK: - 外接蓝牙 / USB 鼠标按键同步

    func handleIndirectPointerTouch(_ touch: UITouch, event: UIEvent?, ended: Bool) {
        guard let store else { return }
        stopMomentumCoasting()
        onExternalMouseDetected?()
        let loc = touch.location(in: self)
        let vp = ViewportPoint(x: loc.x, y: loc.y)
        store.movePointerAbsolute(viewPoint: vp)

        let currentMask: UIEvent.ButtonMask = ended ? [] : (event?.buttonMask ?? [.primary])
        syncIndirectButton(.primary, remote: .left, current: currentMask, at: vp)
        syncIndirectButton(.secondary, remote: .right, current: currentMask, at: vp)
        syncIndirectButton(UIEvent.ButtonMask.button(3), remote: .middle, current: currentMask, at: vp)
        previousIndirectButtons = currentMask
    }

    private func syncIndirectButton(
        _ mask: UIEvent.ButtonMask,
        remote: RemoteMouseButton,
        current: UIEvent.ButtonMask,
        at point: ViewportPoint
    ) {
        let wasDown = previousIndirectButtons.contains(mask)
        let isDown = current.contains(mask)
        if wasDown != isDown {
            store?.setMouseButton(remote, pressed: isDown, at: point)
        }
    }

    func releaseIndirectMouseButtonsIfNeeded() {
        guard !previousIndirectButtons.isEmpty else { return }
        if previousIndirectButtons.contains(.primary) {
            store?.setMouseButton(.left, pressed: false, at: nil)
        }
        if previousIndirectButtons.contains(.secondary) {
            store?.setMouseButton(.right, pressed: false, at: nil)
        }
        if previousIndirectButtons.contains(UIEvent.ButtonMask.button(3)) {
            store?.setMouseButton(.middle, pressed: false, at: nil)
        }
        previousIndirectButtons = []
    }

    // MARK: - 长按定时器与原子手势输出分发

    func scheduleHoldTimer() {
        invalidateHoldTimer()
        holdTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 40_000_000)
                guard !Task.isCancelled, let self, let store = self.store else { break }
                let outs = self.gestureMachine.onTimerTick(
                    nowMs: Self.uptimeMs(),
                    mode: store.snapshot.interactionMode
                )
                if !outs.isEmpty {
                    self.dispatchOutputs(outs)
                }
            }
        }
    }

    func invalidateHoldTimer() {
        holdTask?.cancel()
        holdTask = nil
    }

    func dispatchOutputs(_ outputs: [PointerGestureOutput]) {
        guard let store, !outputs.isEmpty else { return }
        for out in outputs {
            switch out {
            case .moveRelative(let dxPts, let dyPts):
                // 由 PointerGestureMachine 完成一次加速度增益后直接按 1:1 逻辑点换算，绝不二次倍增。
                store.movePointerRelativePreAccelerated(dxPts: dxPts, dyPts: dyPts)
            case .moveAbsolute(let point):
                store.movePointerAbsolute(viewPoint: point)
            case .mouseButton(let button, let pressed, let point):
                store.setMouseButton(button, pressed: pressed, at: point)
            case .click(let button, let point):
                if button == .left, let pt = point, store.snapshot.interactionMode.usesAbsoluteTouchTarget {
                    onDirectTouchRipple?(CGPoint(x: pt.x, y: pt.y))
                }
                store.clickMouse(button, at: point)
            case .doubleClick(let point):
                if let pt = point, store.snapshot.interactionMode.usesAbsoluteTouchTarget {
                    onDirectTouchRipple?(CGPoint(x: pt.x, y: pt.y))
                }
                store.doubleClickMouse(at: point)
            case .wheel(let deltaX, let deltaY, let highResolution):
                store.sendWheel(deltaX: deltaX, deltaY: deltaY, highResolution: highResolution)
            case .pinchZoom(let scaleDelta, let focalPoint):
                store.handlePinchZoom(scaleDelta: scaleDelta, focalPoint: focalPoint)
            case .panViewport(let deltaX, let deltaY):
                store.handlePanOrTwoFingerScroll(deltaX: deltaX, deltaY: deltaY, pointerCount: 1)
            case .triggerHapticLongPress:
                impactMedium.impactOccurred()
            case .triggerHapticDragLock:
                impactLight.impactOccurred()
            case .momentumLaunched:
                startMomentumDisplayLinkIfNeeded()
            }
        }
    }

    static func uptimeMs() -> Int64 {
        Int64(ProcessInfo.processInfo.systemUptime * 1000.0)
    }
}
#endif
