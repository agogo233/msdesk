// @author kongweiguang

import Foundation
import Observation

/// 双向 `64KiB` 流式文件浏览与传输状态容器（`@Observable @MainActor`）。
///
/// 断点续传与缓存卫生铁律：
/// - 传输中断或失败（`.failed`）时**保留本地 `.nndpart` 与上传暂存文件**，使 `retryTransfer(_:)` 能够复用原 `transferId` 命中真断点续传；
/// - 仅当任务完成（`.completed`）、用户主动取消（`cancelTransfer`）或点击清空已完成/已取消历史（`clearCompletedTransfers`）时，才清理对应的暂存副本与残缺 `.nndpart`！
@Observable
@MainActor
public final class FileTransferStore {
    public static let uploadStagingMaxAgeSeconds: TimeInterval = 3600

    public private(set) var activeTargetKey: String?
    public private(set) var isConnected: Bool = false
    public private(set) var isLoadingDir: Bool = false
    public private(set) var currentPath: String = ""
    public private(set) var parentPath: String?
    public private(set) var breadcrumbs: [FileBreadcrumbSegment] = []
    public private(set) var entries: [RemoteFileEntry] = []
    public private(set) var sortOrder: FileSortOrder = .name
    public private(set) var selectedPaths: Set<String> = []
    public private(set) var transfers: [FileTransferTaskItem] = []
    public private(set) var errorMessage: String?

    @ObservationIgnored private var rawEntries: [RemoteFileEntry] = []
    @ObservationIgnored private var stagedUploadPathsByTransferId: [String: String] = [:]
    @ObservationIgnored private var backend: (any MobileBackendProtocol)?
    @ObservationIgnored private var client: (any FileTransferClientProtocol)?
    @ObservationIgnored private let fileStreamBridge: any FileImportExportBridgeProtocol

    public var activeTransferCount: Int {
        transfers.filter(\.state.isActive).count
    }

    public var totalBytesPerSec: Int64 {
        transfers.filter { $0.state == .inProgress }.reduce(0) { $0 + max($1.bytesPerSec, 0) }
    }

    public init(
        backend: (any MobileBackendProtocol)?,
        fileStreamBridge: any FileImportExportBridgeProtocol = DefaultLocalFileStreamBridge()
    ) {
        self.backend = backend
        self.fileStreamBridge = fileStreamBridge
    }

    public func bindBackend(_ backend: any MobileBackendProtocol) {
        self.backend = backend
        let stagingDir = resolveUploadStagingDir(from: backend)
        fileStreamBridge.sweepExpiredUploadStagingFiles(
            stagingDir: stagingDir,
            maxAgeSeconds: Self.uploadStagingMaxAgeSeconds
        )
    }

    public func canReuseConnection(for target: ToolLaunchTarget) -> Bool {
        isConnected && activeTargetKey == target.reuseIdentityKey
    }

    // MARK: - 连接与远端目录导航

    /// 在连接边界回传原始错误，使发起方能按目标撤销过期凭据。
    public func open(target: ToolLaunchTarget, onConnectionFailure: ((any Error) -> Void)? = nil) async {
        guard let backend else {
            errorMessage = "核心引擎尚未就绪"
            return
        }
        await close()
        isLoadingDir = true
        errorMessage = nil

        do {
            let opened = try await backend.openFileTransferClient(target: target) { [weak self] nextItems in
                Task { @MainActor [weak self] in
                    self?.applyTransfersSnapshot(nextItems)
                }
            }
            self.client = opened
            self.activeTargetKey = target.reuseIdentityKey
            self.isConnected = true
            self.transfers = opened.listTransfers()
            await loadRoots()
        } catch {
            onConnectionFailure?(error)
            isLoadingDir = false
            activeTargetKey = nil
            isConnected = false
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    public func close() async {
        let oldClient = client
        client = nil
        activeTargetKey = nil
        isConnected = false
        isLoadingDir = false
        currentPath = ""
        parentPath = nil
        breadcrumbs = []
        rawEntries = []
        entries = []
        selectedPaths.removeAll()
        errorMessage = nil

        // 回收无挂起续传需求（非 `.failed` / `.paused`）的本地上传暂存副本并清扫超期缓存
        let resumableIds = Set(
            transfers
                .filter { $0.state == .failed || $0.state == .paused }
                .map(\.transferId)
        )
        for (tid, stagedPath) in Array(stagedUploadPathsByTransferId) where !resumableIds.contains(tid) {
            try? FileManager.default.removeItem(atPath: stagedPath)
            stagedUploadPathsByTransferId.removeValue(forKey: tid)
        }
        if resumableIds.isEmpty, let backend {
            let stagingDir = resolveUploadStagingDir(from: backend)
            fileStreamBridge.sweepExpiredUploadStagingFiles(
                stagingDir: stagingDir,
                maxAgeSeconds: Self.uploadStagingMaxAgeSeconds
            )
        }
        transfers = []

        if let oldClient {
            await oldClient.closeClient()
        }
    }

    public func loadRoots() async {
        await navigateTo("")
    }

    public func navigateTo(_ path: String) async {
        guard let client else { return }
        isLoadingDir = true
        errorMessage = nil
        selectedPaths.removeAll()
        defer { isLoadingDir = false }

        do {
            let listing = path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ? try await client.listRemoteRoots()
                : try await client.listRemoteDir(path: path)
            currentPath = listing.path
            parentPath = listing.parent
            rawEntries = listing.entries
            entries = Self.sortEntries(listing.entries, by: sortOrder)
            breadcrumbs = Self.buildBreadcrumbs(for: listing.path)
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    public func navigateUp() async {
        if let parent = parentPath {
            await navigateTo(parent)
        } else if !currentPath.isEmpty {
            await loadRoots()
        }
    }

    public func refreshDirectory() async {
        await navigateTo(currentPath)
    }

    public func createFolder(name: String) async -> Bool {
        guard let client else { return false }
        do {
            _ = try await client.createRemoteDir(parentPath: currentPath, name: name)
            await refreshDirectory()
            return true
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
            return false
        }
    }

    public func setSortOrder(_ order: FileSortOrder) {
        sortOrder = order
        entries = Self.sortEntries(rawEntries, by: order)
    }

    public func toggleSelection(_ path: String) {
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    public func clearSelection() {
        selectedPaths.removeAll()
    }

    // MARK: - 64KiB 流式上传、下载与原 `transferId` 断点续传

    public func importAndEnqueueUploads(urls: [URL]) async {
        guard let backend, !urls.isEmpty else { return }
        guard !currentPath.isEmpty else {
            errorMessage = "请先进入具体磁盘或远端文件夹后再上传文件"
            return
        }
        let stagingDir = resolveUploadStagingDir(from: backend)

        for url in urls {
            do {
                let staged = try await Task.detached(priority: .userInitiated) { [fileStreamBridge] in
                    try fileStreamBridge.stageSecurityScopedFileForUpload(sourceURL: url, stagingDir: stagingDir)
                }.value
                if let tid = await enqueueUpload(localFilePath: staged.stagedPath, displayName: staged.displayName) {
                    stagedUploadPathsByTransferId[tid] = staged.stagedPath
                    if transfers.first(where: { $0.transferId == tid })?.state == .completed {
                        removeStagedUploadIfTracked(transferId: tid)
                    }
                } else {
                    try? FileManager.default.removeItem(atPath: staged.stagedPath)
                }
            } catch {
                errorMessage = "导入文件失败：\(LiveRustTypeMappers.describeError(error))"
            }
        }
    }

    @discardableResult
    public func enqueueUpload(localFilePath: String, displayName: String? = nil) async -> String? {
        guard let client else { return nil }
        guard !currentPath.isEmpty else {
            errorMessage = "请先进入具体磁盘或远端文件夹后再上传文件"
            return nil
        }
        do {
            let tid = try await client.enqueueUpload(
                localFilePath: localFilePath,
                displayFileName: displayName,
                remoteDirPath: currentPath
            )
            transfers = client.listTransfers()
            errorMessage = nil
            return tid
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
            return nil
        }
    }

    @discardableResult
    public func enqueueDownload(_ entry: RemoteFileEntry, destinationDirURL: URL? = nil) async -> String? {
        guard let client, let backend, entry.kind == .file else { return nil }
        do {
            let fallbackCache = URL(fileURLWithPath: backend.cacheDirPath(), isDirectory: true)
            let destDir = try destinationDirURL ?? fileStreamBridge.defaultDownloadsDirectory(fallbackCacheDir: fallbackCache)
            try FileManager.default.createDirectory(at: destDir, withIntermediateDirectories: true)
            // 仅取最后一级安全文件名并拦截 `.` / `..` 路径穿越段，确保落盘严格限定在下载目录内。
            let safeFileName = URL(fileURLWithPath: entry.name).lastPathComponent
            guard !safeFileName.isEmpty, safeFileName != ".", safeFileName != ".." else {
                errorMessage = "远端文件名非法，已拦截下载"
                return nil
            }
            let destFile = destDir.appendingPathComponent(safeFileName)
            let tid = try await client.enqueueDownload(
                remoteFilePath: entry.path,
                localDestPath: destFile.path
            )
            transfers = client.listTransfers()
            errorMessage = nil
            return tid
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
            return nil
        }
    }

    public func enqueueSelectedDownloads(destinationDirURL: URL? = nil) async {
        let targets = entries.filter { $0.kind == .file && selectedPaths.contains($0.path) }
        selectedPaths.removeAll()
        for file in targets {
            _ = await enqueueDownload(file, destinationDirURL: destinationDirURL)
        }
    }

    /// 取消指定任务：立即通知 Rust 停止在途流并清除下载 `.nndpart`；
    /// 注意保留本地上传暂存源文件（与失败态一致），使用户点击「重试」时仍可复用原 `transferId` 断点续传，
    /// 直至任务 `.completed` 或用户点击 `clearCompletedTransfers()` 清空记录时统一回收暂存副本。
    public func cancelTransfer(_ transferId: String) {
        let targetItem = transfers.first { $0.transferId == transferId }
        client?.cancelTransfer(transferId: transferId)
        if let item = targetItem, item.direction == .download {
            try? FileManager.default.removeItem(atPath: item.localPath + ".nndpart")
        }
        if let client {
            transfers = client.listTransfers()
        }
    }

    /// 复用原 `transferId` 触发真断点续传（失败态保留的 `.nndpart` 与上传暂存文件在此刻继续衔接）。
    @discardableResult
    public func retryTransfer(_ transferId: String) async -> String? {
        guard let client else { return nil }
        do {
            let resumedId = try await client.retryTransfer(transferId: transferId)
            applyTransfersSnapshot(client.listTransfers())
            errorMessage = nil
            return resumedId
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
            return nil
        }
    }

    /// 清空已完成或已取消的任务记录，并同步回收其上传暂存副本与任何遗留 `.nndpart`。
    public func clearCompletedTransfers() {
        let removable = transfers.filter { $0.state == .completed || $0.state == .cancelled }
        for item in removable {
            removeStagedUploadIfTracked(transferId: item.transferId)
            if item.state == .cancelled && item.direction == .download {
                try? FileManager.default.removeItem(atPath: item.localPath + ".nndpart")
            }
        }
        client?.clearCompletedTransfers()
        if let client {
            transfers = client.listTransfers()
        }
    }

    // MARK: - 内部排序、面包屑与暂存生命周期管理

    private func applyTransfersSnapshot(_ nextItems: [FileTransferTaskItem]) {
        for item in nextItems where item.state == .completed {
            // 上传成功并通过 BLAKE3 校验后立即回收本地暂存副本；失败态绝不删除以保断点续传！
            removeStagedUploadIfTracked(transferId: item.transferId)
        }
        transfers = nextItems
    }

    private func removeStagedUploadIfTracked(transferId: String) {
        guard let path = stagedUploadPathsByTransferId.removeValue(forKey: transferId) else { return }
        try? FileManager.default.removeItem(atPath: path)
    }

    private func resolveUploadStagingDir(from backend: any MobileBackendProtocol) -> URL {
        URL(fileURLWithPath: backend.cacheDirPath(), isDirectory: true)
            .appendingPathComponent("upload_staging", isDirectory: true)
    }

    static func sortEntries(_ list: [RemoteFileEntry], by order: FileSortOrder) -> [RemoteFileEntry] {
        list.sorted { lhs, rhs in
            if lhs.kind.isFolderLike != rhs.kind.isFolderLike {
                return lhs.kind.isFolderLike
            }
            switch order {
            case .name:
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            case .size:
                if lhs.sizeBytes != rhs.sizeBytes { return lhs.sizeBytes > rhs.sizeBytes }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            case .modifiedAt:
                if lhs.modifiedUnixSecs != rhs.modifiedUnixSecs { return lhs.modifiedUnixSecs > rhs.modifiedUnixSecs }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            }
        }
    }

    static func buildBreadcrumbs(for path: String) -> [FileBreadcrumbSegment] {
        var result = [FileBreadcrumbSegment(title: "根目录", targetPath: "")]
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return result }

        let useBackslash = trimmed.contains("\\")
        let sep: Character = useBackslash ? "\\" : "/"
        let parts = trimmed.split(separator: sep, omittingEmptySubsequences: true).map(String.init)
        var running = trimmed.hasPrefix("/") ? "/" : ""

        for (index, part) in parts.enumerated() {
            if index == 0 {
                if running == "/" {
                    running = "/\(part)"
                } else {
                    running = useBackslash && part.hasSuffix(":") ? "\(part)\\" : part
                }
            } else {
                let cleanRunning = running.hasSuffix(String(sep)) ? String(running.dropLast()) : running
                running = "\(cleanRunning)\(sep)\(part)"
            }
            result.append(FileBreadcrumbSegment(title: part, targetPath: running))
        }
        return result
    }
}
