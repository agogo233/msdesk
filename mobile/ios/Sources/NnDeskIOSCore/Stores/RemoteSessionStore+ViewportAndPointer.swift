// @author kongweiguang

import Foundation

// MARK: - 视口几何、放大态光标四边推屏、软键盘遮挡避让与指针/滚轮派发扩展

extension RemoteSessionStore {
    public func updateViewportGeometry(size: ViewportSize, bottomOccludedPts: Double) {
        let clampedOccluded = max(bottomOccludedPts, 0.0)
        if viewport.containerSize.width > 0,
           (abs(size.width - viewport.containerSize.width) > 1.0
               || abs(size.height - viewport.containerSize.height) > 1.0
               || abs(clampedOccluded - viewport.bottomOccludedPts) > 1.0)
        {
            brakeActiveMomentum()
        }
        var next = viewport
        next.containerSize = size
        next.bottomOccludedPts = clampedOccluded
        next = SessionViewportMath.clampPanBounds(state: next)
        next = SessionViewportMath.followCursorForKeyboardAvoidance(
            state: next,
            cursorNormalized: localCursorNormalized
        )
        updateViewportIfChanged(next)
    }

    public func handlePinchZoom(scaleDelta: Double, focalPoint: ViewportPoint) {
        var next = SessionViewportMath.applyPinch(
            state: viewport,
            scaleDelta: scaleDelta,
            focalPoint: focalPoint
        )
        next = SessionViewportMath.followCursorForKeyboardAvoidance(
            state: next,
            cursorNormalized: localCursorNormalized
        )
        updateViewportIfChanged(next)
    }

    public func handlePanOrTwoFingerScroll(deltaX: Double, deltaY: Double, pointerCount: Int) {
        if pointerCount >= 2 && snapshot.interactionMode != .viewOnly {
            let zoomed = viewport.scale > PointerGestureMachine.touchScrollViewportPanZoomThreshold
            let outputs = gestureMachine.onTwoFingerGesture(
                scaleDelta: 1.0,
                centroidDeltaX: deltaX,
                centroidDeltaY: deltaY,
                focalPoint: ViewportPoint(
                    x: viewport.containerSize.width * 0.5,
                    y: viewport.containerSize.height * 0.5
                ),
                mode: snapshot.interactionMode,
                viewportZoomed: zoomed
            )
            applyGestureOutputs(outputs)
        } else {
            updateViewportIfChanged(SessionViewportMath.applyPan(state: viewport, deltaX: deltaX, deltaY: deltaY))
        }
    }

    public func resetZoom() {
        var next = viewport
        next.scale = 1.0
        next.panX = 0
        next.panY = 0
        updateViewportIfChanged(
            SessionViewportMath.followCursorForKeyboardAvoidance(
                state: next,
                cursorNormalized: localCursorNormalized
            )
        )
    }

    public func movePointerRelative(dxPts: Double, dyPts: Double, dtMs: Double) {
        guard snapshot.interactionMode != .viewOnly else { return }
        let accel = PointerAccelerationCurve.accelerate(dxPts: dxPts, dyPts: dyPts, dtMs: dtMs)
        applyRelativePointerDelta(dxPts: accel.dx, dyPts: accel.dy)
    }

    /// 消费已由 `PointerGestureMachine` 完成速度加速度曲线增益后的相对位移，严格 1:1 透传不二次倍增。
    public func movePointerRelativePreAccelerated(dxPts: Double, dyPts: Double) {
        guard snapshot.interactionMode != .viewOnly else { return }
        applyRelativePointerDelta(dxPts: dxPts, dyPts: dyPts)
    }

    /// 应用相对指针位移并在放大态（`> 1.0x`）或软键盘展开态下执行四边可视边缘平滑推屏。
    private func applyRelativePointerDelta(dxPts: Double, dyPts: Double) {
        let rect = SessionViewportMath.transformedVideoRect(state: viewport)
        guard rect.width > 1.0, rect.height > 1.0 else { return }

        let du = Float(dxPts / rect.width)
        let dv = Float(dyPts / rect.height)
        let nextNorm = NormalizedPoint(
            x: localCursorNormalized.x + du,
            y: localCursorNormalized.y + dv
        )
        if localCursorNormalized != nextNorm {
            localCursorNormalized = nextNorm
        }
        updateViewportIfChanged(
            SessionViewportMath.followCursorInVisibleViewport(
                state: viewport,
                cursorNormalized: localCursorNormalized
            )
        )
        client?.sendMouseMoveUnit(
            displayId: snapshot.activeDisplayId,
            xUnit: localCursorNormalized.x,
            yUnit: localCursorNormalized.y
        )
    }

    public func movePointerAbsolute(viewPoint: ViewportPoint) {
        guard snapshot.interactionMode != .viewOnly,
              let norm = SessionViewportMath.viewPointToNormalized(state: viewport, point: viewPoint)
        else { return }
        if localCursorNormalized != norm {
            localCursorNormalized = norm
        }
        updateViewportIfChanged(
            SessionViewportMath.followCursorForKeyboardAvoidance(
                state: viewport,
                cursorNormalized: norm
            )
        )
        client?.sendMouseMoveUnit(displayId: snapshot.activeDisplayId, xUnit: norm.x, yUnit: norm.y)
    }

    public func clickMouse(_ button: RemoteMouseButton, at viewPoint: ViewportPoint? = nil) {
        guard snapshot.interactionMode != .viewOnly else { return }
        let targetNorm = resolveTargetNormalized(viewPoint: viewPoint)
        client?.sendMouseButton(
            button,
            pressed: true,
            displayId: snapshot.activeDisplayId,
            xUnit: targetNorm.x,
            yUnit: targetNorm.y
        )
        client?.sendMouseButton(
            button,
            pressed: false,
            displayId: snapshot.activeDisplayId,
            xUnit: targetNorm.x,
            yUnit: targetNorm.y
        )
        dispatchKeyboardWireCommands(stickyMachine.onPointerClickCompleted())
        updateStickyModifiersIfChanged(stickyMachine.snapshot)
    }

    public func doubleClickMouse(at viewPoint: ViewportPoint? = nil) {
        clickMouse(.left, at: viewPoint)
        clickMouse(.left, at: viewPoint)
    }

    public func setMouseButton(_ button: RemoteMouseButton, pressed: Bool, at viewPoint: ViewportPoint? = nil) {
        if pressed && snapshot.interactionMode == .viewOnly { return }
        let targetNorm = resolveTargetNormalized(viewPoint: viewPoint)
        client?.sendMouseButton(
            button,
            pressed: pressed,
            displayId: snapshot.activeDisplayId,
            xUnit: targetNorm.x,
            yUnit: targetNorm.y
        )
    }

    public func sendWheel(deltaX: Int32, deltaY: Int32, highResolution: Bool = true) {
        guard snapshot.interactionMode != .viewOnly else { return }
        client?.sendMouseWheel(deltaX: deltaX, deltaY: deltaY, highResolution: highResolution)
    }

    public func touchFloatingBall() {
        floatingBallIdle = false
    }

    public func markFloatingBallIdle() {
        floatingBallIdle = true
    }

    /// 同步最新视频真实编码像素宽高并立即重算 `fittedVideoRect`、平移夹紧边界与键盘避让（切屏/自适应虚拟屏双保险闭环入口）。
    public func updateVideoDimensions(width: Int32, height: Int32) {
        guard width > 0, height > 0 else { return }
        snapshot.videoWidth = width
        snapshot.videoHeight = height
        var next = viewport
        next.videoWidth = width
        next.videoHeight = height
        next = SessionViewportMath.clampPanBounds(state: next)
        updateViewportIfChanged(
            SessionViewportMath.followCursorForKeyboardAvoidance(
                state: next,
                cursorNormalized: localCursorNormalized
            )
        )
    }

    func updateViewportIfChanged(_ next: SessionViewportState) {
        guard viewport != next else { return }
        viewport = next
    }

    func resolveTargetNormalized(viewPoint: ViewportPoint?) -> NormalizedPoint {
        if let pt = viewPoint,
           let norm = SessionViewportMath.viewPointToNormalized(state: viewport, point: pt)
        {
            localCursorNormalized = norm
            return norm
        }
        return localCursorNormalized
    }
}
