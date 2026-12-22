// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import QuartzCore
import SwiftUI
import UIKit
#if canImport(GameController)
import GameController
#endif

/// 远控会话多指触控、Snug 惯性滚屏、iPadOS 妙控板悬停/双指滚轮、外接蓝牙鼠标与 `GCKeyboard` 物理键盘直通交互层。
///
/// 设计原因与硬件级体验保障：
/// 1. **手指多点触控 8 态状态机**：完整接入 `PointerGestureMachine`，涵盖 4K `0.60x` 精细指针加速度、双指意图锁定（防滚轮/缩放横跳）、
///    120Hz ProMotion 亚像素 `WheelScrollAccumulator`、以及「单指滚屏 + `CADisplayLink` 惯性衰减 + 首毫秒 `MomentumBrake` 急停防误点」；
/// 2. **iPadOS 悬停与滚轮直通**：挂载 `UIHoverGestureRecognizer` 与 `UIPanGestureRecognizer`（`allowedScrollTypesMask = [.discrete, .continuous]`），
///    妙控板双指滚动同样接入 `WheelScrollAccumulator` 消除慢速微滚死区；
/// 3. **消除 iPadOS 系统灰圆点双光标**：挂载 `UIPointerInteraction` 并在可控模式下返回 `.hidden()`；
/// 4. **物理键盘零卡键与实例令牌守卫**：依托 `HardwareKeyboardTracker` 全量跟踪 `pressedHidUsages` 并为 `GCKeyboard.coalesced` 绑定实例 `UUID` 令牌。
@MainActor
public final class TouchGestureHostUIView: UIView, UIPointerInteractionDelegate {
    /// 全局单例 `GCKeyboard.coalesced?.keyboardInput` 当前绑定的视图实例令牌，杜绝旧视图 `dismantleUIView` 误清空新视图回调。
    static var activeGCKeyboardOwnerToken: UUID?

    public var store: RemoteSessionStore?
    private weak var hookedStore: RemoteSessionStore?
    /// 当前视图实例唯一令牌（与 `hardwareKeyboardTracker.ownerToken` 一致）。
    public var instanceToken: UUID { hardwareKeyboardTracker.ownerToken }
    /// 当前已按下且未释放的非修饰普通物理键集合（只读暴露供调试与测试核验）。
    public var pressedHidUsages: Set<Int32> { hardwareKeyboardTracker.pressedHidUsages }

    /// 标记上层是否期望画布作为第一响应者接收外接物理键盘事件。
    /// 当由 `true -> false`（如打开控制中心/文件抽屉、切入 `systemIme` 或切入观看模式）时，立即排空补发全部已按下物理键的 `keyUp` 与修饰键释放。
    public var isFirstResponderDesired: Bool = true {
        didSet {
            if oldValue && !isFirstResponderDesired {
                stopMomentumCoasting()
                releaseAllTrackedHardwareKeys(notifyStoreModifiers: true, deferStoreMutation: true)
            }
        }
    }

    public var isCanvasFirstResponderDesired: Bool {
        get { isFirstResponderDesired }
        set { isFirstResponderDesired = newValue }
    }

    public var onDirectTouchRipple: ((CGPoint) -> Void)?
    public var onExternalMouseDetected: (() -> Void)?
    public var onExternalKeyboardDetected: (() -> Void)?

    var gestureMachine = PointerGestureMachine()
    var hardwareKeyboardTracker = HardwareKeyboardTracker()
    var activeFingerTouches: [UITouch] = []
    var holdTask: Task<Void, Never>?
    var momentumDisplayLink: CADisplayLink?
    var twoFingerStartTimeMs: Int64 = 0
    var twoFingerMaxTouches: Int = 0
    var twoFingerPrevSpan: CGFloat = 0
    var twoFingerPrevCentroid: CGPoint = .zero
    var twoFingerTotalTravel: CGFloat = 0
    var twoFingerTotalScaleDelta: CGFloat = 0

    var previousIndirectButtons: UIEvent.ButtonMask = []
    var pressedResponderHidUsages: Set<Int32> = []
    var isReleasingHardwareKeys: Bool = false
    private var lastScrollTranslation: CGPoint = .zero
    private var indirectScrollWheel = WheelScrollAccumulator(gain: WheelScrollGain.indirectTrackpad)
    private var lastLayoutSize: CGSize = .zero

    let impactMedium = UIImpactFeedbackGenerator(style: .medium)
    let impactLight = UIImpactFeedbackGenerator(style: .light)

    var appLifecycleObservers: [any NSObjectProtocol] = []
    #if canImport(GameController)
    var gcConnectObserver: (any NSObjectProtocol)?
    var boundGCKeyboard: GCKeyboardInput?
    #endif

    public override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = NnDeskPalette.uiClear
        isOpaque = false
        isMultipleTouchEnabled = true
        isExclusiveTouch = false

        let brakeObserver = MomentumBrakeTouchObserver(target: nil, action: nil)
        brakeObserver.onFingerTouchDown = { [weak self] in
            self?.handleMomentumBrakeTouchDown()
        }
        addGestureRecognizer(brakeObserver)

        let hover = UIHoverGestureRecognizer(target: self, action: #selector(handleHover(_:)))
        addGestureRecognizer(hover)

        let scrollPan = UIPanGestureRecognizer(target: self, action: #selector(handleScrollWheelPan(_:)))
        scrollPan.allowedScrollTypesMask = [.discrete, .continuous]
        scrollPan.maximumNumberOfTouches = 0
        addGestureRecognizer(scrollPan)

        addInteraction(UIPointerInteraction(delegate: self))
        setupGameControllerKeyboardObserver()
        setupAppLifecycleKeyboardReleaseObservers()
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("TouchGestureHostUIView 仅支持纯代码构建")
    }

    public override var canBecomeFirstResponder: Bool {
        true
    }

    public override func resignFirstResponder() -> Bool {
        releaseAllTrackedHardwareKeys(notifyStoreModifiers: true)
        return super.resignFirstResponder()
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        let currentSize = bounds.size
        if lastLayoutSize != .zero,
           (abs(currentSize.width - lastLayoutSize.width) > 1.0 || abs(currentSize.height - lastLayoutSize.height) > 1.0)
        {
            stopMomentumCoasting()
        }
        lastLayoutSize = currentSize
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            stopMomentumCoasting()
            releaseAllTrackedHardwareKeys(notifyStoreModifiers: true)
            return
        }
        guard isFirstResponderDesired, !isFirstResponder else { return }
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.window != nil, self.isFirstResponderDesired, !self.isFirstResponder else { return }
                _ = self.becomeFirstResponder()
            }
        }
    }

    /// 仅在首次挂载或 `store` 实例切换时单次注册钩子（绝不在每次 `updateUIView` 重复写入字典或分配闭包）。
    func attachStoreIfNeeded(_ nextStore: RemoteSessionStore) {
        if let prev = hookedStore, prev !== nextStore {
            prev.unbindHardwareKeyReleaseHook(token: instanceToken)
            hookedStore = nil
        }
        store = nextStore
        guard hookedStore !== nextStore else { return }
        hookedStore = nextStore
        nextStore.bindHardwareKeyReleaseHook(token: instanceToken) { [weak self] in
            self?.stopMomentumCoasting()
            self?.releaseAllTrackedHardwareKeys(notifyStoreModifiers: false)
        }
        nextStore.bindMomentumBrakeHook(token: instanceToken) { [weak self] in
            self?.stopMomentumCoasting()
        }
    }

    /// 视图销毁清理：刹停惯性、释放左键锁与已按下物理键，并仅在 `GCKeyboard` 令牌匹配自身时解除全局回调。
    public func cleanupAndReleaseAll() {
        hookedStore?.unbindHardwareKeyReleaseHook(token: instanceToken)
        hookedStore = nil
        stopMomentumCoasting()
        invalidateHoldTimer()
        let cancelOutputs = gestureMachine.cancelOrInterrupt()
        dispatchOutputs(cancelOutputs)
        releaseIndirectMouseButtonsIfNeeded()
        releaseAllTrackedHardwareKeys(notifyStoreModifiers: true)
        teardownKeyboardObserversOnDismantle()
    }

    // MARK: - UIPointerInteractionDelegate（隐藏 iPadOS 默认灰圆斑避免双光标）

    public func pointerInteraction(
        _ interaction: UIPointerInteraction,
        styleFor region: UIPointerRegion
    ) -> UIPointerStyle? {
        guard let mode = store?.snapshot.interactionMode, mode != .viewOnly else {
            return nil
        }
        return UIPointerStyle.hidden()
    }

    // MARK: - iPadOS 触控板 / 蓝牙鼠标悬停与亚像素累积滚轮

    @objc private func handleHover(_ recognizer: UIHoverGestureRecognizer) {
        guard let store else { return }
        switch recognizer.state {
        case .began, .changed:
            onExternalMouseDetected?()
            let loc = recognizer.location(in: self)
            store.movePointerAbsolute(viewPoint: ViewportPoint(x: loc.x, y: loc.y))
        default:
            break
        }
    }

    @objc private func handleScrollWheelPan(_ recognizer: UIPanGestureRecognizer) {
        guard let store, store.snapshot.interactionMode != .viewOnly else { return }
        switch recognizer.state {
        case .began:
            stopMomentumCoasting()
            onExternalMouseDetected?()
            lastScrollTranslation = .zero
            indirectScrollWheel.reset()
        case .changed:
            let cur = recognizer.translation(in: self)
            let dx = Double(cur.x - lastScrollTranslation.x)
            let dy = Double(cur.y - lastScrollTranslation.y)
            lastScrollTranslation = cur
            if let wheel = indirectScrollWheel.accumulate(dxPts: dx, dyPts: dy) {
                store.sendWheel(deltaX: wheel.deltaX, deltaY: wheel.deltaY, highResolution: true)
            }
        default:
            lastScrollTranslation = .zero
            indirectScrollWheel.reset()
        }
    }

    // MARK: - 手指多点触控与外接鼠标左右中键处理

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        if isCanvasFirstResponderDesired && !isFirstResponder {
            _ = becomeFirstResponder()
        }

        if let indirect = touches.first(where: { $0.type == .indirectPointer }) {
            handleIndirectPointerTouch(indirect, event: event, ended: false)
            return
        }

        handleMomentumBrakeTouchDown()
        let previousCount = activeFingerTouches.count
        for t in touches where t.type != .indirectPointer && !activeFingerTouches.contains(t) {
            activeFingerTouches.append(t)
        }
        let count = activeFingerTouches.count
        let nowMs = Self.uptimeMs()
        guard let store else { return }
        let mode = store.snapshot.interactionMode

        if count == 1, let first = activeFingerTouches.first {
            twoFingerMaxTouches = 1
            let loc = first.location(in: self)
            let outs = gestureMachine.onSingleTouchDown(
                point: ViewportPoint(x: loc.x, y: loc.y),
                nowMs: nowMs,
                mode: mode
            )
            dispatchOutputs(outs)
            scheduleHoldTimer()
        } else if count >= 2 {
            stopMomentumCoasting()
            invalidateHoldTimer()
            twoFingerMaxTouches = max(twoFingerMaxTouches, count)
            let p0 = activeFingerTouches[0].location(in: self)
            let p1 = activeFingerTouches[1].location(in: self)
            twoFingerPrevSpan = hypot(p1.x - p0.x, p1.y - p0.y)
            twoFingerPrevCentroid = CGPoint(x: (p0.x + p1.x) * 0.5, y: (p0.y + p1.y) * 0.5)
            if previousCount < 2 {
                twoFingerStartTimeMs = nowMs
                twoFingerTotalTravel = 0
                twoFingerTotalScaleDelta = 0
                dispatchOutputs(gestureMachine.onTwoFingerBegan())
            }
        }
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        if let indirect = touches.first(where: { $0.type == .indirectPointer }) {
            handleIndirectPointerTouch(indirect, event: event, ended: false)
            return
        }

        guard let store else { return }
        let mode = store.snapshot.interactionMode
        let nowMs = Self.uptimeMs()
        let count = activeFingerTouches.count

        if count >= 2 {
            let p0 = activeFingerTouches[0].location(in: self)
            let p1 = activeFingerTouches[1].location(in: self)
            let span = hypot(p1.x - p0.x, p1.y - p0.y)
            let centroid = CGPoint(x: (p0.x + p1.x) * 0.5, y: (p0.y + p1.y) * 0.5)
            let scaleDelta = (twoFingerPrevSpan > 4.0 && span > 4.0) ? Double(span / twoFingerPrevSpan) : 1.0
            let dx = Double(centroid.x - twoFingerPrevCentroid.x)
            let dy = Double(centroid.y - twoFingerPrevCentroid.y)

            twoFingerTotalTravel += hypot(CGFloat(dx), CGFloat(dy))
            twoFingerTotalScaleDelta += abs(CGFloat(scaleDelta - 1.0))
            twoFingerPrevSpan = span
            twoFingerPrevCentroid = centroid

            let touchScrollZoomed = store.viewport.scale > PointerGestureMachine.touchScrollViewportPanZoomThreshold
            let outs = gestureMachine.onTwoFingerGesture(
                scaleDelta: scaleDelta,
                centroidDeltaX: dx,
                centroidDeltaY: dy,
                focalPoint: ViewportPoint(x: centroid.x, y: centroid.y),
                mode: mode,
                viewportZoomed: touchScrollZoomed,
                nowMs: nowMs
            )
            dispatchOutputs(outs)
        } else if count == 1, twoFingerMaxTouches <= 1, let finger = activeFingerTouches.first {
            let loc = finger.location(in: self)
            let zoomed = store.viewport.scale > 1.005 || store.viewport.bottomOccludedPts > 1.0
            let outs = gestureMachine.onSingleTouchMove(
                point: ViewportPoint(x: loc.x, y: loc.y),
                nowMs: nowMs,
                mode: mode,
                viewportZoomed: zoomed
            )
            if !outs.isEmpty {
                invalidateHoldTimer()
                dispatchOutputs(outs)
            }
        }
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        if let indirect = touches.first(where: { $0.type == .indirectPointer }) {
            handleIndirectPointerTouch(indirect, event: event, ended: true)
            return
        }

        let lastKnownPoint = touches.first?.location(in: self) ?? .zero
        activeFingerTouches.removeAll { touches.contains($0) }
        guard let store else { return }
        let mode = store.snapshot.interactionMode
        let nowMs = Self.uptimeMs()

        if activeFingerTouches.isEmpty {
            invalidateHoldTimer()
            if twoFingerMaxTouches == 2
                && (nowMs - twoFingerStartTimeMs) <= 240
                && twoFingerTotalTravel < 14.0
                && twoFingerTotalScaleDelta < 0.04
            {
                impactLight.impactOccurred()
                dispatchOutputs(gestureMachine.onTwoFingerTap(mode: mode))
            } else if twoFingerMaxTouches >= 2 {
                dispatchOutputs(gestureMachine.onTwoFingerEnded(nowMs: nowMs, mode: mode))
            } else if twoFingerMaxTouches <= 1 {
                let outs = gestureMachine.onSingleTouchUp(
                    point: ViewportPoint(x: lastKnownPoint.x, y: lastKnownPoint.y),
                    nowMs: nowMs,
                    mode: mode
                )
                dispatchOutputs(outs)
            }
            twoFingerMaxTouches = 0
        }
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        activeFingerTouches.removeAll { touches.contains($0) }
        if activeFingerTouches.isEmpty {
            stopMomentumCoasting()
            invalidateHoldTimer()
            twoFingerMaxTouches = 0
            dispatchOutputs(gestureMachine.cancelOrInterrupt())
        }
        releaseIndirectMouseButtonsIfNeeded()
    }
}

/// 包装 `TouchGestureHostUIView` 的 SwiftUI 代表视图。
@MainActor
public struct TouchGestureOverlay: UIViewRepresentable {
    public let store: RemoteSessionStore
    public let isCanvasFirstResponderDesired: Bool
    public let onDirectTouchRipple: (CGPoint) -> Void
    public let onExternalMouseDetected: () -> Void
    public let onExternalKeyboardDetected: () -> Void

    public init(
        store: RemoteSessionStore,
        isCanvasFirstResponderDesired: Bool,
        onDirectTouchRipple: @escaping (CGPoint) -> Void,
        onExternalMouseDetected: @escaping () -> Void,
        onExternalKeyboardDetected: @escaping () -> Void
    ) {
        self.store = store
        self.isCanvasFirstResponderDesired = isCanvasFirstResponderDesired
        self.onDirectTouchRipple = onDirectTouchRipple
        self.onExternalMouseDetected = onExternalMouseDetected
        self.onExternalKeyboardDetected = onExternalKeyboardDetected
    }

    public func makeUIView(context: Context) -> TouchGestureHostUIView {
        let view = TouchGestureHostUIView(frame: .zero)
        bind(to: view)
        return view
    }

    public func updateUIView(_ uiView: TouchGestureHostUIView, context: Context) {
        bind(to: uiView)
        if isCanvasFirstResponderDesired && !uiView.isFirstResponder {
            DispatchQueue.main.async { [weak uiView] in
                MainActor.assumeIsolated {
                    guard let uiView, uiView.window != nil, uiView.isFirstResponderDesired, !uiView.isFirstResponder else { return }
                    _ = uiView.becomeFirstResponder()
                }
            }
        } else if !isCanvasFirstResponderDesired && uiView.isFirstResponder {
            DispatchQueue.main.async { [weak uiView] in
                MainActor.assumeIsolated {
                    guard let uiView, !uiView.isFirstResponderDesired, uiView.isFirstResponder else { return }
                    _ = uiView.resignFirstResponder()
                }
            }
        }
    }

    public static func dismantleUIView(_ uiView: TouchGestureHostUIView, coordinator: ()) {
        uiView.cleanupAndReleaseAll()
    }

    private func bind(to view: TouchGestureHostUIView) {
        view.attachStoreIfNeeded(store)
        if view.isFirstResponderDesired != isCanvasFirstResponderDesired {
            view.isFirstResponderDesired = isCanvasFirstResponderDesired
        }
        if isCanvasFirstResponderDesired {
            view.ensureCoalescedGCKeyboardOwnershipIfNeeded()
        }
        view.onDirectTouchRipple = onDirectTouchRipple
        view.onExternalMouseDetected = onExternalMouseDetected
        view.onExternalKeyboardDetected = onExternalKeyboardDetected
    }
}
#endif
