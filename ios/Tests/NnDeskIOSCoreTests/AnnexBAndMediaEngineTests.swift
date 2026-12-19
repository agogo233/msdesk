// @author kongweiguang

import Foundation
import XCTest
@testable import NnDeskIOSCore
@testable import NnDeskIOSMedia

final class AnnexBAndMediaEngineTests: XCTestCase {
    /// 验证 H.264 Annex-B 转换：兼容 3/4 字节起始码、剥离 AUD/SPS/PPS、4 字节大端长度前缀及完整保留 `00 00 03` 防竞争字节。
    func testH264AnnexBConversionPreservesEmulationPreventionBytes() {
        var converter = AnnexBNalConverter()

        // 构造 AUD(type 9) + SPS(type 7) + PPS(type 8) + SEI(type 6) + IDR(type 5，载荷内含 `00 00 03 00` 与 `00 00 03 01`)
        let sps = Data([0x67, 0x42, 0x00, 0x1F, 0x96, 0x54])
        let pps = Data([0x68, 0xCE, 0x3C, 0x80])
        let sei = Data([0x06, 0x05, 0x02, 0xAA, 0x80])
        let idrWithEp3 = Data([0x65, 0x88, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x03, 0x01, 0x7F])

        var annexB = Data()
        annexB.append(contentsOf: [0x00, 0x00, 0x00, 0x01, 0x09, 0x10]) // 4 字节起始码 AUD
        annexB.append(contentsOf: [0x00, 0x00, 0x00, 0x01])
        annexB.append(sps)
        annexB.append(contentsOf: [0x00, 0x00, 0x01]) // 3 字节起始码 PPS
        annexB.append(pps)
        annexB.append(contentsOf: [0x00, 0x00, 0x01]) // 3 字节起始码 SEI
        annexB.append(sei)
        annexB.append(contentsOf: [0x00, 0x00, 0x00, 0x01]) // 4 字节起始码 IDR
        annexB.append(idrWithEp3)

        let out = converter.convertFrame(annexBData: annexB, codec: .h264)
        XCTAssertNotNil(out)
        guard let out else { return }

        XCTAssertTrue(out.formatDescriptionChanged)
        XCTAssertTrue(out.containsKeyframeNal)
        XCTAssertEqual(out.nalUnitCount, 2) // SEI + IDR
        XCTAssertEqual(out.parameterSets, .h264(sps: sps, pps: pps))

        // 校验第 1 个 NAL (SEI) 与第 2 个 NAL (IDR) 的 4 字节大端长度及原始字节完整无损
        var expectedPayload = Data()
        var seiLen = UInt32(sei.count).bigEndian
        withUnsafeBytes(of: &seiLen) { expectedPayload.append(contentsOf: $0) }
        expectedPayload.append(sei)
        var idrLen = UInt32(idrWithEp3.count).bigEndian
        withUnsafeBytes(of: &idrLen) { expectedPayload.append(contentsOf: $0) }
        expectedPayload.append(idrWithEp3)

        XCTAssertEqual(out.lengthPrefixedPayload, expectedPayload)

        // 后续 P 帧（type 1）不带 SPS/PPS 时复用缓存，且 `formatDescriptionChanged == false`
        let pSlice = Data([0x41, 0x9A, 0x22, 0x33])
        var pFrame = Data([0x00, 0x00, 0x00, 0x01])
        pFrame.append(pSlice)
        let pOut = converter.convertFrame(annexBData: pFrame, codec: .h264)
        XCTAssertNotNil(pOut)
        XCTAssertEqual(pOut?.formatDescriptionChanged, false)
        XCTAssertEqual(pOut?.containsKeyframeNal, false)
    }

    /// 验证 HEVC VPS/SPS/PPS 提取、参数变更检测以及缺参数集时安全丢弃孤儿 P 帧。
    func testHevcParameterSetChangeDetectionAndOrphanGuard() {
        var converter = AnnexBNalConverter()

        // 尚未收到 VPS/SPS/PPS 前喂入 TRAIL_R (nalType = 1 -> header byte0 = 0x02) 必须安全返回 nil
        let orphanP = Data([0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0xAA, 0xBB])
        XCTAssertNil(converter.convertFrame(annexBData: orphanP, codec: .hevc))

        // 喂入完整 VPS(32 -> 0x40,0x01) + SPS(33 -> 0x42,0x01) + PPS(34 -> 0x44,0x01) + IDR_W_RADL(19 -> 0x26,0x01)
        let vps = Data([0x40, 0x01, 0x0C, 0x01, 0xFF])
        let sps1 = Data([0x42, 0x01, 0x01, 0x01, 0x60, 0x10])
        let pps = Data([0x44, 0x01, 0xC1, 0x73])
        let idr = Data([0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x02, 0x99])

        func buildHevcIdr(spsData: Data) -> Data {
            var d = Data()
            for unit in [vps, spsData, pps, idr] {
                d.append(contentsOf: [0x00, 0x00, 0x00, 0x01])
                d.append(unit)
            }
            return d
        }

        let first = converter.convertFrame(annexBData: buildHevcIdr(spsData: sps1), codec: .hevc)
        XCTAssertNotNil(first)
        XCTAssertEqual(first?.formatDescriptionChanged, true)
        XCTAssertEqual(first?.containsKeyframeNal, true)
        XCTAssertEqual(first?.parameterSets, .hevc(vps: vps, sps: sps1, pps: pps))

        // 相同参数集的下一个 IDR 不应误触发重建
        let second = converter.convertFrame(annexBData: buildHevcIdr(spsData: sps1), codec: .hevc)
        XCTAssertEqual(second?.formatDescriptionChanged, false)

        // 分辨率切换导致 SPS 字节变化时，精准置位 `formatDescriptionChanged == true`
        let sps2 = Data([0x42, 0x01, 0x01, 0x01, 0x60, 0x20, 0x88])
        let third = converter.convertFrame(annexBData: buildHevcIdr(spsData: sps2), codec: .hevc)
        XCTAssertEqual(third?.formatDescriptionChanged, true)
        XCTAssertEqual(third?.parameterSets, .hevc(vps: vps, sps: sps2, pps: pps))
    }

    /// 验证 `SampleBufferVideoRendererEngine` 异步串行消费、退后台停收与回前台关键帧恢复门控。
    func testSampleBufferRendererEngineQueueAndBackgroundLifecycle() async throws {
        let engine = SampleBufferVideoRendererEngine()

        // 构造合法的 H.264 Constrained Baseline 1280x720 SPS + PPS + IDR 测试帧（确保真实 Apple CMVideoFormatDescription 解析通过）
        let h264IdrAnnexB = Data([
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x01, 0x40, 0x16, 0xE4,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0,
        ])
        let h264PAnnexB = Data([
            0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24, 0x6C,
        ])

        // 首帧前先推 P 帧应被门控忽略
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: false, timestampUs: 1_000, annexBData: h264PAnnexB)
        )
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: true, timestampUs: 16_000, annexBData: h264IdrAnnexB)
        )
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: false, timestampUs: 33_000, annexBData: h264PAnnexB)
        )

        for _ in 0..<30 where engine.renderedFrameCount < 2 {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertEqual(engine.renderedFrameCount, 2)
        XCTAssertNotNil(engine.lastConversionSnapshot)

        // 退后台暂停后投递的帧不得被消费
        engine.suspendForBackground()
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: true, timestampUs: 50_000, annexBData: h264IdrAnnexB)
        )
        try await Task.sleep(for: .milliseconds(30))
        XCTAssertEqual(engine.renderedFrameCount, 2)

        // 回前台恢复后要求先等新关键帧
        XCTAssertTrue(engine.prepareForForegroundResume())
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: false, timestampUs: 66_000, annexBData: h264PAnnexB)
        )
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: true, timestampUs: 80_000, annexBData: h264IdrAnnexB)
        )
        for _ in 0..<30 where engine.renderedFrameCount < 3 {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertEqual(engine.renderedFrameCount, 3)
    }

    /// 验证跨包独立发送的新 SPS/PPS（首包仅含参数集返回 nil，次包 IDR 必须保留 `formatDescriptionChanged == true`）。
    func testAnnexBCrossPacketParameterSetUpdateStaysDirtyUntilNextVclFrame() {
        var converter = AnnexBNalConverter()
        let sps1 = Data([0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x01, 0x40, 0x16, 0xE4])
        let sps2 = Data([0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x02, 0x80, 0xBE, 0x40])
        let pps = Data([0x68, 0xCE, 0x3C, 0x80])
        let idr = Data([0x65, 0x88, 0x84, 0x21, 0xA0])

        // 首帧带初始参数集
        var first = Data()
        for unit in [sps1, pps, idr] {
            first.append(contentsOf: [0x00, 0x00, 0x00, 0x01])
            first.append(unit)
        }
        let out1 = converter.convertFrame(annexBData: first, codec: .h264)
        XCTAssertEqual(out1?.formatDescriptionChanged, true)

        // 分辨率切换时，被控端先发独立参数集包（不含 VCL slice -> 返回 nil）
        var paramOnly = Data()
        for unit in [sps2, pps] {
            paramOnly.append(contentsOf: [0x00, 0x00, 0x00, 0x01])
            paramOnly.append(unit)
        }
        XCTAssertNil(converter.convertFrame(annexBData: paramOnly, codec: .h264))

        // 紧随其后的独立 IDR 帧必须准确感知参数集变更并消费 dirty 标志
        var nextIdr = Data([0x00, 0x00, 0x00, 0x01])
        nextIdr.append(idr)
        let out2 = converter.convertFrame(annexBData: nextIdr, codec: .h264)
        XCTAssertEqual(out2?.formatDescriptionChanged, true)
        XCTAssertEqual(out2?.parameterSets, .h264(sps: sps2, pps: pps))

        // 消费完 dirty 标志后的下一帧不再重复触发重建
        let out3 = converter.convertFrame(annexBData: nextIdr, codec: .h264)
        XCTAssertEqual(out3?.formatDescriptionChanged, false)
    }

    /// 验证 `SampleBufferVideoRendererEngine` 在 SPS 分辨率切换重建 `CMVideoFormatDescription` 时立即回调真实像素宽高。
    func testSampleBufferRendererReportsDecodedDimensionsOnFormatChange() async throws {
        final class DimensionsRecorder: @unchecked Sendable {
            private let lock = NSLock()
            private var values: [(Int32, Int32)] = []
            func append(_ w: Int32, _ h: Int32) { lock.withLock { values.append((w, h)) } }
            var snapshot: [(Int32, Int32)] { lock.withLock { values } }
        }

        let recorder = DimensionsRecorder()
        let engine = SampleBufferVideoRendererEngine()
        engine.setDecodedDimensionsChangeHandler { w, h in
            recorder.append(w, h)
        }

        // 第 1 帧：1280x720 H.264 SPS + PPS + IDR
        let idr720p = Data([
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x01, 0x40, 0x16, 0xE4,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0,
        ])
        // 第 2 帧：640x368 H.264 SPS (`pic_width_in_mbs_minus1=39, pic_height_in_map_units_minus1=22`) + PPS + IDR
        // 注意：故意传入旧包头 `width: 1280, height: 720` 以模拟切屏瞬间包头滞后，Apple CoreMedia 仍须从 SPS 提取真实 640x368！
        let idr368p = Data([
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x02, 0x80, 0xBE, 0x40,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0,
        ])

        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: 1280, height: 720, isKeyframe: true, timestampUs: 10_000, annexBData: idr720p)
        )
        for _ in 0..<30 where engine.renderedFrameCount < 1 {
            try await Task.sleep(for: .milliseconds(15))
        }
        #if canImport(CoreMedia)
        let headerW: UInt32 = 1280
        let headerH: UInt32 = 720
        #else
        let headerW: UInt32 = 640
        let headerH: UInt32 = 368
        #endif
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(codec: .h264, width: headerW, height: headerH, isKeyframe: true, timestampUs: 26_000, annexBData: idr368p)
        )
        for _ in 0..<30 where engine.renderedFrameCount < 2 {
            try await Task.sleep(for: .milliseconds(15))
        }

        let dims = recorder.snapshot
        XCTAssertGreaterThanOrEqual(dims.count, 2)
        if dims.count >= 2 {
            XCTAssertEqual(dims[0].0, 1280)
            XCTAssertEqual(dims[0].1, 720)
            XCTAssertEqual(dims[1].0, 640)
            XCTAssertEqual(dims[1].1, 368)
        }
    }

    /// 无头样例构造只是诊断成功，不能冒充真实渲染输出并推进光标呈现边界。
    func testHeadlessRendererDoesNotEmitRenderedFrameCallback() async throws {
        final class RenderedRecorder: @unchecked Sendable {
            private let lock = NSLock()
            private var values: [(Int32, UInt64, UInt64)] = []

            func append(_ displayId: Int32, _ frameSeq: UInt64, _ generation: UInt64) {
                lock.withLock { values.append((displayId, frameSeq, generation)) }
            }

            var snapshot: [(Int32, UInt64, UInt64)] {
                lock.withLock { values }
            }
        }

        let recorder = RenderedRecorder()
        let engine = SampleBufferVideoRendererEngine()
        engine.setRenderedFrameHandler { displayId, frameSeq, generation in
            recorder.append(displayId, frameSeq, generation)
        }
        let idr = Data([
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x1F, 0xDA, 0x01, 0x40, 0x16, 0xE4,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0,
        ])
        engine.enqueueEncodedFrame(
            EncodedVideoFramePacket(
                codec: .h264,
                width: 1280,
                height: 720,
                isKeyframe: true,
                timestampUs: 16_000,
                annexBData: idr,
                displayId: 3,
                frameSeq: 42,
                connectionGeneration: 7
            )
        )
        for _ in 0..<30 where engine.renderedFrameCount < 1 {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertEqual(engine.renderedFrameCount, 1)
        XCTAssertTrue(recorder.snapshot.isEmpty)
    }

    /// enqueue 只进入 pending；必须等单调显示时间到达且 PTS 已映射到期，才返回对应身份。
    func testPresentationTrackerWaitsForRealDisplayProgress() {
        var tracker = PresentationProgressTracker()
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, frameSeq: 42),
            enqueuedUptimeUs: 10_000
        )

        XCTAssertEqual(tracker.pendingCount, 1)
        XCTAssertTrue(tracker.acknowledge(presentedUptimeUs: 9_999).isEmpty)
        let acknowledged = tracker.acknowledge(presentedUptimeUs: 10_000)
        XCTAssertEqual(acknowledged.count, 1)
        XCTAssertEqual(acknowledged[0].displayId, 3)
        XCTAssertEqual(acknowledged[0].frameSeq, 42)
        XCTAssertEqual(acknowledged[0].connectionGeneration, 7)
        XCTAssertEqual(acknowledged[0].presentationTimestampUs, 1_000)
        XCTAssertEqual(tracker.pendingCount, 0)
        XCTAssertTrue(tracker.acknowledge(presentedUptimeUs: 10_000).isEmpty)
    }

    /// 未来 PTS 不能被后续帧跳过；尚未到期的身份必须继续等待显示时间。
    func testPresentationTrackerPreservesPtsAndBurstOrdering() {
        var tracker = PresentationProgressTracker()
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, frameSeq: 1),
            enqueuedUptimeUs: 10_000
        )
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 2_000, frameSeq: 2),
            enqueuedUptimeUs: 10_016
        )

        let firstTick = tracker.acknowledge(presentedUptimeUs: 10_016)
        XCTAssertEqual(firstTick.map(\.frameSeq), [1])
        XCTAssertEqual(tracker.pendingCount, 1)
        XCTAssertTrue(tracker.acknowledge(presentedUptimeUs: 10_017).isEmpty)
        let secondTick = tracker.acknowledge(presentedUptimeUs: 11_000)
        XCTAssertEqual(secondTick.map(\.frameSeq), [2])
        XCTAssertEqual(tracker.pendingCount, 0)
    }

    /// 强显示输出合并所有已到期身份并只发最高 frameSeq；旧 cutoff 之后的第三帧必须留待下次显示推进。
    func testPresentationTrackerCoalescesEligibleFramesAndKeepsPostCutoffPending() {
        var tracker = PresentationProgressTracker()
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, frameSeq: 1),
            enqueuedUptimeUs: 10_000
        )
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_001, frameSeq: 2),
            enqueuedUptimeUs: 10_016
        )
        // 第三帧的入队时间晚于本次观察 cutoff，不能被旧显示采样提前确认。
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_002, frameSeq: 3),
            enqueuedUptimeUs: 10_032
        )

        let coalesced = tracker.acknowledge(presentedUptimeUs: 10_016, coalescing: true)
        XCTAssertEqual(coalesced.map(\.frameSeq), [2])
        XCTAssertEqual(tracker.pendingCount, 1)

        let nextAdvance = tracker.acknowledge(presentedUptimeUs: 10_032, coalescing: true)
        XCTAssertEqual(nextAdvance.map(\.frameSeq), [3])
        XCTAssertEqual(tracker.pendingCount, 0)

        // 迟到的低序号不得让已确认边界回退。
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_003, frameSeq: 2),
            enqueuedUptimeUs: 10_048
        )
        XCTAssertTrue(tracker.acknowledge(presentedUptimeUs: 10_048, coalescing: true).isEmpty)
        XCTAssertEqual(tracker.pendingCount, 0)
    }

    /// 旧系统没有强显示缓冲信号时仍逐帧保守确认，不把高 FPS 积压一次性跳到最新帧。
    func testPresentationTrackerLegacyFallbackRemainsConservative() {
        var tracker = PresentationProgressTracker()
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, frameSeq: 1),
            enqueuedUptimeUs: 10_000
        )
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_001, frameSeq: 2),
            enqueuedUptimeUs: 10_016
        )

        let firstTick = tracker.acknowledge(presentedUptimeUs: 10_016, coalescing: false)
        XCTAssertEqual(firstTick.map(\.frameSeq), [1])
        XCTAssertEqual(tracker.pendingCount, 1)
        let secondTick = tracker.acknowledge(presentedUptimeUs: 10_017, coalescing: false)
        XCTAssertEqual(secondTick.map(\.frameSeq), [2])
        XCTAssertEqual(tracker.pendingCount, 0)
    }

    /// flush／代次变化清空旧身份，另一 display 的未来帧不会被本 display 的进度释放。
    func testPresentationTrackerInvalidateAndDisplayIsolation() {
        var tracker = PresentationProgressTracker()
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, displayId: 1, frameSeq: 10),
            enqueuedUptimeUs: 10_000
        )
        tracker.enqueue(
            frame: presentationFrame(timestampUs: 20_000, displayId: 2, frameSeq: 20),
            enqueuedUptimeUs: 10_000
        )
        let firstTick = tracker.acknowledge(presentedUptimeUs: 10_000)
        XCTAssertEqual(firstTick.map(\.displayId), [1])
        XCTAssertEqual(tracker.pendingCount, 1)

        let oldGeneration = tracker.generation
        tracker.invalidate()
        XCTAssertNotEqual(tracker.generation, oldGeneration)
        XCTAssertEqual(tracker.pendingCount, 0)
        XCTAssertTrue(tracker.acknowledge(presentedUptimeUs: 30_000).isEmpty)

        tracker.enqueue(
            frame: presentationFrame(timestampUs: 1_000, displayId: 2, frameSeq: 21),
            enqueuedUptimeUs: 40_000
        )
        let newGenerationFrame = tracker.acknowledge(presentedUptimeUs: 40_000)
        XCTAssertEqual(newGenerationFrame.map(\.frameSeq), [21])
        XCTAssertEqual(newGenerationFrame[0].rendererGeneration, tracker.generation)
    }

    private func presentationFrame(
        timestampUs: UInt64,
        displayId: Int32 = 3,
        frameSeq: UInt64,
        generation: UInt64 = 7
    ) -> EncodedVideoFramePacket {
        EncodedVideoFramePacket(
            codec: .h264,
            width: 16,
            height: 16,
            isKeyframe: true,
            timestampUs: timestampUs,
            annexBData: Data([0x65]),
            displayId: displayId,
            frameSeq: frameSeq,
            connectionGeneration: generation
        )
    }
}
