// @author kongweiguang

import Foundation

/// 各滚轮入口统一的位移→高分辨率滚轮增益表（单位：wheel 单位 / pt）。
///
/// 设计原因：双指滚轮、单指滚屏、妙控板/鼠标滚轮与虚拟鼠标胶囊历史上各自写死系数且极性不一，
/// 集中在此处便于对齐手感并在单测中锁定数值。
public enum WheelScrollGain {
    /// 屏幕双指同向滑动。
    public static let twoFinger: Double = 2.5
    /// 「单指滚屏」模式单指拖动与惯性滑行。
    public static let touchScroll: Double = 2.5
    /// iPadOS 妙控板双指滚动 / 外接鼠标滚轮（`UIPanGestureRecognizer` 滚动类型）。
    public static let indirectTrackpad: Double = 2.4
    /// 虚拟鼠标胶囊上下搓动滚轮。
    public static let virtualCapsule: Double = 4.2
}

/// 跨帧亚像素滚轮余数累积器（`WheelScrollAccumulator`）。
///
/// 设计原因与约束：
/// - 120Hz ProMotion 下单帧 8.3ms 的慢速滑动位移常常只有 `0.1~0.3pt`，乘以增益后仍 `< 0.5`，
///   旧实现逐帧 `rounded()` 直接取整会把每一帧都吞成 0，形成「慢慢滑完全不动」的死区；
/// - 本累积器保留每帧取整后的浮点余数并带入下一帧，保证任意帧率下「总位移 × 增益 ≈ 总滚轮量」守恒；
/// - 取整采用向零截断（`towardZero`），避免正负抖动时余数在 ±0.5 附近来回触发反向滚动；
/// - 统一自然滚动极性：手指 / 触控板向上滑（`dy < 0`）输出负 wheel（远端内容随手指上移，视图向下滚动），
///   与 iOS 原生滚动及双指滚轮保持一致，所有入口禁止再私自反号。
public struct WheelScrollAccumulator: Equatable, Sendable {
    /// 自然滚动极性符号（`+1`：wheel 与手指位移同号）。全工程唯一的滚轮极性定义源。
    public static let naturalScrollSign: Double = 1.0

    public let gain: Double
    public private(set) var remainderX: Double = 0
    public private(set) var remainderY: Double = 0

    public init(gain: Double) {
        self.gain = gain.isFinite && gain > 0 ? gain : 1.0
    }

    /// 输入本帧原始位移（pt），返回需要发送的整数滚轮量；两轴都为 0 时返回 `nil` 以免发送空滚轮包。
    public mutating func accumulate(dxPts: Double, dyPts: Double) -> (deltaX: Int32, deltaY: Int32)? {
        let safeDx = dxPts.isFinite ? dxPts : 0
        let safeDy = dyPts.isFinite ? dyPts : 0
        let rawX = remainderX + safeDx * gain * Self.naturalScrollSign
        let rawY = remainderY + safeDy * gain * Self.naturalScrollSign
        let outX = Self.clampToInt32(rawX.rounded(.towardZero))
        let outY = Self.clampToInt32(rawY.rounded(.towardZero))
        remainderX = rawX - Double(outX)
        remainderY = rawY - Double(outY)
        // 极端大位移被 Int32 夹紧时余数会爆炸，夹回单帧可表达范围内。
        remainderX = min(max(remainderX, -1.0), 1.0)
        remainderY = min(max(remainderY, -1.0), 1.0)
        if outX == 0 && outY == 0 {
            return nil
        }
        return (outX, outY)
    }

    /// 手势开始 / 结束 / 被中断时清空余数，防止上一段手势的残余被带到下一段造成「莫名多滚 1 格」。
    public mutating func reset() {
        remainderX = 0
        remainderY = 0
    }

    /// 安全夹紧到 `Int32` 可表达范围，杜绝 `Int32(_:)` 遇超大值直接崩溃。
    private static func clampToInt32(_ value: Double) -> Int32 {
        guard value.isFinite else { return 0 }
        let bounded = min(max(value, Double(Int32.min)), Double(Int32.max))
        return Int32(bounded)
    }
}
