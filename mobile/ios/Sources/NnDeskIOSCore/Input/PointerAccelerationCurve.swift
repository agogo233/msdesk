// @author kongweiguang

import Foundation

/// 分段平滑指针速度加速度曲线（对齐 `design-mobile.md` §4.2，并补齐 4K 远端精细档）：
/// - 精细档 `<= 0.35 pt/ms`：`0.60x` 降速增益，4K 远端屏上手指慢挪也能 1px 级点中小按钮；
/// - 过渡档 `0.35 .. 0.4 pt/ms`：`0.60x -> 1.0x` 线性衔接，避免增益突变造成光标顿挫；
/// - 中速 `0.4 .. 2.2 pt/ms`：`1.0x -> 2.8x` 线性平滑爬升；
/// - 高速 `>= 2.2 pt/ms`：封顶 `2.8x`，防止光标失控飞出视野。
public enum PointerAccelerationCurve {
    public static let fineSpeedThresholdPtPerMs: Double = 0.35
    public static let fineGain: Double = 0.60
    public static let lowSpeedThresholdPtPerMs: Double = 0.4
    public static let highSpeedCapPtPerMs: Double = 2.2
    public static let maxGain: Double = 2.8

    /// 根据位移与采样间隔计算加速增益系数 `[0.6, 2.8]`。
    ///
    /// 约束：采样间隔 `<= 0.1ms` 或零位移时无法可靠测速，返回中性 `1.0`，绝不放大噪声。
    public static func gain(distancePts: Double, dtMs: Double) -> Double {
        guard distancePts > 0, dtMs > 0.1, distancePts.isFinite, dtMs.isFinite else { return 1.0 }
        let speed = distancePts / dtMs
        if speed <= fineSpeedThresholdPtPerMs {
            return fineGain
        }
        if speed < lowSpeedThresholdPtPerMs {
            let t = (speed - fineSpeedThresholdPtPerMs) / (lowSpeedThresholdPtPerMs - fineSpeedThresholdPtPerMs)
            return fineGain + t * (1.0 - fineGain)
        }
        if speed >= highSpeedCapPtPerMs {
            return maxGain
        }
        let progress = (speed - lowSpeedThresholdPtPerMs) / (highSpeedCapPtPerMs - lowSpeedThresholdPtPerMs)
        return 1.0 + progress * (maxGain - 1.0)
    }

    /// 对原始触控位移增量应用加速度曲线。
    public static func accelerate(dxPts: Double, dyPts: Double, dtMs: Double) -> (dx: Double, dy: Double) {
        let dist = hypot(dxPts, dyPts)
        let factor = gain(distancePts: dist, dtMs: dtMs)
        return (dxPts * factor, dyPts * factor)
    }
}
