// @author kongweiguang

import Foundation

/// H.264 / HEVC 参数集快照，供 `CMVideoFormatDescription` 创建与动态变更重建使用。
public enum VideoParameterSets: Equatable, Sendable {
    case h264(sps: Data, pps: Data)
    case hevc(vps: Data, sps: Data, pps: Data)
}

/// 单帧 Annex-B 字节流转换为 AVCC / HVCC 4 字节大端长度格式的输出结果。
public struct AnnexBConversionOutput: Equatable, Sendable {
    public let codec: EncodedVideoCodec
    /// 4 字节大端长度前缀拼接的 VCL / SEI NAL 单元载荷（可直接包装进 `CMBlockBuffer`）。
    public let lengthPrefixedPayload: Data
    /// 当前生效的完整参数集（SPS/PPS 或 VPS/SPS/PPS）。
    public let parameterSets: VideoParameterSets
    /// 本帧是否首次齐备参数集或发生了分辨率/编码参数变更（为 `true` 时需重建 `CMVideoFormatDescription`）。
    public let formatDescriptionChanged: Bool
    /// 从 NAL 头部真实识别出的 IRAP / IDR 关键帧标志。
    public let containsKeyframeNal: Bool
    /// 转换出的有效 VCL / SEI NAL 单元数量。
    public let nalUnitCount: Int

    public init(
        codec: EncodedVideoCodec,
        lengthPrefixedPayload: Data,
        parameterSets: VideoParameterSets,
        formatDescriptionChanged: Bool,
        containsKeyframeNal: Bool,
        nalUnitCount: Int
    ) {
        self.codec = codec
        self.lengthPrefixedPayload = lengthPrefixedPayload
        self.parameterSets = parameterSets
        self.formatDescriptionChanged = formatDescriptionChanged
        self.containsKeyframeNal = containsKeyframeNal
        self.nalUnitCount = nalUnitCount
    }
}

/// 零平台依赖的高性能 Annex-B -> AVCC / HVCC 转换状态机。
///
/// 设计原因与约束：
/// - 桌面被控端通过 QUIC 推送标准 Annex-B 字节流（`00 00 01` 或 `00 00 00 01` 起始码），
///   而 Apple `VideoToolbox` / `AVSampleBufferVideoRenderer` 强制要求：
///   1) `SPS/PPS(/VPS)` 剥离出带外构造 `CMVideoFormatDescription`；
///   2) 帧载荷采用 4 字节大端长度前缀（AVCC / HVCC）且不能混入起始码或参数集；
///   3) NAL 载荷内部的防竞争字节 `00 00 03` 必须原封不动保留给硬件解码器硬件剥离。
public struct AnnexBNalConverter: Sendable {
    private var cachedH264Sps: Data?
    private var cachedH264Pps: Data?
    private var cachedHevcVps: Data?
    private var cachedHevcSps: Data?
    private var cachedHevcPps: Data?
    private var activeCodec: EncodedVideoCodec?
    private var emittedFormatOnce: Bool = false
    /// 持久参数集脏标志：当独立参数集包（无 VCL）更新了 SPS/PPS/VPS 时跨包保留脏态，
    /// 确保紧随其后的 IDR 帧必然触发 `formatDescriptionChanged = true` 重建 `CMVideoFormatDescription`。
    private var parameterSetsDirty: Bool = false

    public init() {}

    /// 重置缓存的参数集（用于切换显示器、编码器切换或解码会话销毁重连）。
    public mutating func reset() {
        cachedH264Sps = nil
        cachedH264Pps = nil
        cachedHevcVps = nil
        cachedHevcSps = nil
        cachedHevcPps = nil
        activeCodec = nil
        emittedFormatOnce = false
        parameterSetsDirty = false
    }

    /// 扫描单帧 Annex-B 数据中的全部 NAL 单元，兼容 3 字节与 4 字节起始码，完整保留 `00 00 03` 防竞争字节。
    public static func splitAnnexBNalUnits(_ data: Data) -> [Range<Int>] {
        let count = data.count
        guard count >= 4 else { return [] }

        return data.withUnsafeBytes { rawBuffer -> [Range<Int>] in
            guard let base = rawBuffer.bindMemory(to: UInt8.self).baseAddress else {
                return []
            }

            var nalPayloadStarts: [Int] = []
            var startCodePositions: [Int] = []

            var i = 0
            while i + 2 < count {
                if base[i] == 0x00 && base[i + 1] == 0x00 {
                    if base[i + 2] == 0x01 {
                        // 若前一个字节也是 0x00（且未被前一个起始码消费），归并为 4 字节起始码 `00 00 00 01`。
                        let codeStart = (i > 0 && base[i - 1] == 0x00 && (nalPayloadStarts.last ?? 0) <= i - 1)
                            ? (i - 1)
                            : i
                        startCodePositions.append(codeStart)
                        nalPayloadStarts.append(i + 3)
                        i += 3
                        continue
                    } else if i + 3 < count && base[i + 2] == 0x00 && base[i + 3] == 0x01 {
                        startCodePositions.append(i)
                        nalPayloadStarts.append(i + 4)
                        i += 4
                        continue
                    }
                }
                i += 1
            }

            guard !nalPayloadStarts.isEmpty else { return [] }
            var ranges: [Range<Int>] = []
            ranges.reserveCapacity(nalPayloadStarts.count)

            for idx in 0..<nalPayloadStarts.count {
                let start = nalPayloadStarts[idx]
                let end = (idx + 1 < startCodePositions.count) ? startCodePositions[idx + 1] : count
                if end > start {
                    ranges.append(start..<end)
                }
            }
            return ranges
        }
    }

    /// 将输入 Annex-B 视频帧转换为 `AVSampleBufferVideoRenderer` 所需的 4 字节大端长度载荷与参数集。
    /// 若尚未收到完整参数集或本帧无有效 VCL 切片，返回 `nil`。
    public mutating func convertFrame(annexBData: Data, codec: EncodedVideoCodec) -> AnnexBConversionOutput? {
        guard codec == .h264 || codec == .hevc else {
            return nil
        }

        if activeCodec != codec {
            reset()
            activeCodec = codec
        }

        let nalRanges = Self.splitAnnexBNalUnits(annexBData)
        guard !nalRanges.isEmpty else { return nil }

        switch codec {
        case .h264:
            return convertH264(annexBData: annexBData, nalRanges: nalRanges)
        case .hevc:
            return convertHevc(annexBData: annexBData, nalRanges: nalRanges)
        case .av1:
            return nil
        }
    }

    private mutating func convertH264(annexBData: Data, nalRanges: [Range<Int>]) -> AnnexBConversionOutput? {
        var hasVcl = false
        var hasIdr = false
        var vclAndSeiCount = 0
        var outPayload = Data()
        outPayload.reserveCapacity(annexBData.count)

        for range in nalRanges {
            let nalSlice = annexBData.subdata(in: range)
            guard let header = nalSlice.first else { continue }
            let nalType = header & 0x1F

            switch nalType {
            case 7: // SPS
                if cachedH264Sps != nalSlice {
                    cachedH264Sps = nalSlice
                    parameterSetsDirty = true
                }
            case 8: // PPS
                if cachedH264Pps != nalSlice {
                    cachedH264Pps = nalSlice
                    parameterSetsDirty = true
                }
            case 9, 10, 11, 12:
                // 剥离 AUD / End of Sequence / End of Stream / Filler Data，避免部分硬解器报格式错误。
                continue
            default:
                if (1...5).contains(nalType) {
                    hasVcl = true
                    if nalType == 5 {
                        hasIdr = true
                    }
                }
                appendLengthPrefixedNal(nalSlice, into: &outPayload)
                vclAndSeiCount += 1
            }
        }

        guard hasVcl,
              let sps = cachedH264Sps,
              let pps = cachedH264Pps,
              !outPayload.isEmpty else {
            return nil
        }

        let formatChanged = !emittedFormatOnce || parameterSetsDirty
        emittedFormatOnce = true
        parameterSetsDirty = false
        return AnnexBConversionOutput(
            codec: .h264,
            lengthPrefixedPayload: outPayload,
            parameterSets: .h264(sps: sps, pps: pps),
            formatDescriptionChanged: formatChanged,
            containsKeyframeNal: hasIdr,
            nalUnitCount: vclAndSeiCount
        )
    }

    private mutating func convertHevc(annexBData: Data, nalRanges: [Range<Int>]) -> AnnexBConversionOutput? {
        var hasVcl = false
        var hasIrap = false
        var vclAndSeiCount = 0
        var outPayload = Data()
        outPayload.reserveCapacity(annexBData.count)

        for range in nalRanges {
            let nalSlice = annexBData.subdata(in: range)
            guard nalSlice.count >= 2 else { continue }
            let firstByte = nalSlice[nalSlice.startIndex]
            let nalType = (firstByte >> 1) & 0x3F

            switch nalType {
            case 32: // VPS
                if cachedHevcVps != nalSlice {
                    cachedHevcVps = nalSlice
                    parameterSetsDirty = true
                }
            case 33: // SPS
                if cachedHevcSps != nalSlice {
                    cachedHevcSps = nalSlice
                    parameterSetsDirty = true
                }
            case 34: // PPS
                if cachedHevcPps != nalSlice {
                    cachedHevcPps = nalSlice
                    parameterSetsDirty = true
                }
            case 35, 36, 37, 38:
                // 剥离 AUD / EOS / EOB / Filler Data。
                continue
            default:
                if nalType <= 31 {
                    hasVcl = true
                    if (16...21).contains(nalType) {
                        hasIrap = true
                    }
                }
                appendLengthPrefixedNal(nalSlice, into: &outPayload)
                vclAndSeiCount += 1
            }
        }

        guard hasVcl,
              let vps = cachedHevcVps,
              let sps = cachedHevcSps,
              let pps = cachedHevcPps,
              !outPayload.isEmpty else {
            return nil
        }

        let formatChanged = !emittedFormatOnce || parameterSetsDirty
        emittedFormatOnce = true
        parameterSetsDirty = false
        return AnnexBConversionOutput(
            codec: .hevc,
            lengthPrefixedPayload: outPayload,
            parameterSets: .hevc(vps: vps, sps: sps, pps: pps),
            formatDescriptionChanged: formatChanged,
            containsKeyframeNal: hasIrap,
            nalUnitCount: vclAndSeiCount
        )
    }

    private func appendLengthPrefixedNal(_ nal: Data, into buffer: inout Data) {
        var bigEndianLength = UInt32(nal.count).bigEndian
        withUnsafeBytes(of: &bigEndianLength) { lenBytes in
            buffer.append(contentsOf: lenBytes)
        }
        buffer.append(nal)
    }
}
