// @author kongweiguang

import Dispatch
import Foundation
import NnDeskIOSCore

#if canImport(Network)
import Network
#endif

/// 基于 Apple `Network` 框架 `NWPathMonitor` 的 Wi-Fi ↔ 蜂窝移动网络切换观察器。
/// 捕获真实接口变更后通知共享内核 `notifyNetworkChanged()` 重绑 QUIC 端点并平滑恢复远控流。
public final class IosNetworkPathObserver: NetworkPathObserverProtocol, @unchecked Sendable {
    private let queue = DispatchQueue(label: "com.nndesk.ios.net-path-observer", qos: .utility)
    private let lock = NSLock()
    private var hasReceivedInitialSnapshot: Bool = false
    private var lastSignature: String = ""

    #if canImport(Network)
    private var monitor: NWPathMonitor?
    #endif

    public init() {}

    deinit {
        stopObserving()
    }

    public func startObserving(onPathChanged: @escaping @Sendable () -> Void) {
        stopObserving()

        #if canImport(Network)
        let nextMonitor = NWPathMonitor()
        nextMonitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            let sig = Self.describePathSignature(path)
            var shouldFire = false

            self.lock.lock()
            if !self.hasReceivedInitialSnapshot {
                self.hasReceivedInitialSnapshot = true
                self.lastSignature = sig
            } else if sig != self.lastSignature {
                self.lastSignature = sig
                shouldFire = true
            }
            self.lock.unlock()

            if shouldFire {
                onPathChanged()
            }
        }
        lock.lock()
        self.hasReceivedInitialSnapshot = false
        self.monitor = nextMonitor
        lock.unlock()
        nextMonitor.start(queue: queue)
        #endif
    }

    public func stopObserving() {
        #if canImport(Network)
        lock.lock()
        let active = monitor
        monitor = nil
        hasReceivedInitialSnapshot = false
        lock.unlock()
        active?.cancel()
        #endif
    }

    #if canImport(Network)
    private static func describePathSignature(_ path: NWPath) -> String {
        let statusText: String = switch path.status {
        case .satisfied: "up"
        case .unsatisfied: "down"
        case .requiresConnection: "req"
        @unknown default: "other"
        }
        let interfaces = path.availableInterfaces.map(\.name).joined(separator: ",")
        return "\(statusText):\(interfaces):exp=\(path.isExpensive)"
    }
    #endif
}

/// 免私有组播 Entitlement 的合规 Bonjour 局域网服务浏览器（配合 `Info.plist` `NSBonjourServices`）。
/// 仅在主控台开启局域网发现时按需启动，切页或退后台立即 `stop()` 省电。
public final class BonjourPeerBrowser: BonjourPeerBrowserProtocol, @unchecked Sendable {
    public struct DiscoveredServiceEntry: Equatable, Hashable, Sendable {
        public let serviceName: String
        public let serviceType: String

        public init(serviceName: String, serviceType: String) {
            self.serviceName = serviceName
            self.serviceType = serviceType
        }
    }

    private let queue = DispatchQueue(label: "com.nndesk.ios.bonjour-browser", qos: .utility)
    private let lock = NSLock()
    private var entries: [DiscoveredServiceEntry] = []
    private var browsingActive: Bool = false

    #if canImport(Network)
    private var browser: NWBrowser?
    #endif

    public init() {}

    deinit {
        stop()
    }

    public var discoveredEntries: [DiscoveredServiceEntry] {
        lock.lock()
        defer { lock.unlock() }
        return entries
    }

    public var isBrowsing: Bool {
        lock.lock()
        defer { lock.unlock() }
        return browsingActive
    }

    public func startBrowsing() {
        start { _ in }
    }

    public func stopBrowsing() {
        stop()
    }

    public func start(
        serviceType: String = "_nndesk._tcp",
        onUpdated: @escaping @Sendable ([DiscoveredServiceEntry]) -> Void
    ) {
        stop()
        lock.lock()
        browsingActive = true
        lock.unlock()

        #if canImport(Network)
        let params = NWParameters.tcp
        params.includePeerToPeer = true
        let nwBrowser = NWBrowser(for: .bonjour(type: serviceType, domain: nil), using: params)
        nwBrowser.browseResultsChangedHandler = { [weak self] results, _ in
            guard let self else { return }
            var mapped: [DiscoveredServiceEntry] = []
            for item in results {
                if case .service(let name, let type, _, _) = item.endpoint {
                    mapped.append(DiscoveredServiceEntry(serviceName: name, serviceType: type))
                }
            }
            mapped.sort { $0.serviceName.localizedCaseInsensitiveCompare($1.serviceName) == .orderedAscending }
            self.lock.lock()
            self.entries = mapped
            self.lock.unlock()
            onUpdated(mapped)
        }
        lock.lock()
        self.browser = nwBrowser
        lock.unlock()
        nwBrowser.start(queue: queue)
        #endif
    }

    public func stop() {
        #if canImport(Network)
        lock.lock()
        let active = browser
        browser = nil
        browsingActive = false
        entries.removeAll()
        lock.unlock()
        active?.cancel()
        #else
        lock.lock()
        browsingActive = false
        entries.removeAll()
        lock.unlock()
        #endif
    }
}
