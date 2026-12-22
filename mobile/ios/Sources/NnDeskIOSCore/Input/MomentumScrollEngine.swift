// @author kongweiguang

import Foundation

/// 单指滚屏松手速度采样点（时间单位 ms，位移单位 pt）。
public struct MomentumScrollSample: Equatable, Sendable {
    public let timeMs: Double
    public let dx: Double
    public let dy: Double

    public init(timeMs: Double, dx: Double, dy: Double) {
        self.timeMs = timeMs
        self.dx = dx
        self.dy = dy
    }
}

/// Snug 级「单指滚屏」惯性滑行物理引擎（零 UIKit 依赖，`CADisplayLink` 只负责按帧调用 `tick`）。
///
/// 参数对齐 OpenUU `MobileRemoteCanvasView` 的实测手感：
/// - 松手速度只取最近 `105ms` 窗口内的采样求平均，过滤按下初段的加速噪声；
/// - 最后一个采样距松手超过 `68ms`（手指已停稳再抬起）直接抑止惯性，杜绝「停住了还继续滑」；
/// - 主轴速度超过副轴 `2.6x` 时清零副轴，消除竖向快速轻扫时的斜向漂移；
/// - 起滑门槛 `175 pt/s`、上限 `4200 pt/s`，低于 `26 pt/s` 自动停；
/// - 衰减 `v *= 0.95^(dt*60)`，以真实帧间隔折算，60Hz 与 120Hz ProMotion 下滑行距离一致（帧率无关）。
public struct MomentumScrollEngine: Equatable, Sendable {
    public static let sampleWindowMs: Double = 105.0
    public static let staleReleaseMs: Double = 68.0
    public static let sampleRetentionMs: Double = 120.0
    public static let axisLockRatio: Double = 2.6
    public static let minLaunchSpeedPtPerSec: Double = 175.0
    public static let maxLaunchSpeedPtPerSec: Double = 4200.0
    public static let stopSpeedPtPerSec: Double = 26.0
    public static let decayPerFrameAt60Hz: Double = 0.95
    public static let minFrameDtSec: Double = 1.0 / 240.0
    public static let maxFrameDtSec: Double = 0.05

    public private(set) var isCoasting: Bool = false
    public private(set) var velocityX: Double = 0
    public private(set) var velocityY: Double = 0
    public private(set) var samples: [MomentumScrollSample] = []
    private var lastTickSec: Double?

    public init() {}

    /// 记录一次滚屏拖动位移采样，同时裁剪超过保留窗口的旧采样以保持 O(1) 内存。
    public mutating func recordSample(dx: Double, dy: Double, nowMs: Double) {
        guard dx.isFinite, dy.isFinite, nowMs.isFinite else { return }
        samples.append(MomentumScrollSample(timeMs: nowMs, dx: dx, dy: dy))
        let cutoff = nowMs - Self.sampleRetentionMs
        if samples.count > 4 {
            samples.removeAll { $0.timeMs < cutoff }
        }
    }

    /// 新一轮按下或手势被打断时清空采样，避免上一段拖动速度被误用于本次松手。
    public mutating func clearSamples() {
        samples.removeAll(keepingCapacity: true)
    }

    /// 松手时依据采样求出初速度并决定是否进入惯性滑行；返回 `true` 表示已开始滑行，需要驱动帧回调。
    public mutating func launchIfNeeded(nowMs: Double) -> Bool {
        defer { samples.removeAll(keepingCapacity: true) }
        guard let last = samples.last, nowMs - last.timeMs <= Self.staleReleaseMs else {
            return false
        }
        let recent = samples.filter { nowMs - $0.timeMs <= Self.sampleWindowMs }
        guard let first = recent.first else { return false }

        // 采样跨度至少按一帧 16ms 计，防止只有一个采样时除以极小时间得到爆炸速度。
        let spanSec = max((nowMs - first.timeMs) / 1000.0, 0.016)
        var vx = recent.reduce(0.0) { $0 + $1.dx } / spanSec
        var vy = recent.reduce(0.0) { $0 + $1.dy } / spanSec

        if abs(vy) > abs(vx) * Self.axisLockRatio {
            vx = 0
        } else if abs(vx) > abs(vy) * Self.axisLockRatio {
            vy = 0
        }

        let speed = hypot(vx, vy)
        guard speed >= Self.minLaunchSpeedPtPerSec else { return false }
        if speed > Self.maxLaunchSpeedPtPerSec {
            let ratio = Self.maxLaunchSpeedPtPerSec / speed
            vx *= ratio
            vy *= ratio
        }
        velocityX = vx
        velocityY = vy
        lastTickSec = nil
        isCoasting = true
        return true
    }

    /// 帧回调推进：返回本帧应滚动的位移（pt）；速度衰减到停止阈值以下时自动停止并返回 `nil`。
    public mutating func tick(timestampSec: Double) -> (dx: Double, dy: Double)? {
        guard isCoasting, timestampSec.isFinite else { return nil }
        let dt: Double
        if let lastTickSec {
            dt = min(max(timestampSec - lastTickSec, Self.minFrameDtSec), Self.maxFrameDtSec)
        } else {
            dt = 1.0 / 60.0
        }
        lastTickSec = timestampSec

        let decay = pow(Self.decayPerFrameAt60Hz, dt * 60.0)
        velocityX *= decay
        velocityY *= decay
        if hypot(velocityX, velocityY) < Self.stopSpeedPtPerSec {
            _ = stop()
            return nil
        }
        return (velocityX * dt, velocityY * dt)
    }

    /// 立即停止滑行（首毫秒急停、切模式、打开抽屉、退后台）；返回调用前是否正在滑行。
    @discardableResult
    public mutating func stop() -> Bool {
        let wasCoasting = isCoasting
        isCoasting = false
        velocityX = 0
        velocityY = 0
        lastTickSec = nil
        return wasCoasting
    }
}
