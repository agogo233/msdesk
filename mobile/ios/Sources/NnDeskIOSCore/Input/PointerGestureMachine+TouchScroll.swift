// @author kongweiguang

import Foundation

// MARK: - 「单指滚屏」模式：单指拖动滚动、惯性滑行与首毫秒急停

extension PointerGestureMachine {
    /// 「单指滚屏」单指移动：
    /// - 双击第二下按住并移动 → 左键拖拽（框选 / 拖窗口），绝对坐标跟手；
    /// - 普通单指拖动越过 `tapSlop` → 先把远端指针定位到按下点（滚轮作用于手指下方的窗口），再持续输出滚轮并记录惯性采样。
    mutating func onTouchScrollMove(
        point: ViewportPoint,
        dx: Double,
        dy: Double,
        nowMs: Int64,
        totalMove: Double
    ) -> [PointerGestureOutput] {
        switch phase {
        case .secondTapHoldPending where totalMove > Self.tapSlopPts * 0.6:
            phase = .tapAndHoldDragging
            leftButtonHeld = true
            return [
                .triggerHapticDragLock,
                .moveAbsolute(point: downPoint),
                .mouseButton(button: .left, pressed: true, point: downPoint),
                .moveAbsolute(point: point),
            ]

        case .tapAndHoldDragging:
            return [.moveAbsolute(point: point)]

        case .singleTouchPending where totalMove > Self.tapSlopPts:
            // 越过轻点容差：进入滚屏。若本指是急停惯性的那一指，此处无缝接续为新的滚动而非误判点击。
            phase = .touchScrolling
            touchBrakedMomentum = false
            touchScrollWheel.reset()
            momentum.clearSamples()
            let catchUpDx = point.x - downPoint.x
            let catchUpDy = point.y - downPoint.y
            momentum.recordSample(dx: catchUpDx, dy: catchUpDy, nowMs: Double(nowMs))
            var outputs: [PointerGestureOutput] = [.moveAbsolute(point: downPoint)]
            if let wheel = touchScrollWheel.accumulate(dxPts: catchUpDx, dyPts: catchUpDy) {
                outputs.append(.wheel(deltaX: wheel.deltaX, deltaY: wheel.deltaY, highResolution: true))
            }
            return outputs

        case .touchScrolling:
            momentum.recordSample(dx: dx, dy: dy, nowMs: Double(nowMs))
            guard let wheel = touchScrollWheel.accumulate(dxPts: dx, dyPts: dy) else { return [] }
            return [.wheel(deltaX: wheel.deltaX, deltaY: wheel.deltaY, highResolution: true)]

        default:
            return []
        }
    }

    /// 首毫秒急停观察器入口：任意手指落下的第一时间调用（早于 `onSingleTouchDown`）。
    ///
    /// 若正处于惯性滑行则立即刹停并置 `touchBrakedMomentum = true`：
    /// 随后的轻点被吞掉绝不误点；继续拖动则在 `onTouchScrollMove` 中无缝接续新滚动。
    /// - Returns: 是否真的刹停了一段惯性（宿主据此停止 `CADisplayLink`）。
    @discardableResult
    public mutating func brakeMomentumOnTouchDown() -> Bool {
        guard momentum.stop() else { return false }
        touchBrakedMomentum = true
        touchScrollWheel.reset()
        return true
    }

    /// `CADisplayLink` 帧回调：推进单指滚屏或双指滚轮的惯性物理并输出滚轮；切入只读观看模式时立即停止。
    public mutating func onMomentumTick(timestampSec: Double, mode: SessionInteractionMode) -> [PointerGestureOutput] {
        guard mode != .viewOnly else {
            stopMomentum()
            return []
        }
        guard let step = momentum.tick(timestampSec: timestampSec) else {
            touchScrollWheel.reset()
            return []
        }
        guard let wheel = touchScrollWheel.accumulate(dxPts: step.dx, dyPts: step.dy) else { return [] }
        return [.wheel(deltaX: wheel.deltaX, deltaY: wheel.deltaY, highResolution: true)]
    }

    /// 无条件停止惯性滑行（打开抽屉、切模式、退后台、视图销毁）。
    public mutating func stopMomentum() {
        momentum.stop()
        momentum.clearSamples()
        touchScrollWheel.reset()
    }
}
