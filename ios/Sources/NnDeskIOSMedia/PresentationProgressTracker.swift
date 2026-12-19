// @author kongweiguang

import Foundation
import NnDeskIOSCore

/// 已进入真实 `AVSampleBufferVideoRenderer`，但尚未获得显示进度确认的帧身份。
/// `eligibleAfterUptimeUs` 使用手机单调时钟，避免把被控端 Unix PTS 直接当成本机显示时间。
struct PresentationPendingFrame: Equatable {
    let displayId: Int32
    let frameSeq: UInt64
    let connectionGeneration: UInt64
    let presentationTimestampUs: UInt64
    let eligibleAfterUptimeUs: UInt64
    let rendererGeneration: UInt64
}

/// 一次真实输出观察的截止时间与平台能力；强显示缓冲信号才允许合并确认。
struct PresentationOutputObservation {
    let cutoffUptimeUs: UInt64
    let coalesceEligible: Bool
}

/// 与 AVFoundation 解耦的呈现进度状态机，供 Linux 单测直接验证边界、 flush 和代次语义。
///
/// 强显示输出信号会合并所有已到期身份并只发每流最高 frameSeq；旧系统回退仍每流每 tick
/// 最多确认一帧。乱序或未来 PTS 不会被提前确认，flush 和代次变化只丢弃身份。
struct PresentationProgressTracker {
    static let maxPendingFrames = 256

    private struct StreamKey: Hashable {
        let displayId: Int32
        let connectionGeneration: UInt64
        let rendererGeneration: UInt64
    }

    private(set) var generation: UInt64 = 0
    private var pendingFrames: [PresentationPendingFrame] = []
    private var clockOffsetUs: Int64?
    private var lastPresentedUptimeUs: UInt64 = 0
    private var lastAcknowledgedFrameSeq: [StreamKey: UInt64] = [:]

    var pendingCount: Int {
        pendingFrames.count
    }

    /// attach、detach、flush、后台挂起和 reset 共用此失效屏障。
    mutating func invalidate() {
        generation &+= 1
        pendingFrames.removeAll(keepingCapacity: false)
        clockOffsetUs = nil
        lastPresentedUptimeUs = 0
        lastAcknowledgedFrameSeq.removeAll(keepingCapacity: false)
    }

    /// 只暂存真实 renderer enqueue 后的身份；此方法没有回调副作用。
    mutating func enqueue(frame: EncodedVideoFramePacket, enqueuedUptimeUs: UInt64) {
        if pendingFrames.count >= Self.maxPendingFrames {
            // 丢弃最旧待确认身份但不回执，避免无限增长或把丢帧伪装成呈现。
            pendingFrames.removeFirst()
        }

        let sourcePts = Self.clampedInt64(frame.timestampUs)
        let received = Self.clampedInt64(enqueuedUptimeUs)
        if clockOffsetUs == nil {
            // 首帧建立被控端 PTS 到手机单调时钟的相对映射；后续保留源帧时间间隔。
            clockOffsetUs = Self.clampedSubtract(received, sourcePts)
        }
        let normalizedPts = Self.clampedAdd(sourcePts, clockOffsetUs ?? 0)
        let normalizedUs = normalizedPts <= 0 ? 0 : UInt64(normalizedPts)
        pendingFrames.append(
            PresentationPendingFrame(
                displayId: frame.displayId,
                frameSeq: frame.frameSeq,
                connectionGeneration: frame.connectionGeneration,
                presentationTimestampUs: frame.timestampUs,
                eligibleAfterUptimeUs: max(enqueuedUptimeUs, normalizedUs),
                rendererGeneration: generation
            )
        )
    }

    /// 只有单调前进的显示时间才可确认帧；`eligibleAfterUptimeUs` 已包含入队时间，
    /// 因此观察截止时间之后提交的身份会原样留在队列中，等待下一次显示推进。
    mutating func acknowledge(
        presentedUptimeUs: UInt64,
        coalescing: Bool = true
    ) -> [PresentationPendingFrame] {
        guard presentedUptimeUs > lastPresentedUptimeUs else { return [] }
        lastPresentedUptimeUs = presentedUptimeUs
        return coalescing
            ? acknowledgeCoalesced(cutoffUptimeUs: presentedUptimeUs)
            : acknowledgeConservative(cutoffUptimeUs: presentedUptimeUs)
    }

    /// 强显示输出下，每流清除所有已到期身份，但只发射最高 frameSeq，避免旧边界回跳。
    private mutating func acknowledgeCoalesced(cutoffUptimeUs: UInt64) -> [PresentationPendingFrame] {
        var eligibleByStream: [StreamKey: [PresentationPendingFrame]] = [:]
        var streamOrder: [StreamKey] = []
        var remaining: [PresentationPendingFrame] = []
        for candidate in pendingFrames {
            let key = Self.streamKey(for: candidate)
            guard candidate.eligibleAfterUptimeUs <= cutoffUptimeUs else {
                remaining.append(candidate)
                continue
            }
            if eligibleByStream[key] == nil {
                streamOrder.append(key)
            }
            eligibleByStream[key, default: []].append(candidate)
        }
        pendingFrames = remaining

        var acknowledged: [PresentationPendingFrame] = []
        for key in streamOrder {
            guard let highest = eligibleByStream[key]?.max(by: { $0.frameSeq < $1.frameSeq }) else {
                continue
            }
            if let previous = lastAcknowledgedFrameSeq[key], highest.frameSeq <= previous {
                continue
            }
            lastAcknowledgedFrameSeq[key] = highest.frameSeq
            acknowledged.append(highest)
        }
        return acknowledged
    }

    /// iOS 17.0~17.3 的保守路径：每流每 tick 最多移除并确认一个最老的已到期身份。
    private mutating func acknowledgeConservative(cutoffUptimeUs: UInt64) -> [PresentationPendingFrame] {
        var acknowledged: [PresentationPendingFrame] = []
        var visitedStreams: Set<StreamKey> = []
        var index = 0
        while index < pendingFrames.count {
            let candidate = pendingFrames[index]
            let key = Self.streamKey(for: candidate)
            if visitedStreams.contains(key) {
                index += 1
                continue
            }
            visitedStreams.insert(key)
            guard candidate.eligibleAfterUptimeUs <= cutoffUptimeUs else {
                index += 1
                continue
            }
            pendingFrames.remove(at: index)
            if let previous = lastAcknowledgedFrameSeq[key], candidate.frameSeq <= previous {
                continue
            }
            lastAcknowledgedFrameSeq[key] = candidate.frameSeq
            acknowledged.append(candidate)
            // 不递增 index：下一帧补位后继续检查其他 display，同一流本 tick 不再确认。
        }
        return acknowledged
    }

    private static func streamKey(for frame: PresentationPendingFrame) -> StreamKey {
        StreamKey(
            displayId: frame.displayId,
            connectionGeneration: frame.connectionGeneration,
            rendererGeneration: frame.rendererGeneration
        )
    }

    private static func clampedInt64(_ value: UInt64) -> Int64 {
        Int64(min(value, UInt64(Int64.max)))
    }

    private static func clampedAdd(_ lhs: Int64, _ rhs: Int64) -> Int64 {
        let (result, overflow) = lhs.addingReportingOverflow(rhs)
        if overflow {
            return rhs >= 0 ? Int64.max : Int64.min
        }
        return result
    }

    private static func clampedSubtract(_ lhs: Int64, _ rhs: Int64) -> Int64 {
        let (result, overflow) = lhs.subtractingReportingOverflow(rhs)
        if overflow {
            return rhs >= 0 ? Int64.min : Int64.max
        }
        return result
    }
}
