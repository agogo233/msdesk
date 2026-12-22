// @author kongweiguang

import Foundation
import Observation

/// 移动端本地 `127.0.0.1` TCP 端口映射状态容器（`@Observable @MainActor`）。
/// 内置 7 个高频一键服务预设、`1024..65535` 端口可用性实时探测与特权/冲突端口智能顺延推荐。
@Observable
@MainActor
public final class PortForwardStore {
    public private(set) var activeTargetKey: String?
    public private(set) var isConnected: Bool = false
    public private(set) var isBusy: Bool = false
    public private(set) var tunnels: [PortForwardTunnelItem] = []
    public let presets: [PortForwardPreset] = PortForwardPreset.allPresets

    public private(set) var nameDraft: String = ""
    public private(set) var remoteHostDraft: String = PortForwardPreset.defaultLoopbackHost
    public private(set) var remotePortDraft: String = "5173"
    public private(set) var localPortDraft: String = "5173"
    public private(set) var validation: PortForwardFormValidation = PortForwardFormValidation()
    public private(set) var errorMessage: String?

    @ObservationIgnored private var backend: (any MobileBackendProtocol)?
    @ObservationIgnored private var client: (any PortForwardClientProtocol)?

    public init(backend: (any MobileBackendProtocol)?) {
        self.backend = backend
        revalidateDrafts()
    }

    public func bindBackend(_ backend: any MobileBackendProtocol) {
        self.backend = backend
        revalidateDrafts()
    }

    public func canReuseConnection(for target: ToolLaunchTarget) -> Bool {
        isConnected && activeTargetKey == target.reuseIdentityKey
    }

    // MARK: - 连接与生命周期

    /// 在连接边界回传原始错误，使发起方能按目标撤销过期凭据。
    public func open(target: ToolLaunchTarget, onConnectionFailure: ((any Error) -> Void)? = nil) async {
        guard let backend else {
            errorMessage = "核心引擎尚未就绪"
            return
        }
        await close()
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }

        do {
            let opened = try await backend.openPortForwardClient(target: target) { [weak self] list in
                Task { @MainActor [weak self] in
                    self?.tunnels = list
                    self?.revalidateDrafts()
                }
            }
            self.client = opened
            self.activeTargetKey = target.reuseIdentityKey
            self.isConnected = true
            self.tunnels = opened.listTunnels()
            revalidateDrafts()
        } catch {
            onConnectionFailure?(error)
            errorMessage = LiveRustTypeMappers.describeError(error)
            activeTargetKey = nil
            isConnected = false
        }
    }

    public func close() async {
        let oldClient = client
        client = nil
        activeTargetKey = nil
        isConnected = false
        isBusy = false
        tunnels = []
        errorMessage = nil
        if let oldClient {
            await oldClient.closeClient()
        }
        revalidateDrafts()
    }

    // MARK: - 预设一键填充、草稿实时校验与冲突顺延

    public func applyPreset(_ preset: PortForwardPreset) {
        nameDraft = preset.title
        remoteHostDraft = preset.remoteHost
        remotePortDraft = String(preset.remotePort)
        let suggested = client?.suggestLocalPort(remotePort: preset.remotePort) ?? preset.suggestedLocalPort
        localPortDraft = String(suggested)
        errorMessage = nil
        revalidateDrafts()
    }

    public func setNameDraft(_ v: String) {
        nameDraft = v
        revalidateDrafts()
    }

    public func setRemoteHostDraft(_ v: String) {
        remoteHostDraft = v
        revalidateDrafts()
    }

    public func setRemotePortDraft(_ v: String) {
        let digits = PortForwardValidator.sanitizePortDigits(v)
        remotePortDraft = digits
        if let rp = Int(digits), (1...65535).contains(rp) {
            let suggested = client?.suggestLocalPort(remotePort: rp)
                ?? PortForwardPreset.defaultSuggestedLocalPort(for: rp)
            localPortDraft = String(suggested)
        }
        revalidateDrafts()
    }

    public func setLocalPortDraft(_ v: String) {
        localPortDraft = PortForwardValidator.sanitizePortDigits(v)
        revalidateDrafts()
    }

    /// 一键采纳校验器给出的空闲顺延本地端口。
    public func applySuggestedLocalPort() {
        guard let suggested = validation.suggestedLocalPort else { return }
        localPortDraft = String(suggested)
        revalidateDrafts()
    }

    // MARK: - 隧道增删改与监听控制

    public func submitNewTunnel() async -> Bool {
        revalidateDrafts()
        guard validation.isValid, let client else {
            if let err = validation.localPortError ?? validation.remotePortError ?? validation.remoteHostError {
                errorMessage = err
            }
            return false
        }

        isBusy = true
        errorMessage = nil
        defer { isBusy = false }

        do {
            _ = try await client.addTunnel(
                name: validation.normalizedName,
                localPort: validation.localPort,
                remoteHost: validation.normalizedRemoteHost,
                remotePort: validation.remotePort
            )
            tunnels = client.listTunnels()
            nameDraft = ""
            revalidateDrafts()
            return true
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
            revalidateDrafts()
            return false
        }
    }

    public func setTunnelEnabled(ruleId: String, enabled: Bool) async {
        guard let client else { return }
        do {
            _ = try await client.setTunnelEnabled(ruleId: ruleId, enabled: enabled)
            tunnels = client.listTunnels()
            errorMessage = nil
            revalidateDrafts()
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    public func removeTunnel(ruleId: String) async {
        guard let client else { return }
        do {
            _ = try await client.removeTunnel(ruleId: ruleId)
            tunnels = client.listTunnels()
            revalidateDrafts()
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    private func revalidateDrafts() {
        validation = PortForwardValidator.validate(
            nameDraft: nameDraft,
            remoteHostDraft: remoteHostDraft,
            remotePortDraft: remotePortDraft,
            localPortDraft: localPortDraft,
            existingTunnels: tunnels,
            portCheckProvider: { [weak self] port in
                if let c = self?.client {
                    return c.checkLocalPort(port)
                }
                return self?.backend?.checkLocalTcpPort(port)
            }
        )
    }
}
