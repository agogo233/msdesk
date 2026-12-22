// @author kongweiguang

import Foundation
import NnDeskMobileCoreFFI

// MARK: - 宿主无头环境兜底与跨语言无锁 C-ABI 测试探针扩展

extension CoreAudioSessionEngine {
    #if !canImport(AVFoundation)
    func disableMicrophoneTapLocked() {
        lock.lock()
        micActive = false
        lock.unlock()
    }

    func markHostMicActiveIfRetained() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        let hasHandle = (retainedAudioHandle != nil)
        if hasHandle { micActive = true }
        return hasHandle
    }
    #endif

    /// 供跨语言集成测试直接验证无锁 C-ABI 平面浮点拉取接口（持有 `controlLock` 防止与停机并发 UAF）。
    public func pullPlanarFramesForTesting(frameCount: Int) -> (popped: Int, left: [Float], right: [Float]) {
        let safeFrames = max(frameCount, 1)
        var left = Array(repeating: Float(0.0), count: safeFrames)
        var right = Array(repeating: Float(0.0), count: safeFrames)

        controlLock.lock()
        defer { controlLock.unlock() }
        lock.lock()
        let rawPtr = retainedAudioHandle
        lock.unlock()
        guard let rawPtr else { return (0, left, right) }

        let popped = left.withUnsafeMutableBufferPointer { leftBuf in
            right.withUnsafeMutableBufferPointer { rightBuf in
                nndesk_audio_pull_f32_planar(
                    UnsafeRawPointer(rawPtr),
                    leftBuf.baseAddress,
                    rightBuf.baseAddress,
                    safeFrames
                )
            }
        }
        return (popped, left, right)
    }

    /// 供跨语言集成测试直接验证 48kHz 单声道 PCM16 麦克风推流接口（持有 `controlLock` 防止与停机并发 UAF）。
    public func pushMonoPcm16ForTesting(_ samples: [Int16]) -> Bool {
        guard !samples.isEmpty else { return false }
        controlLock.lock()
        defer { controlLock.unlock() }
        lock.lock()
        let rawPtr = retainedAudioHandle
        lock.unlock()
        guard let rawPtr else { return false }

        return samples.withUnsafeBufferPointer { buf in
            nndesk_audio_push_mic_pcm16(UnsafeRawPointer(rawPtr), buf.baseAddress, samples.count)
        }
    }
}
