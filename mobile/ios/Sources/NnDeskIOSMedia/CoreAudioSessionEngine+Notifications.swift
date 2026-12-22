// @author kongweiguang

import Foundation

#if canImport(AVFoundation)
import AVFoundation

extension CoreAudioSessionEngine {
    /// 注册 `AVAudioEngineConfigurationChange`、系统音频中断与外设路由变更通知。
    func registerAudioEngineAndSessionNotifications(for audioEngine: AVAudioEngine) {
        let nc = NotificationCenter.default
        var addedTokens: [NSObjectProtocol] = []

        // 监听硬件路由/蓝牙 HFP 采样率切换导致的引擎图配置变更（AirPods 连入/切麦必触发）
        let configChangeToken = nc.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: audioEngine,
            queue: .main
        ) { [weak self] _ in
            self?.handleEngineConfigurationChange()
        }
        addedTokens.append(configChangeToken)

        #if os(iOS)
        let interruptToken = nc.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: .main
        ) { [weak self] note in
            guard let self,
                  let typeVal = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: typeVal)
            else { return }
            switch type {
            case .began:
                self.pauseEngineForInterruption()
            case .ended:
                let optVal = (note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt) ?? 0
                let opts = AVAudioSession.InterruptionOptions(rawValue: optVal)
                if opts.contains(.shouldResume) {
                    self.resumeEngineAfterInterruption()
                }
            @unknown default:
                break
            }
        }

        let routeToken = nc.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: AVAudioSession.sharedInstance(),
            queue: .main
        ) { [weak self] note in
            guard let self else { return }
            // 过滤因本引擎自身切换 `.playback`/`.playAndRecord` 类别触发的 `.categoryChange` 通知，消除自激递归重配。
            if let reasonVal = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
               let reason = AVAudioSession.RouteChangeReason(rawValue: reasonVal),
               reason == .categoryChange || reason == .override
            {
                return
            }
            self.handleEngineConfigurationChange()
        }
        addedTokens.append(contentsOf: [interruptToken, routeToken])
        #endif

        lock.lock()
        notificationTokens.append(contentsOf: addedTokens)
        lock.unlock()
    }

    /// 响应系统音频中断开始（如来电/Siri）：在控制锁内暂停引擎防止无效缓冲报错。
    func pauseEngineForInterruption() {
        controlLock.lock()
        defer { controlLock.unlock() }
        lock.lock()
        let currentEngine = engine
        lock.unlock()
        currentEngine?.pause()
    }

    /// 响应 `.AVAudioEngineConfigurationChange` 与外设路由切换：在 `controlLock` 内安全停止重置引擎，杜绝与停机并发 UAF。
    func handleEngineConfigurationChange() {
        controlLock.lock()
        defer { controlLock.unlock() }
        if isConfiguringSession {
            return
        }

        lock.lock()
        guard let currentEngine = engine, let rawPtr = retainedAudioHandle else {
            lock.unlock()
            return
        }
        let currentSource = playbackSourceNode
        let needMic = micActive
        let hadTap = micTapInstalled
        let isMuted = muted
        let isSuspendedInBg = backgroundSuspended
        micTapInstalled = false
        lock.unlock()

        currentEngine.stop()
        if hadTap {
            currentEngine.inputNode.removeTap(onBus: 0)
        }
        currentEngine.reset()

        guard !isSuspendedInBg else { return }

        configureIosAudioSession(requireMic: needMic)
        if let currentSource, let renderFormat = Self.makePlaybackRenderFormat() {
            currentEngine.connect(currentSource, to: currentEngine.mainMixerNode, format: renderFormat)
            currentEngine.mainMixerNode.outputVolume = isMuted ? 0.0 : 1.0
        }

        var reinstalledTap = false
        if needMic {
            reinstalledTap = installResamplingMicTap(on: currentEngine, rawAudioPtr: rawPtr)
        }

        currentEngine.prepare()
        if !isMuted || needMic {
            try? currentEngine.start()
        }

        if needMic {
            lock.lock()
            if engine === currentEngine && micActive {
                micTapInstalled = reinstalledTap
            }
            lock.unlock()
        }
    }

    /// 中断结束或从 `.background` 回到 `.active` 时按需恢复引擎运行。
    func resumeEngineAfterInterruption() {
        controlLock.lock()
        defer { controlLock.unlock() }

        lock.lock()
        let needMic = micActive
        let isPlaybackMuted = muted
        let isSuspendedInBg = backgroundSuspended
        let currentEngine = engine
        lock.unlock()

        guard !isSuspendedInBg else { return }

        if needMic {
            handleEngineConfigurationChange()
            return
        }
        guard !isPlaybackMuted else { return }
        configureIosAudioSession(requireMic: false)
        if let currentEngine, !currentEngine.isRunning {
            currentEngine.prepare()
            try? currentEngine.start()
        }
    }
}
#endif
