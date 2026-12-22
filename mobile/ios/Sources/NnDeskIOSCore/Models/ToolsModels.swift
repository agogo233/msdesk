// @author kongweiguang

import Foundation

// MARK: - 远程持久化终端模型

/// 终端单元格样式位掩码常量，与 Rust `types/tools.rs` 逐位一致。
public enum TerminalCellFlag {
    public static let bold: Int32 = 1 << 0
    public static let dim: Int32 = 1 << 1
    public static let italic: Int32 = 1 << 2
    public static let underline: Int32 = 1 << 3
    public static let inverse: Int32 = 1 << 4
    public static let strikethrough: Int32 = 1 << 5
    public static let wide: Int32 = 1 << 6
    public static let wideSpacer: Int32 = 1 << 7
}

/// 终端键盘输入面板模式。
public enum TerminalKeyboardMode: String, CaseIterable, Codable, Sendable {
    case geekBuiltin
    case systemIme
    case hidden
}

/// 远端持久化终端会话页签信息（受控端上限 5 个）。
public struct TerminalSessionTab: Identifiable, Equatable, Hashable, Sendable {
    public let sessionId: String
    public var name: String
    public var shell: String
    public var rows: Int32
    public var cols: Int32
    public var createdAtUnixSecs: Int64
    public var alive: Bool

    public var id: String { sessionId }

    public init(
        sessionId: String,
        name: String,
        shell: String = "pwsh",
        rows: Int32 = 24,
        cols: Int32 = 80,
        createdAtUnixSecs: Int64 = 0,
        alive: Bool = true
    ) {
        self.sessionId = sessionId
        self.name = name
        self.shell = shell
        self.rows = rows
        self.cols = cols
        self.createdAtUnixSecs = createdAtUnixSecs
        self.alive = alive
    }
}

/// 终端可见屏幕单个字符格快照。
public struct TerminalCellItem: Equatable, Sendable {
    public let text: String
    public let foreground: TerminalCellColor
    public let background: TerminalCellColor
    public let flagsBitmask: Int32

    public var isBold: Bool { (flagsBitmask & TerminalCellFlag.bold) != 0 }
    public var isDim: Bool { (flagsBitmask & TerminalCellFlag.dim) != 0 }
    public var isItalic: Bool { (flagsBitmask & TerminalCellFlag.italic) != 0 }
    public var isUnderline: Bool { (flagsBitmask & TerminalCellFlag.underline) != 0 }
    public var isInverse: Bool { (flagsBitmask & TerminalCellFlag.inverse) != 0 }
    public var isStrikethrough: Bool { (flagsBitmask & TerminalCellFlag.strikethrough) != 0 }
    public var isWide: Bool { (flagsBitmask & TerminalCellFlag.wide) != 0 }
    public var isWideSpacer: Bool { (flagsBitmask & TerminalCellFlag.wideSpacer) != 0 }

    public init(
        text: String = " ",
        foreground: TerminalCellColor = .default,
        background: TerminalCellColor = .default,
        flagsBitmask: Int32 = 0
    ) {
        self.text = text
        self.foreground = foreground
        self.background = background
        self.flagsBitmask = flagsBitmask
    }
}

/// 单个终端会话当前屏幕字符矩阵快照（行主序展平 `cells`）。
public struct TerminalGridSnapshot: Equatable, Sendable {
    public let sessionId: String
    public let rows: Int32
    public let cols: Int32
    public let cursorRow: Int32
    public let cursorCol: Int32
    public let cursorVisible: Bool
    public let isAlternateScreen: Bool
    public let scrollOffset: Int32
    public let scrollbackLen: Int32
    public let title: String?
    public let cells: [TerminalCellItem]

    public init(
        sessionId: String,
        rows: Int32,
        cols: Int32,
        cursorRow: Int32 = 0,
        cursorCol: Int32 = 0,
        cursorVisible: Bool = true,
        isAlternateScreen: Bool = false,
        scrollOffset: Int32 = 0,
        scrollbackLen: Int32 = 0,
        title: String? = nil,
        cells: [TerminalCellItem] = []
    ) {
        self.sessionId = sessionId
        self.rows = rows
        self.cols = cols
        self.cursorRow = cursorRow
        self.cursorCol = cursorCol
        self.cursorVisible = cursorVisible
        self.isAlternateScreen = isAlternateScreen
        self.scrollOffset = scrollOffset
        self.scrollbackLen = scrollbackLen
        self.title = title
        self.cells = cells
    }

    /// 安全读取 `(row, col)` 处的单元格。
    public func cell(row: Int, col: Int) -> TerminalCellItem? {
        guard row >= 0, row < Int(rows), col >= 0, col < Int(cols) else { return nil }
        let idx = row * Int(cols) + col
        guard idx >= 0, idx < cells.count else { return nil }
        return cells[idx]
    }
}

/// 终端长按拖拽二维选区坐标。
public struct TerminalTextSelection: Equatable, Sendable {
    public var startRow: Int32
    public var startCol: Int32
    public var endRow: Int32
    public var endCol: Int32

    public init(startRow: Int32, startCol: Int32, endRow: Int32, endCol: Int32) {
        self.startRow = startRow
        self.startCol = startCol
        self.endRow = endRow
        self.endCol = endCol
    }
}

// MARK: - 双向流式文件传输模型

/// 远端文件浏览器条目类型。
public enum RemoteFsEntryKind: String, Codable, Sendable {
    case drive
    case directory
    case file

    public var isFolderLike: Bool { self == .drive || self == .directory }
}

/// 文件列表排序规则（文件夹与盘符始终置顶）。
public enum FileSortOrder: String, CaseIterable, Codable, Sendable {
    case name
    case size
    case modifiedAt

    public var displayTitle: String {
        switch self {
        case .name: "按名称"
        case .size: "按大小"
        case .modifiedAt: "按修改时间"
        }
    }
}

/// 远端目录面包屑分段模型。
public struct FileBreadcrumbSegment: Identifiable, Equatable, Hashable, Sendable {
    public let title: String
    public let targetPath: String

    public var id: String { "\(title)::\(targetPath)" }

    public init(title: String, targetPath: String) {
        self.title = title
        self.targetPath = targetPath
    }
}

/// 远端目录单条文件/文件夹条目。
public struct RemoteFileEntry: Identifiable, Equatable, Hashable, Sendable {
    public let name: String
    public let path: String
    public let kind: RemoteFsEntryKind
    public let sizeBytes: Int64
    public let modifiedUnixSecs: Int64

    public var id: String { path }

    public init(
        name: String,
        path: String,
        kind: RemoteFsEntryKind,
        sizeBytes: Int64 = 0,
        modifiedUnixSecs: Int64 = 0
    ) {
        self.name = name
        self.path = path
        self.kind = kind
        self.sizeBytes = sizeBytes
        self.modifiedUnixSecs = modifiedUnixSecs
    }
}

/// 远端目录列举快照。
public struct RemoteDirectoryListing: Equatable, Sendable {
    public let path: String
    public let parent: String?
    public let entries: [RemoteFileEntry]

    public init(path: String = "", parent: String? = nil, entries: [RemoteFileEntry] = []) {
        self.path = path
        self.parent = parent
        self.entries = entries
    }
}

/// 文件传输方向。
public enum FileTransferDirection: String, Codable, Sendable {
    case upload
    case download
}

/// 文件传输任务状态。
public enum FileTransferTaskState: String, Codable, Sendable {
    case queued
    case inProgress
    case paused
    case verifying
    case completed
    case cancelled
    case failed

    public var isActive: Bool {
        switch self {
        case .queued, .inProgress, .verifying: true
        case .paused, .completed, .cancelled, .failed: false
        }
    }

    public var canRetry: Bool {
        self == .failed || self == .cancelled
    }
}

/// 单条文件传输任务实时状态。
public struct FileTransferTaskItem: Identifiable, Equatable, Sendable {
    public let transferId: String
    public let direction: FileTransferDirection
    public let fileName: String
    public let localPath: String
    public let remotePath: String
    public let totalBytes: Int64
    public let transferredBytes: Int64
    public let bytesPerSec: Int64
    public let progressRatio: Float
    public let state: FileTransferTaskState
    public let blake3Hex: String?
    public let blake3Verified: Bool
    public let errorMessage: String?

    public var id: String { transferId }

    /// 预估剩余完成秒数（进行中且速率大于 0 时返回）。
    public var estimatedRemainingSecs: Int? {
        guard state == .inProgress, bytesPerSec > 0, totalBytes > transferredBytes else {
            return nil
        }
        return Int((totalBytes - transferredBytes) / bytesPerSec)
    }

    public init(
        transferId: String,
        direction: FileTransferDirection,
        fileName: String,
        localPath: String,
        remotePath: String,
        totalBytes: Int64,
        transferredBytes: Int64,
        bytesPerSec: Int64 = 0,
        progressRatio: Float = 0,
        state: FileTransferTaskState = .queued,
        blake3Hex: String? = nil,
        blake3Verified: Bool = false,
        errorMessage: String? = nil
    ) {
        self.transferId = transferId
        self.direction = direction
        self.fileName = fileName
        self.localPath = localPath
        self.remotePath = remotePath
        self.totalBytes = totalBytes
        self.transferredBytes = transferredBytes
        self.bytesPerSec = bytesPerSec
        self.progressRatio = progressRatio
        self.state = state
        self.blake3Hex = blake3Hex
        self.blake3Verified = blake3Verified
        self.errorMessage = errorMessage
    }
}

// MARK: - 本地 TCP 端口映射模型

/// 端口映射隧道监听状态。
public enum PortTunnelState: String, Codable, Sendable {
    case starting
    case listening
    case stopped
    case error

    public var statusLabel: String {
        switch self {
        case .starting: "启动中"
        case .listening: "监听中"
        case .stopped: "已暂停"
        case .error: "异常"
        }
    }
}

/// 本地 `127.0.0.1` 端口可用性检测与推荐结果。
public struct LocalPortCheckResult: Equatable, Sendable {
    public let requestedPort: Int
    public let available: Bool
    public let suggestedPort: Int
    public let reason: String?

    public init(requestedPort: Int, available: Bool, suggestedPort: Int, reason: String? = nil) {
        self.requestedPort = requestedPort
        self.available = available
        self.suggestedPort = suggestedPort
        self.reason = reason
    }
}

/// 单条本地 TCP 端口映射隧道快照。
public struct PortForwardTunnelItem: Identifiable, Equatable, Hashable, Sendable {
    public let ruleId: String
    public var name: String
    public let bindHost: String
    public let localPort: Int
    public let remoteHost: String
    public let remotePort: Int
    public var enabled: Bool
    public var state: PortTunnelState
    public var activeConnections: Int
    public var totalConnections: Int64
    public var bytesTx: Int64
    public var bytesRx: Int64
    public var localUrlHint: String?
    public var lastError: String?

    public var id: String { ruleId }

    /// 本地一键复制地址（如 `127.0.0.1:5173`）。
    public var localEndpointText: String { "\(bindHost):\(localPort)" }

    public init(
        ruleId: String,
        name: String,
        bindHost: String = "127.0.0.1",
        localPort: Int,
        remoteHost: String = "127.0.0.1",
        remotePort: Int,
        enabled: Bool = true,
        state: PortTunnelState = .listening,
        activeConnections: Int = 0,
        totalConnections: Int64 = 0,
        bytesTx: Int64 = 0,
        bytesRx: Int64 = 0,
        localUrlHint: String? = nil,
        lastError: String? = nil
    ) {
        self.ruleId = ruleId
        self.name = name
        self.bindHost = bindHost
        self.localPort = localPort
        self.remoteHost = remoteHost
        self.remotePort = remotePort
        self.enabled = enabled
        self.state = state
        self.activeConnections = activeConnections
        self.totalConnections = totalConnections
        self.bytesTx = bytesTx
        self.bytesRx = bytesRx
        self.localUrlHint = localUrlHint
        self.lastError = lastError
    }
}

/// 格式化字节文件大小的可读纯函数（供文件传输与端口映射流量统计共用）。
public enum ByteSizeFormatter {
    /// 将字节数格式化为紧凑人类可读字符串（如 `31.4 MB`、`840 KB`）。
    public static func format(_ bytes: Int64) -> String {
        let safe = max(bytes, 0)
        if safe < 1024 {
            return "\(safe) B"
        }
        let kb = Double(safe) / 1024.0
        if kb < 1024.0 {
            return String(format: "%.1f KB", kb)
        }
        let mb = kb / 1024.0
        if mb < 1024.0 {
            return String(format: "%.1f MB", mb)
        }
        let gb = mb / 1024.0
        return String(format: "%.2f GB", gb)
    }
}
