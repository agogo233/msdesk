// @author kongweiguang

import Foundation
import NnDeskIOSCore

/// iOS 安全作用域文件流协调器（遵循 `FileImportExportBridgeProtocol`）：
/// 1. 自动成对管理 `startAccessingSecurityScopedResource()` / `stopAccessingSecurityScopedResource()`；
/// 2. 在 Apple 平台使用 `NSFileCoordinator` 触发 iCloud Drive 未落地文件的透明按需拉取；
/// 3. 严格以固定 `64KiB` 缓冲区分块读写，峰值内存恒定 `< 128KiB`，传输 GB 级大文件绝不触发系统 Jetsam OOM。
public final class SecurityScopedFileStreamer: FileImportExportBridgeProtocol, Sendable {
    public static let streamChunkSizeBytes: Int = 64 * 1024

    public init() {}

    public func stageSecurityScopedFileForUpload(
        sourceURL: URL,
        stagingDir: URL
    ) throws -> (stagedPath: String, displayName: String) {
        try FileManager.default.createDirectory(at: stagingDir, withIntermediateDirectories: true)
        let rawName = sourceURL.lastPathComponent
        let cleanDisplayName = rawName.isEmpty ? "upload.bin" : rawName
        let stagedURL = stagingDir.appendingPathComponent("\(UUID().uuidString.prefix(8))_\(cleanDisplayName)")

        #if os(iOS) || os(macOS)
        let didStartScope = sourceURL.startAccessingSecurityScopedResource()
        defer {
            if didStartScope {
                sourceURL.stopAccessingSecurityScopedResource()
            }
        }

        let coordinator = NSFileCoordinator(filePresenter: nil)
        var coordinatorError: NSError?
        var copyError: (any Error)?

        coordinator.coordinate(readingItemAt: sourceURL, options: [.withoutChanges], error: &coordinatorError) { coordinatedURL in
            do {
                try Self.copyInFixedChunks(from: coordinatedURL, to: stagedURL)
            } catch {
                copyError = error
            }
        }

        if let coordinatorError {
            throw coordinatorError
        }
        if let copyError {
            throw copyError
        }
        #else
        try Self.copyInFixedChunks(from: sourceURL, to: stagedURL)
        #endif

        return (stagedURL.path, cleanDisplayName)
    }

    /// 返回面向用户「文件」App 直接可见的 `Documents/Downloads` 目录（配合 `UIFileSharingEnabled`），
    /// 若不可达则安全回退至宿主缓存区 `downloads`。
    public func defaultDownloadsDirectory(fallbackCacheDir: URL) throws -> URL {
        #if os(iOS)
        if let docsURL = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first {
            let downloads = docsURL.appendingPathComponent("Downloads", isDirectory: true)
            try FileManager.default.createDirectory(at: downloads, withIntermediateDirectories: true)
            return downloads
        }
        #endif
        let fallback = fallbackCacheDir.appendingPathComponent("downloads", isDirectory: true)
        try FileManager.default.createDirectory(at: fallback, withIntermediateDirectories: true)
        return fallback
    }

    public func sweepExpiredUploadStagingFiles(stagingDir: URL, maxAgeSeconds: TimeInterval) {
        guard let urls = try? FileManager.default.contentsOfDirectory(
            at: stagingDir,
            includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return }

        let thresholdDate = Date().addingTimeInterval(-maxAgeSeconds)
        for url in urls {
            if let values = try? url.resourceValues(forKeys: [.contentModificationDateKey]),
               let modifiedAt = values.contentModificationDate,
               modifiedAt < thresholdDate
            {
                try? FileManager.default.removeItem(at: url)
            }
        }
    }

    /// 64KiB 恒定内存流式文件拷贝核心实现。
    public static func copyInFixedChunks(from sourceURL: URL, to destinationURL: URL) throws {
        if FileManager.default.fileExists(atPath: destinationURL.path) {
            try FileManager.default.removeItem(at: destinationURL)
        }
        _ = FileManager.default.createFile(atPath: destinationURL.path, contents: nil)

        let reader = try FileHandle(forReadingFrom: sourceURL)
        defer { try? reader.close() }
        let writer = try FileHandle(forWritingTo: destinationURL)
        defer { try? writer.close() }

        var keepReading = true
        while keepReading {
            #if canImport(ObjectiveC)
            try autoreleasepool {
                let chunk = try reader.read(upToCount: streamChunkSizeBytes) ?? Data()
                if chunk.isEmpty {
                    keepReading = false
                } else {
                    try writer.write(contentsOf: chunk)
                }
            }
            #else
            let chunk = try reader.read(upToCount: streamChunkSizeBytes) ?? Data()
            if chunk.isEmpty {
                keepReading = false
            } else {
                try writer.write(contentsOf: chunk)
            }
            #endif
        }
    }
}
