// @author kongweiguang
package com.nndesk.mobile.bridge

import androidx.compose.runtime.Immutable

/**
 * 被控端单用户会话允许保活的最大持久化终端数。
 */
const val MAX_TERMINAL_SESSIONS: Int = 5

/**
 * 终端单元格色彩语义，交由 `NnDeskPalette` 按当前浅/深主题解析为真实颜色。
 */
@Immutable
sealed interface TerminalColorSpec {
    data object Default : TerminalColorSpec
    data class Ansi(val index: Int) : TerminalColorSpec
    data class Indexed(val index: Int) : TerminalColorSpec
    data class Rgb(val r: Int, val g: Int, val b: Int) : TerminalColorSpec
}

/**
 * 终端网格单个字符单元视图模型。
 *
 * 设计原因：使用完整 UTF-16 `String` 承载单个字簇（而非单 `Char`），避免 Emoji 与 Nerd Font 代理对被截断乱码。
 */
@Immutable
data class TerminalCellUi(
    val text: String = " ",
    val fg: TerminalColorSpec = TerminalColorSpec.Default,
    val bg: TerminalColorSpec = TerminalColorSpec.Default,
    val bold: Boolean = false,
    val dim: Boolean = false,
    val italic: Boolean = false,
    val underline: Boolean = false,
    val inverse: Boolean = false,
    val strikethrough: Boolean = false,
    val wide: Boolean = false,
    val wideSpacer: Boolean = false,
)

/**
 * 终端光标行列位置与可见性快照。
 */
@Immutable
data class TerminalCursorUi(
    val row: Int = 0,
    val col: Int = 0,
    val visible: Boolean = true,
)

/**
 * 命名持久化终端会话标签摘要。
 */
@Immutable
data class TerminalSessionTabUi(
    val sessionId: String,
    val name: String,
    val shell: String,
    val rows: Int = 24,
    val cols: Int = 80,
    val alive: Boolean = true,
)

/**
 * 当前活跃终端会话的可见网格快照。
 */
@Immutable
data class TerminalGridUiSnapshot(
    val sessionId: String,
    val rows: Int,
    val cols: Int,
    val visibleLines: List<List<TerminalCellUi>>,
    val cursor: TerminalCursorUi = TerminalCursorUi(),
    val scrollOffset: Int = 0,
    val scrollbackLen: Int = 0,
    /** 是否处于备用屏幕（如 `vim`、`tmux`、`htop`），决定方向键走 Application Cursor（SS3）序列。 */
    val isAlternateScreen: Boolean = false,
)

/**
 * 远程终端页面或会话内终端抽屉的完整响应式状态。
 */
@Immutable
data class TerminalUiState(
    val peerName: String = "远端主机",
    val endpointId: String = "",
    val connecting: Boolean = false,
    val sessions: List<TerminalSessionTabUi> = emptyList(),
    val activeSessionId: String? = null,
    val activeGrid: TerminalGridUiSnapshot? = null,
    val maxSessions: Int = MAX_TERMINAL_SESSIONS,
    val statusMessage: String? = null,
    val errorMessage: String? = null,
)

/**
 * 远端文件系统条目分类（盘符/根目录、文件夹、普通文件）。
 */
enum class RemoteEntryKind {
    DRIVE,
    DIRECTORY,
    FILE,
}

/**
 * 远端目录浏览器单条项目元数据。
 */
@Immutable
data class RemoteFsEntryUi(
    val name: String,
    val path: String,
    val kind: RemoteEntryKind,
    val sizeBytes: Long = 0L,
    val modifiedUnixSecs: Long = 0L,
)

/**
 * 文件传输方向（相对手机主控端视角）。
 */
enum class TransferDirectionUi {
    UPLOAD,
    DOWNLOAD,
}

/**
 * 文件传输显式阶段，包含 `VERIFYING` 增量 BLAKE3 完整性终验阶段。
 */
enum class TransferPhaseUi {
    QUEUED,
    IN_PROGRESS,
    PAUSED,
    VERIFYING,
    COMPLETED,
    CANCELLED,
    FAILED,
}

/**
 * 单条双向文件传输任务实时状态。
 */
@Immutable
data class TransferItemUi(
    val transferId: String,
    val direction: TransferDirectionUi,
    val fileName: String,
    val localPathOrUri: String,
    val remotePath: String,
    val totalBytes: Long,
    val transferredBytes: Long,
    val bytesPerSec: Long = 0L,
    val state: TransferPhaseUi = TransferPhaseUi.QUEUED,
    val blake3Hex: String? = null,
    val blake3Verified: Boolean = false,
    val errorMessage: String? = null,
) {
    /**
     * 计算 `[0f, 1f]` 范围内的传输进度比例，防零字节文件除零异常。
     */
    val progressRatio: Float
        get() = if (totalBytes <= 0L) {
            if (state == TransferPhaseUi.COMPLETED) 1f else 0f
        } else {
            (transferredBytes.toDouble() / totalBytes.toDouble()).toFloat().coerceIn(0f, 1f)
        }
}

/**
 * 文件浏览与双向传输页/抽屉完整响应式状态。
 */
@Immutable
data class FileTransferUiState(
    val peerName: String = "远端主机",
    val endpointId: String = "",
    val currentPath: String = "",
    val parentPath: String? = null,
    val entries: List<RemoteFsEntryUi> = emptyList(),
    val loadingDirectory: Boolean = false,
    val directoryError: String? = null,
    val transfers: List<TransferItemUi> = emptyList(),
    val statusMessage: String? = null,
)
