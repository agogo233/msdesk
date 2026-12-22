// @author kongweiguang

import Foundation

/// 双指手势周期内的意图锁定子状态。
public enum TwoFingerIntent: String, Equatable, Sendable {
    /// 刚落下第二指，尚未积累足够证据。
    case undecided
    /// 锁定为本地画布捏合缩放。
    case lockedPinchZoom
    /// 锁定为远端鼠标滚轮。
    case lockedWheel
    /// 锁定为本地放大视口平移（观看模式，或单指滚屏模式下画面已放大）。
    case lockedViewportPan
}

/// 喂入一帧双指数据后的判定结果。
public enum TwoFingerIntentStep: Equatable, Sendable {
    /// 仍在判定窗口内，本帧不产生任何动作。
    case pending
    /// 应用捏合缩放（锁定瞬间携带判定期累计的缩放比，避免首段缩放被吞）。
    case pinch(scaleDelta: Double)
    /// 应用滚轮或视口平移（锁定瞬间携带判定期累计的质心位移）。
    case translate(dx: Double, dy: Double)
}

/// 双指意图锁（`undecided -> lockedPinchZoom / lockedWheel / lockedViewportPan`）。
///
/// 设计原因与约束：
/// - 旧实现逐帧比较「本帧缩放量 vs 本帧质心位移」决定缩放还是滚轮，平行滚动时手指间距的自然抖动
///   会让某些帧被判为缩放、某些帧被判为滚轮，造成画面一边滚一边忽大忽小的逐帧横跳；
/// - 本锁在一次双指手势周期内只判定一次：累计缩放偏离 `>= 5%` 且缩放证据占优则锁缩放，
///   累计质心位移 `>= 10pt` 且位移证据占优则锁平移类意图，锁定后直到所有手指抬起（`reset`）都不再改变；
/// - 判定期间不输出任何动作，锁定瞬间把累计量一次性回放，保证用户首段手势不丢。
public struct TwoFingerIntentLock: Equatable, Sendable {
    public static let pinchLockThreshold: Double = 0.035
    public static let travelLockThresholdPts: Double = 8.0
    /// 缩放证据换算系数：累计缩放偏离 × 200 与累计位移（pt）比较，决定谁占优。
    public static let pinchDominanceFactor: Double = 200.0

    public private(set) var intent: TwoFingerIntent = .undecided
    public private(set) var cumulativeScale: Double = 1.0
    public private(set) var cumulativeDx: Double = 0
    public private(set) var cumulativeDy: Double = 0

    public init() {}

    /// 新一轮双指手势开始或手势结束时清空锁定状态。
    public mutating func reset() {
        intent = .undecided
        cumulativeScale = 1.0
        cumulativeDx = 0
        cumulativeDy = 0
    }

    /// 喂入一帧双指数据。`translationIntent` 指定平移证据占优时锁定为滚轮还是视口平移。
    public mutating func feed(
        scaleDelta: Double,
        dx: Double,
        dy: Double,
        translationIntent: TwoFingerIntent
    ) -> TwoFingerIntentStep {
        let safeScale = (scaleDelta.isFinite && scaleDelta > 0) ? scaleDelta : 1.0
        let safeDx = dx.isFinite ? dx : 0
        let safeDy = dy.isFinite ? dy : 0

        switch intent {
        case .lockedPinchZoom:
            return .pinch(scaleDelta: safeScale)
        case .lockedWheel, .lockedViewportPan:
            return .translate(dx: safeDx, dy: safeDy)
        case .undecided:
            break
        }

        cumulativeScale *= safeScale
        cumulativeDx += safeDx
        cumulativeDy += safeDy
        let pinchMagnitude = abs(cumulativeScale - 1.0)
        let travel = hypot(cumulativeDx, cumulativeDy)
        let pinchEvidence = pinchMagnitude * Self.pinchDominanceFactor

        if pinchMagnitude >= Self.pinchLockThreshold && pinchEvidence >= travel {
            intent = .lockedPinchZoom
            return .pinch(scaleDelta: cumulativeScale)
        }
        if travel >= Self.travelLockThresholdPts && pinchEvidence < travel {
            intent = (translationIntent == .lockedViewportPan) ? .lockedViewportPan : .lockedWheel
            return .translate(dx: cumulativeDx, dy: cumulativeDy)
        }
        return .pending
    }
}
