// @author kongweiguang

import Foundation

/// 触控手势引擎输出的原子远控动作指令。
public enum PointerGestureOutput: Equatable, Sendable {
    case moveRelative(dxPts: Double, dyPts: Double)
    case moveAbsolute(point: ViewportPoint)
    case mouseButton(button: RemoteMouseButton, pressed: Bool, point: ViewportPoint?)
    case click(button: RemoteMouseButton, point: ViewportPoint?)
    case doubleClick(point: ViewportPoint?)
    case wheel(deltaX: Int32, deltaY: Int32, highResolution: Bool)
    case pinchZoom(scaleDelta: Double, focalPoint: ViewportPoint)
    case panViewport(deltaX: Double, deltaY: Double)
    case triggerHapticLongPress
    case triggerHapticDragLock
    /// 「单指滚屏」松手后进入惯性滑行，宿主视图需启动 `CADisplayLink` 按帧调用 `onMomentumTick`。
    case momentumLaunched
}

/// 8 态触控板状态机阶段枚举。
public enum PointerGesturePhase: String, Equatable, Sendable {
    case idle
    case singleTouchPending
    case relativeDragging
    case awaitingSecondTap
    case secondTapHoldPending
    case tapAndHoldDragging
    case twoFingerActive
    /// 「单指滚屏」模式单指拖动正在滚动远端内容。
    case touchScrolling
}

/// 零 UIKit 依赖的远控触控手势与四态操控仲裁状态机（`MousePointer / DirectTouch / TouchScroll / ViewOnly`）。
///
/// 核心安全红线：
/// - 在 `tapAndHoldDragging`（双击第二下按住左键拖拽）或 `DirectTouch` 单指按住拖拽期间，
///   若遭遇系统手势打断、来电、切后台或多指突入，`cancelOrInterrupt()` **无条件补发左键抬起**，杜绝远端卡死左键！
/// - 双指手势周期内经 `TwoFingerIntentLock` 只判定一次意图，杜绝缩放与滚轮逐帧横跳；
/// - 所有滚轮输出经 `WheelScrollAccumulator` 保留亚像素余数，120Hz 慢速微滚零死区。
public struct PointerGestureMachine: Sendable {
    public static let tapSlopPts: Double = 10.0
    public static let doubleTapSlopPts: Double = 24.0
    public static let doubleTapWindowMs: Int64 = 280
    public static let longPressThresholdMs: Int64 = 450
    public static let dragHoldEngageMs: Int64 = 160
    /// 「单指滚屏」模式下双指改为平移本地视口的放大阈值（对齐 OpenUU `zoomScale > 1.03`）。
    public static let touchScrollViewportPanZoomThreshold: Double = 1.03

    public internal(set) var phase: PointerGesturePhase = .idle
    public internal(set) var leftButtonHeld: Bool = false
    /// 首毫秒急停标记：惯性滑行中手指落下刹停后置位，本次抬手的轻点会被吞掉绝不误点。
    public internal(set) var touchBrakedMomentum: Bool = false
    public internal(set) var twoFingerLock = TwoFingerIntentLock()

    var downPoint: ViewportPoint = ViewportPoint()
    var lastPoint: ViewportPoint = ViewportPoint()
    var downTimeMs: Int64 = 0
    var lastMoveTimeMs: Int64 = 0
    var firstTapUpPoint: ViewportPoint = ViewportPoint()
    var firstTapUpTimeMs: Int64 = -10_000
    var longPressFired: Bool = false
    var twoFingerWheel = WheelScrollAccumulator(gain: WheelScrollGain.twoFinger)
    var touchScrollWheel = WheelScrollAccumulator(gain: WheelScrollGain.touchScroll)
    var momentum = MomentumScrollEngine()
    var twoFingerWheelPositionedCursor: Bool = false

    public init() {}

    /// 是否处于惯性滑行中（宿主视图据此决定是否保留 `CADisplayLink`）。
    public var isMomentumCoasting: Bool { momentum.isCoasting }

    /// 单指按下事件处理。
    public mutating func onSingleTouchDown(
        point: ViewportPoint,
        nowMs: Int64,
        mode: SessionInteractionMode
    ) -> [PointerGestureOutput] {
        var outputs: [PointerGestureOutput] = []
        if leftButtonHeld {
            outputs.append(.mouseButton(button: .left, pressed: false, point: nil))
            leftButtonHeld = false
        }

        downPoint = point
        lastPoint = point
        downTimeMs = nowMs
        lastMoveTimeMs = nowMs
        longPressFired = false
        twoFingerLock.reset()
        touchScrollWheel.reset()
        momentum.clearSamples()

        switch mode {
        case .viewOnly, .directTouch:
            phase = .singleTouchPending
        case .mousePointer, .touchScroll:
            // 刚急停惯性的这一指绝不与上一次轻点配对成「双击拖拽」，继续拖动应无缝接续新滚动。
            let dtFromFirstTap = nowMs - firstTapUpTimeMs
            let distFromFirstTap = hypot(point.x - firstTapUpPoint.x, point.y - firstTapUpPoint.y)
            if phase == .awaitingSecondTap
                && !touchBrakedMomentum
                && dtFromFirstTap <= Self.doubleTapWindowMs
                && distFromFirstTap <= Self.doubleTapSlopPts
            {
                phase = .secondTapHoldPending
            } else {
                phase = .singleTouchPending
            }
        }
        return outputs
    }

    /// 单指移动事件处理。
    public mutating func onSingleTouchMove(
        point: ViewportPoint,
        nowMs: Int64,
        mode: SessionInteractionMode,
        viewportZoomed: Bool
    ) -> [PointerGestureOutput] {
        let dx = point.x - lastPoint.x
        let dy = point.y - lastPoint.y
        let dt = Double(max(nowMs - lastMoveTimeMs, 1))
        let totalMove = hypot(point.x - downPoint.x, point.y - downPoint.y)
        lastPoint = point
        lastMoveTimeMs = nowMs

        if longPressFired {
            return []
        }

        switch mode {
        case .viewOnly:
            guard viewportZoomed, totalMove > 2.0 else { return [] }
            phase = .relativeDragging
            return [.panViewport(deltaX: dx, deltaY: dy)]

        case .directTouch:
            if phase == .singleTouchPending && totalMove > Self.tapSlopPts {
                phase = .tapAndHoldDragging
                leftButtonHeld = true
                touchBrakedMomentum = false
                return [
                    .moveAbsolute(point: downPoint),
                    .mouseButton(button: .left, pressed: true, point: downPoint),
                    .moveAbsolute(point: point),
                ]
            } else if phase == .tapAndHoldDragging {
                return [.moveAbsolute(point: point)]
            }
            return []

        case .touchScroll:
            return onTouchScrollMove(point: point, dx: dx, dy: dy, nowMs: nowMs, totalMove: totalMove)

        case .mousePointer:
            if phase == .secondTapHoldPending && totalMove > Self.tapSlopPts * 0.6 {
                phase = .tapAndHoldDragging
                leftButtonHeld = true
                let accel = PointerAccelerationCurve.accelerate(dxPts: dx, dyPts: dy, dtMs: dt)
                return [
                    .triggerHapticDragLock,
                    .mouseButton(button: .left, pressed: true, point: nil),
                    .moveRelative(dxPts: accel.dx, dyPts: accel.dy),
                ]
            }
            if phase == .singleTouchPending && totalMove > Self.tapSlopPts {
                phase = .relativeDragging
                touchBrakedMomentum = false
            }
            if phase == .relativeDragging || phase == .tapAndHoldDragging {
                let accel = PointerAccelerationCurve.accelerate(dxPts: dx, dyPts: dy, dtMs: dt)
                return [.moveRelative(dxPts: accel.dx, dyPts: accel.dy)]
            }
            return []
        }
    }

    /// 定时器推进检查：用于原地长按 `450ms` 触发右键，以及双击第二下按住 `160ms` 激活拖拽锁。
    public mutating func onTimerTick(
        nowMs: Int64,
        mode: SessionInteractionMode
    ) -> [PointerGestureOutput] {
        guard mode != .viewOnly, !longPressFired else { return [] }
        let elapsed = nowMs - downTimeMs

        if phase == .secondTapHoldPending && elapsed >= Self.dragHoldEngageMs {
            if mode == .mousePointer {
                phase = .tapAndHoldDragging
                leftButtonHeld = true
                return [.triggerHapticDragLock, .mouseButton(button: .left, pressed: true, point: nil)]
            }
            if mode == .touchScroll {
                phase = .tapAndHoldDragging
                leftButtonHeld = true
                return [
                    .triggerHapticDragLock,
                    .moveAbsolute(point: downPoint),
                    .mouseButton(button: .left, pressed: true, point: downPoint),
                ]
            }
        }

        // 刚急停惯性后原地按住是「停下来看内容」，不应误弹右键菜单。
        if phase == .singleTouchPending && elapsed >= Self.longPressThresholdMs && !touchBrakedMomentum {
            longPressFired = true
            phase = .idle
            let targetPt: ViewportPoint? = mode.usesAbsoluteTouchTarget ? downPoint : nil
            return [.triggerHapticLongPress, .click(button: .right, point: targetPt)]
        }
        return []
    }

    /// 单指抬起事件处理。
    public mutating func onSingleTouchUp(
        point: ViewportPoint,
        nowMs: Int64,
        mode: SessionInteractionMode
    ) -> [PointerGestureOutput] {
        defer { lastMoveTimeMs = nowMs }

        if leftButtonHeld {
            leftButtonHeld = false
            phase = .idle
            touchBrakedMomentum = false
            let releasePt: ViewportPoint? = mode.usesAbsoluteTouchTarget ? point : nil
            return [.mouseButton(button: .left, pressed: false, point: releasePt)]
        }

        if longPressFired {
            longPressFired = false
            phase = .idle
            return []
        }

        if phase == .touchScrolling {
            phase = .idle
            touchBrakedMomentum = false
            touchScrollWheel.reset()
            let launched = mode == .touchScroll && momentum.launchIfNeeded(nowMs: Double(nowMs))
            return launched ? [.momentumLaunched] : []
        }

        // 首毫秒急停后的轻点：吞掉本次单击且不留下双击配对窗口，绝不误点远端按钮。
        if touchBrakedMomentum {
            touchBrakedMomentum = false
            firstTapUpTimeMs = -10_000
            phase = .idle
            return []
        }

        guard mode != .viewOnly else {
            phase = .idle
            return []
        }

        switch phase {
        case .singleTouchPending:
            switch mode {
            case .directTouch:
                let dtFromFirst = nowMs - firstTapUpTimeMs
                let distFromFirst = hypot(point.x - firstTapUpPoint.x, point.y - firstTapUpPoint.y)
                if dtFromFirst <= Self.doubleTapWindowMs && distFromFirst <= Self.doubleTapSlopPts {
                    // 第一次轻点已发出第 1 击，此处仅补发第 2 击（由被控端按双击时间窗识别为标准双击），根除误发 3 击。
                    firstTapUpTimeMs = -10_000
                    phase = .idle
                    return [.click(button: .left, point: point)]
                }
                firstTapUpPoint = point
                firstTapUpTimeMs = nowMs
                phase = .idle
                return [.click(button: .left, point: point)]
            case .touchScroll:
                firstTapUpPoint = point
                firstTapUpTimeMs = nowMs
                phase = .awaitingSecondTap
                return [.click(button: .left, point: point)]
            case .mousePointer, .viewOnly:
                firstTapUpPoint = point
                firstTapUpTimeMs = nowMs
                phase = .awaitingSecondTap
                return [.click(button: .left, point: nil)]
            }

        case .secondTapHoldPending:
            // 第二次轻点迅速抬起：因为第一次轻点已发过单击，此处补发第二次单击组成标准双击。
            firstTapUpTimeMs = -10_000
            phase = .idle
            return [.click(button: .left, point: mode == .touchScroll ? point : nil)]

        default:
            phase = .idle
            return []
        }
    }

    /// 双指轻点触发右键单击（指针与单指滚屏模式下生效）。
    public mutating func onTwoFingerTap(mode: SessionInteractionMode) -> [PointerGestureOutput] {
        var outputs = cancelOrInterrupt()
        if mode == .mousePointer || mode == .touchScroll {
            outputs.append(.click(button: .right, point: nil))
        }
        return outputs
    }

    /// 第二根手指落下：收敛单指状态（补发左键抬起）、刹停惯性并重置双指意图锁与滚轮余数。
    public mutating func onTwoFingerBegan() -> [PointerGestureOutput] {
        let outputs = cancelOrInterrupt()
        phase = .twoFingerActive
        return outputs
    }

    /// 双指手势全部抬起结束：若本轮锁定为双指滚轮且松手速度达标则无缝启动 Snug 惯性滑行，并清空双指意图锁与滚轮余数。
    @discardableResult
    public mutating func onTwoFingerEnded(
        nowMs: Int64 = 0,
        mode: SessionInteractionMode = .mousePointer
    ) -> [PointerGestureOutput] {
        let wasLockedWheel = (phase == .twoFingerActive && twoFingerLock.intent == .lockedWheel)
        if phase == .twoFingerActive {
            phase = .idle
        }
        twoFingerLock.reset()
        twoFingerWheel.reset()
        twoFingerWheelPositionedCursor = false
        if wasLockedWheel && mode != .viewOnly && nowMs > 0 {
            touchScrollWheel.reset()
            if momentum.launchIfNeeded(nowMs: Double(nowMs)) {
                return [.momentumLaunched]
            }
        }
        momentum.clearSamples()
        return []
    }

    /// 双指手势仲裁：经意图锁一次性判定「画布捏合缩放」「远端平滑滚轮」或「本地视口平移」，周期内不再横跳。
    ///
    /// - Parameter viewportZoomed: 当前本地画布是否已放大（`> 1.03x`），用于「单指滚屏」模式下双指改为平移视口。
    public mutating func onTwoFingerGesture(
        scaleDelta: Double,
        centroidDeltaX: Double,
        centroidDeltaY: Double,
        focalPoint: ViewportPoint,
        mode: SessionInteractionMode,
        viewportZoomed: Bool = false,
        nowMs: Int64 = 0
    ) -> [PointerGestureOutput] {
        var outputs: [PointerGestureOutput] = []
        if leftButtonHeld {
            outputs.append(.mouseButton(button: .left, pressed: false, point: nil))
            leftButtonHeld = false
        }
        if phase != .twoFingerActive {
            // 宿主未显式调用 `onTwoFingerBegan` 时（如 Store 直接合成双指滚动）同样建立新的意图周期。
            twoFingerLock.reset()
            twoFingerWheel.reset()
            twoFingerWheelPositionedCursor = false
            momentum.clearSamples()
            phase = .twoFingerActive
        }

        let pansViewport = mode == .viewOnly || (mode == .touchScroll && viewportZoomed)
        let step = twoFingerLock.feed(
            scaleDelta: scaleDelta,
            dx: centroidDeltaX,
            dy: centroidDeltaY,
            translationIntent: pansViewport ? .lockedViewportPan : .lockedWheel
        )

        switch step {
        case .pending:
            break
        case .pinch(let delta):
            outputs.append(.pinchZoom(scaleDelta: delta, focalPoint: focalPoint))
        case .translate(let dx, let dy):
            if twoFingerLock.intent == .lockedViewportPan {
                outputs.append(.panViewport(deltaX: dx, deltaY: dy))
            } else {
                // 触屏直点与单指滚屏模式下，双指滚轮首次锁定时先将远端光标移至双指中心，保证滚轮精准滚在手指所在窗口。
                if !twoFingerWheelPositionedCursor && mode.usesAbsoluteTouchTarget {
                    twoFingerWheelPositionedCursor = true
                    outputs.append(.moveAbsolute(point: focalPoint))
                }
                if nowMs > 0 {
                    momentum.recordSample(dx: dx, dy: dy, nowMs: Double(nowMs))
                }
                if let wheel = twoFingerWheel.accumulate(dxPts: dx, dyPts: dy) {
                    outputs.append(.wheel(deltaX: wheel.deltaX, deltaY: wheel.deltaY, highResolution: true))
                }
            }
        }
        return outputs
    }

    /// 手势取消、系统中断、切换模式或退后台时强制收敛状态并确保释放左键、刹停惯性。
    public mutating func cancelOrInterrupt() -> [PointerGestureOutput] {
        phase = .idle
        longPressFired = false
        touchBrakedMomentum = false
        twoFingerLock.reset()
        twoFingerWheel.reset()
        twoFingerWheelPositionedCursor = false
        touchScrollWheel.reset()
        momentum.stop()
        momentum.clearSamples()
        if leftButtonHeld {
            leftButtonHeld = false
            return [.mouseButton(button: .left, pressed: false, point: nil)]
        }
        return []
    }
}
