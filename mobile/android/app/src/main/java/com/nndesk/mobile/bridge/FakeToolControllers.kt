// @author kongweiguang
package com.nndesk.mobile.bridge

import android.net.Uri
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * 内存可交互远程终端控制器实现，支持多标签创建/重命名/切换/输入回显，供预览与单测使用。
 */
class FakeTerminalController(
    peerName: String = "bwy-workstation",
    endpointId: String = "75181fff98ab45ef0ac4",
) : TerminalController {
    private var clipboardBuffer: String? = null
    private val buffers = linkedMapOf<String, MutableList<String>>()
    private val _state: MutableStateFlow<TerminalUiState>

    init {
        val initId = "term-1"
        buffers[initId] = mutableListOf(
            "nnDesk Persistent Terminal [PowerShell 7.5]",
            "PS C:\\Users\\kong> ",
        )
        val tab = TerminalSessionTabUi(
            sessionId = initId,
            name = "终端 1",
            shell = "pwsh",
            rows = 24,
            cols = 80,
        )
        _state = MutableStateFlow(
            TerminalUiState(
                peerName = peerName,
                endpointId = endpointId,
                sessions = listOf(tab),
                activeSessionId = initId,
                activeGrid = buildGrid(initId, 24, 80, buffers[initId].orEmpty()),
            ),
        )
    }

    override val state: StateFlow<TerminalUiState> = _state.asStateFlow()

    override fun createSession(shell: String?, name: String?, rows: Int, cols: Int) {
        _state.update { cur ->
            if (cur.sessions.size >= MAX_TERMINAL_SESSIONS) {
                return@update cur.copy(errorMessage = "持久化终端会话已达 $MAX_TERMINAL_SESSIONS 个上限")
            }
            val index = cur.sessions.size + 1
            val id = "term-${UUID.randomUUID().toString().take(8)}"
            val resolvedShell = shell ?: "pwsh"
            val resolvedName = name?.trim()?.ifEmpty { null } ?: "终端 $index"
            buffers[id] = mutableListOf("[$resolvedShell] ready", "$ ")
            val tab = TerminalSessionTabUi(id, resolvedName, resolvedShell, rows, cols)
            cur.copy(
                sessions = cur.sessions + tab,
                activeSessionId = id,
                activeGrid = buildGrid(id, rows, cols, buffers[id].orEmpty()),
                errorMessage = null,
            )
        }
    }

    override fun switchSession(sessionId: String) {
        _state.update { cur ->
            val tab = cur.sessions.find { it.sessionId == sessionId } ?: return@update cur
            cur.copy(
                activeSessionId = sessionId,
                activeGrid = buildGrid(sessionId, tab.rows, tab.cols, buffers[sessionId].orEmpty()),
            )
        }
    }

    override fun attachSession(sessionId: String, rows: Int, cols: Int) {
        switchSession(sessionId)
        resize(rows, cols)
    }

    override fun renameSession(sessionId: String, newName: String) {
        val trimmed = newName.trim()
        if (trimmed.isEmpty()) return
        _state.update { cur ->
            cur.copy(
                sessions = cur.sessions.map {
                    if (it.sessionId == sessionId) it.copy(name = trimmed) else it
                },
            )
        }
    }

    override fun closeSession(sessionId: String) {
        buffers.remove(sessionId)
        _state.update { cur ->
            val rest = cur.sessions.filterNot { it.sessionId == sessionId }
            val nextActive = rest.firstOrNull()
            cur.copy(
                sessions = rest,
                activeSessionId = nextActive?.sessionId,
                activeGrid = nextActive?.let {
                    buildGrid(it.sessionId, it.rows, it.cols, buffers[it.sessionId].orEmpty())
                },
            )
        }
    }

    override fun resize(rows: Int, cols: Int) {
        val safeRows = rows.coerceIn(1, 500)
        val safeCols = cols.coerceIn(2, 1000)
        _state.update { cur ->
            val activeId = cur.activeSessionId ?: return@update cur
            cur.copy(
                sessions = cur.sessions.map {
                    if (it.sessionId == activeId) it.copy(rows = safeRows, cols = safeCols) else it
                },
                activeGrid = buildGrid(activeId, safeRows, safeCols, buffers[activeId].orEmpty()),
            )
        }
    }

    override fun sendStdin(bytes: ByteArray) {
        val text = bytes.decodeToString()
        val activeId = _state.value.activeSessionId ?: return
        val lines = buffers.getOrPut(activeId) { mutableListOf("$ ") }
        for (ch in text) {
            when (ch) {
                '\r', '\n' -> lines.add("$ ")
                '\u007f', '\b' -> {
                    val last = lines.lastOrNull().orEmpty()
                    if (last.length > 2) {
                        lines[lines.lastIndex] = last.dropLast(1)
                    }
                }
                else -> {
                    if (lines.isEmpty()) lines.add("")
                    lines[lines.lastIndex] = lines.last() + ch
                }
            }
        }
        _state.update { cur ->
            val grid = cur.activeGrid ?: return@update cur
            cur.copy(activeGrid = buildGrid(activeId, grid.rows, grid.cols, lines))
        }
    }

    override fun scrollBy(deltaLines: Int) {
        _state.update { cur ->
            val grid = cur.activeGrid ?: return@update cur
            val nextOffset = (grid.scrollOffset + deltaLines).coerceIn(0, grid.scrollbackLen)
            cur.copy(activeGrid = grid.copy(scrollOffset = nextOffset))
        }
    }

    override fun scrollToBottom() {
        _state.update { cur ->
            val grid = cur.activeGrid ?: return@update cur
            cur.copy(activeGrid = grid.copy(scrollOffset = 0))
        }
    }

    override fun extractSelectionText(
        startRow: Int,
        startCol: Int,
        endRow: Int,
        endCol: Int,
    ): String {
        val grid = _state.value.activeGrid ?: return ""
        val r0 = minOf(startRow, endRow).coerceIn(0, (grid.rows - 1).coerceAtLeast(0))
        val r1 = maxOf(startRow, endRow).coerceIn(0, (grid.rows - 1).coerceAtLeast(0))
        return (r0..r1).joinToString("\n") { r ->
            val rowCells = grid.visibleLines.getOrNull(r).orEmpty()
            val c0 = if (r == r0) minOf(startCol, endCol).coerceAtLeast(0) else 0
            val c1 = if (r == r1) maxOf(startCol, endCol).coerceAtMost(rowCells.lastIndex) else rowCells.lastIndex
            if (c0 <= c1 && rowCells.isNotEmpty()) {
                rowCells.subList(c0, c1 + 1).filterNot { it.wideSpacer }.joinToString("") { it.text }.trimEnd()
            } else {
                ""
            }
        }
    }

    override fun copyToClipboard(text: String) {
        clipboardBuffer = text
        _state.update { it.copy(statusMessage = "已复制选区内容") }
    }

    override fun readClipboardText(): String? = clipboardBuffer

    override fun dismissMessage() {
        _state.update { it.copy(statusMessage = null, errorMessage = null) }
    }

    override fun close() = Unit

    private fun buildGrid(
        sessionId: String,
        rows: Int,
        cols: Int,
        rawLines: List<String>,
    ): TerminalGridUiSnapshot {
        val visible = List(rows) { r ->
            val text = rawLines.getOrNull(r).orEmpty()
            List(cols) { c ->
                TerminalCellUi(text = text.getOrNull(c)?.toString() ?: " ")
            }
        }
        val curRow = (rawLines.lastIndex).coerceIn(0, (rows - 1).coerceAtLeast(0))
        val curCol = (rawLines.lastOrNull()?.length ?: 0).coerceIn(0, (cols - 1).coerceAtLeast(0))
        return TerminalGridUiSnapshot(
            sessionId = sessionId,
            rows = rows,
            cols = cols,
            visibleLines = visible,
            cursor = TerminalCursorUi(row = curRow, col = curCol, visible = true),
            scrollOffset = 0,
            scrollbackLen = (rawLines.size - rows).coerceAtLeast(0),
        )
    }
}

/**
 * 内存可交互文件传输控制器实现，供预览与单元测试驱动目录浏览及任务队列状态机。
 */
class FakeFileTransferController(
    peerName: String = "bwy-workstation",
    endpointId: String = "75181fff98ab45ef0ac4",
) : FileTransferController {
    private val _state = MutableStateFlow(
        FileTransferUiState(
            peerName = peerName,
            endpointId = endpointId,
            currentPath = "C:\\Users\\kong\\Desktop",
            parentPath = "C:\\Users\\kong",
            entries = listOf(
                RemoteFsEntryUi("Projects", "C:\\Users\\kong\\Desktop\\Projects", RemoteEntryKind.DIRECTORY, 0L, 1_733_000_000L),
                RemoteFsEntryUi("architecture.pdf", "C:\\Users\\kong\\Desktop\\architecture.pdf", RemoteEntryKind.FILE, 4_280_320L, 1_733_010_000L),
                RemoteFsEntryUi("release-notes.md", "C:\\Users\\kong\\Desktop\\release-notes.md", RemoteEntryKind.FILE, 18_432L, 1_733_020_000L),
            ),
        ),
    )
    override val state: StateFlow<FileTransferUiState> = _state.asStateFlow()

    override fun navigateToRoots() {
        _state.update {
            it.copy(
                currentPath = "",
                parentPath = null,
                entries = listOf(
                    RemoteFsEntryUi("C:\\", "C:\\", RemoteEntryKind.DRIVE),
                    RemoteFsEntryUi("D:\\", "D:\\", RemoteEntryKind.DRIVE),
                ),
                directoryError = null,
            )
        }
    }

    override fun navigateTo(path: String) {
        _state.update {
            it.copy(
                currentPath = path,
                parentPath = path.substringBeforeLast('\\', "").ifEmpty { null },
                directoryError = null,
            )
        }
    }

    override fun navigateUp() {
        val parent = _state.value.parentPath
        if (parent == null) navigateToRoots() else navigateTo(parent)
    }

    override fun refreshDirectory() {
        _state.update { it.copy(loadingDirectory = false, directoryError = null) }
    }

    override fun createRemoteDirectory(name: String) {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return
        _state.update { cur ->
            val sep = if (cur.currentPath.endsWith("\\") || cur.currentPath.endsWith("/")) "" else "\\"
            val newEntry = RemoteFsEntryUi(
                name = trimmed,
                path = "${cur.currentPath}$sep$trimmed",
                kind = RemoteEntryKind.DIRECTORY,
                modifiedUnixSecs = System.currentTimeMillis() / 1000L,
            )
            cur.copy(
                entries = listOf(newEntry) + cur.entries,
                statusMessage = "已新建文件夹 $trimmed",
            )
        }
    }

    override fun uploadUris(uris: List<Uri>) {
        if (uris.isEmpty()) return
        _state.update { cur ->
            val added = uris.mapIndexed { idx, uri ->
                val name = uri.lastPathSegment?.substringAfterLast('/') ?: "upload-$idx.bin"
                TransferItemUi(
                    transferId = UUID.randomUUID().toString(),
                    direction = TransferDirectionUi.UPLOAD,
                    fileName = name,
                    localPathOrUri = uri.toString(),
                    remotePath = "${cur.currentPath}\\$name",
                    totalBytes = 1_048_576L,
                    transferredBytes = 1_048_576L,
                    bytesPerSec = 12_500_000L,
                    state = TransferPhaseUi.COMPLETED,
                    blake3Verified = true,
                )
            }
            cur.copy(transfers = added + cur.transfers)
        }
    }

    override fun downloadToUri(remoteFile: RemoteFsEntryUi, destinationUri: Uri) {
        enqueueFakeDownload(remoteFile, destinationUri.toString())
    }

    override fun downloadAndShare(remoteFile: RemoteFsEntryUi) {
        enqueueFakeDownload(remoteFile, "cache://${remoteFile.name}")
    }

    private fun enqueueFakeDownload(remoteFile: RemoteFsEntryUi, dest: String) {
        val item = TransferItemUi(
            transferId = UUID.randomUUID().toString(),
            direction = TransferDirectionUi.DOWNLOAD,
            fileName = remoteFile.name,
            localPathOrUri = dest,
            remotePath = remoteFile.path,
            totalBytes = remoteFile.sizeBytes.coerceAtLeast(1024L),
            transferredBytes = remoteFile.sizeBytes.coerceAtLeast(1024L),
            bytesPerSec = 18_400_000L,
            state = TransferPhaseUi.COMPLETED,
            blake3Verified = true,
        )
        _state.update { it.copy(transfers = listOf(item) + it.transfers) }
    }

    override fun cancelTransfer(transferId: String) {
        _state.update { cur ->
            cur.copy(
                transfers = cur.transfers.map {
                    if (it.transferId == transferId) it.copy(state = TransferPhaseUi.CANCELLED) else it
                },
            )
        }
    }

    override fun retryTransfer(transferId: String) {
        _state.update { cur ->
            cur.copy(
                transfers = cur.transfers.map {
                    if (it.transferId == transferId) {
                        it.copy(
                            transferredBytes = it.totalBytes,
                            state = TransferPhaseUi.COMPLETED,
                            blake3Verified = true,
                            errorMessage = null,
                        )
                    } else {
                        it
                    }
                },
            )
        }
    }

    override fun clearCompletedTransfers() {
        _state.update { cur ->
            cur.copy(
                transfers = cur.transfers.filterNot {
                    it.state == TransferPhaseUi.COMPLETED || it.state == TransferPhaseUi.CANCELLED
                },
            )
        }
    }

    override fun dismissMessage() {
        _state.update { it.copy(statusMessage = null, directoryError = null) }
    }

    override fun close() = Unit
}
