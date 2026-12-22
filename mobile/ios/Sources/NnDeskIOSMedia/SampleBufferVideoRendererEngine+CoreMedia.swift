// @author kongweiguang

import Foundation
import NnDeskIOSCore

#if canImport(AVFoundation) && canImport(VideoToolbox) && canImport(CoreMedia)
import AVFoundation
import CoreFoundation
import CoreMedia
import VideoToolbox

extension SampleBufferVideoRendererEngine {
    /// 从 H.264 `SPS/PPS` 或 HEVC `VPS/SPS/PPS` 构建 `CMVideoFormatDescription`（由 CoreMedia 原生解析裁剪窗口真实宽高）。
    static func createVideoFormatDescription(from parameterSets: VideoParameterSets) -> CMVideoFormatDescription? {
        var formatDesc: CMFormatDescription?
        let status: OSStatus

        switch parameterSets {
        case .h264(let sps, let pps):
            status = sps.withUnsafeBytes { spsRaw in
                pps.withUnsafeBytes { ppsRaw in
                    guard let spsBase = spsRaw.bindMemory(to: UInt8.self).baseAddress,
                          let ppsBase = ppsRaw.bindMemory(to: UInt8.self).baseAddress
                    else { return kCMFormatDescriptionError_InvalidParameter }
                    let pointers: [UnsafePointer<UInt8>] = [spsBase, ppsBase]
                    let sizes: [Int] = [sps.count, pps.count]
                    return pointers.withUnsafeBufferPointer { ptrBuf in
                        sizes.withUnsafeBufferPointer { sizeBuf in
                            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                                allocator: kCFAllocatorDefault,
                                parameterSetCount: 2,
                                parameterSetPointers: ptrBuf.baseAddress!,
                                parameterSetSizes: sizeBuf.baseAddress!,
                                nalUnitHeaderLength: 4,
                                formatDescriptionOut: &formatDesc
                            )
                        }
                    }
                }
            }

        case .hevc(let vps, let sps, let pps):
            status = vps.withUnsafeBytes { vpsRaw in
                sps.withUnsafeBytes { spsRaw in
                    pps.withUnsafeBytes { ppsRaw in
                        guard let vpsBase = vpsRaw.bindMemory(to: UInt8.self).baseAddress,
                              let spsBase = spsRaw.bindMemory(to: UInt8.self).baseAddress,
                              let ppsBase = ppsRaw.bindMemory(to: UInt8.self).baseAddress
                        else { return kCMFormatDescriptionError_InvalidParameter }
                        let pointers: [UnsafePointer<UInt8>] = [vpsBase, spsBase, ppsBase]
                        let sizes: [Int] = [vps.count, sps.count, pps.count]
                        return pointers.withUnsafeBufferPointer { ptrBuf in
                            sizes.withUnsafeBufferPointer { sizeBuf in
                                CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                                    allocator: kCFAllocatorDefault,
                                    parameterSetCount: 3,
                                    parameterSetPointers: ptrBuf.baseAddress!,
                                    parameterSetSizes: sizeBuf.baseAddress!,
                                    nalUnitHeaderLength: 4,
                                    extensions: nil,
                                    formatDescriptionOut: &formatDesc
                                )
                            }
                        }
                    }
                }
            }
        }

        return status == noErr ? formatDesc : nil
    }

    /// 组装带 `kCMSampleAttachmentKey_DisplayImmediately = true` 附件的零排队延迟 `CMSampleBuffer`。
    static func makeImmediateSampleBuffer(
        avccOrHvccPayload: Data,
        formatDescription: CMVideoFormatDescription,
        timestampUs: UInt64,
        isSyncFrame: Bool
    ) -> CMSampleBuffer? {
        let length = avccOrHvccPayload.count
        guard length > 0 else { return nil }

        var blockBuffer: CMBlockBuffer?
        let createBlockStatus = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: nil,
            blockLength: length,
            blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: length,
            flags: kCMBlockBufferAssureMemoryNowFlag,
            blockBufferOut: &blockBuffer
        )
        guard createBlockStatus == kCMBlockBufferNoErr, let validBlock = blockBuffer else {
            return nil
        }

        let copyStatus = avccOrHvccPayload.withUnsafeBytes { rawBuf -> OSStatus in
            guard let base = rawBuf.baseAddress else { return kCMBlockBufferBadPointerParameterErr }
            return CMBlockBufferReplaceDataBytes(
                with: base,
                blockBuffer: validBlock,
                offsetIntoDestination: 0,
                dataLength: length
            )
        }
        guard copyStatus == kCMBlockBufferNoErr else { return nil }

        var timing = CMSampleTimingInfo(
            duration: .invalid,
            presentationTimeStamp: CMTime(value: Int64(bitPattern: timestampUs & 0x7FFF_FFFF_FFFF_FFFF), timescale: 1_000_000),
            decodeTimeStamp: .invalid
        )
        var sampleSize = length
        var sampleBuffer: CMSampleBuffer?

        let createSampleStatus = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: validBlock,
            formatDescription: formatDescription,
            sampleCount: 1,
            sampleTimingEntryCount: 1,
            sampleTimingArray: &timing,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuffer
        )
        guard createSampleStatus == noErr, let validSample = sampleBuffer else {
            return nil
        }

        if let attachments = CMSampleBufferGetSampleAttachmentsArray(validSample, createIfNecessary: true),
           CFArrayGetCount(attachments) > 0,
           let rawDict = CFArrayGetValueAtIndex(attachments, 0)
        {
            let dict = unsafeBitCast(rawDict, to: CFMutableDictionary.self)
            let cfTrue: CFBoolean = kCFBooleanTrue
            CFDictionarySetValue(
                dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(cfTrue).toOpaque()
            )
            if !isSyncFrame {
                CFDictionarySetValue(
                    dict,
                    Unmanaged.passUnretained(kCMSampleAttachmentKey_NotSync).toOpaque(),
                    Unmanaged.passUnretained(cfTrue).toOpaque()
                )
            }
        }
        return validSample
    }
}
#endif
