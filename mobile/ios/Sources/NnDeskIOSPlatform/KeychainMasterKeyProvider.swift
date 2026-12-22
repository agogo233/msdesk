// @author kongweiguang

import Foundation
import NnDeskIOSCore

#if canImport(Security)
import Security
#endif

/// iOS 系统钥匙串（`Keychain`）32 字节 Vault 主密钥安全提供器。
///
/// 架构根因保障（化解挑刺大坑 #5）：
/// 1. 采用 `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`，绝不声明私有 `kSecAttrAccessGroup`，
///    确保 `xtool` 免费 Apple ID 个人开发证书 100% 顺滑签名安装；
/// 2. 联动沙盒内的首次安装纪元标记文件 `.vault_keychain_epoch_v1`：当用户卸载并重装 App 时，
///    沙盒目录已清空但系统钥匙串仍残留上一轮安装的主密钥，此时 `loadMasterKey()` 自动清除陈旧孤儿条目并返回 `nil`，
///    由 Rust 重新签发干净主密钥并在 `storeMasterKey(_:)` 时落盘新纪元标记，根绝卸载重装加解密失配！
public final class KeychainMasterKeyProvider: MasterKeyStorageProtocol, @unchecked Sendable {
    private let serviceIdentifier: String
    private let accountIdentifier: String
    private let sandboxMarkerURL: URL
    private let fallbackKeyFileURL: URL
    private let lock = NSLock()
    /// 最近一次底层钥匙串写入状态码（0 表示成功；用于区分无头 SSH 锁屏钥匙串 `-25308`/`-34018` 与真实逻辑缺陷）。
    private var _lastStoreStatus: Int32 = 0

    /// 返回最近一次 `storeMasterKey` 的平台安全存储状态码（0 表示成功）。
    public var lastStoreStatus: Int32 {
        lock.lock()
        defer { lock.unlock() }
        return _lastStoreStatus
    }

    public init(
        serviceIdentifier: String = "com.nndesk.mobile.vault",
        accountIdentifier: String = "vault_master_key_v1",
        sandboxDirectory: URL? = nil
    ) {
        self.serviceIdentifier = serviceIdentifier
        self.accountIdentifier = accountIdentifier

        let baseDir: URL = if let sandboxDirectory {
            sandboxDirectory
        } else {
            (try? FileManager.default.url(
                for: .applicationSupportDirectory,
                in: .userDomainMask,
                appropriateFor: nil,
                create: true
            ).appendingPathComponent("nnDesk", isDirectory: true))
                ?? FileManager.default.temporaryDirectory.appendingPathComponent("nnDesk", isDirectory: true)
        }
        try? FileManager.default.createDirectory(at: baseDir, withIntermediateDirectories: true)
        self.sandboxMarkerURL = baseDir.appendingPathComponent(".vault_keychain_epoch_v1")
        self.fallbackKeyFileURL = baseDir.appendingPathComponent(".vault_host_key_v1.bin")
    }

    public func loadMasterKey() -> Data? {
        lock.lock()
        defer { lock.unlock() }

        // 若沙盒纪元标记不存在（首次安装或卸载重装后首次冷启动），主动清理残留钥匙串孤儿密钥。
        if !FileManager.default.fileExists(atPath: sandboxMarkerURL.path) {
            deleteRawStorageUnlocked()
            return nil
        }

        #if canImport(Security)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: serviceIdentifier,
            kSecAttrAccount as String: accountIdentifier,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecSuccess, let keyData = item as? Data, !keyData.isEmpty {
            return keyData
        }
        return nil
        #else
        guard let data = try? Data(contentsOf: fallbackKeyFileURL), !data.isEmpty else {
            return nil
        }
        return data
        #endif
    }

    public func storeMasterKey(_ key: Data) {
        lock.lock()
        defer { lock.unlock() }

        deleteRawStorageUnlocked()

        #if canImport(Security)
        let addQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: serviceIdentifier,
            kSecAttrAccount as String: accountIdentifier,
            kSecValueData as String: key,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemAdd(addQuery as CFDictionary, nil)
        _lastStoreStatus = status
        if status == errSecSuccess {
            writeSandboxEpochMarkerUnlocked()
        }
        #else
        _lastStoreStatus = 0
        try? key.write(to: fallbackKeyFileURL, options: .atomic)
        #if os(Linux)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fallbackKeyFileURL.path)
        #endif
        writeSandboxEpochMarkerUnlocked()
        #endif
    }

    public func deleteMasterKey() {
        lock.lock()
        defer { lock.unlock() }
        deleteRawStorageUnlocked()
        try? FileManager.default.removeItem(at: sandboxMarkerURL)
    }

    private func deleteRawStorageUnlocked() {
        #if canImport(Security)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: serviceIdentifier,
            kSecAttrAccount as String: accountIdentifier,
        ]
        _ = SecItemDelete(query as CFDictionary)
        #else
        try? FileManager.default.removeItem(at: fallbackKeyFileURL)
        #endif
    }

    private func writeSandboxEpochMarkerUnlocked() {
        var markerURL = sandboxMarkerURL
        try? Data("v1".utf8).write(to: markerURL, options: .atomic)
        var resourceValues = URLResourceValues()
        resourceValues.isExcludedFromBackup = true
        try? markerURL.setResourceValues(resourceValues)
    }
}
