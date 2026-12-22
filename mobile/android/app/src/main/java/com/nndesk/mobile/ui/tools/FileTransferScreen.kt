// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nndesk.mobile.bridge.FakeFileTransferController
import com.nndesk.mobile.bridge.FileTransferController
import com.nndesk.mobile.bridge.FileTransferUiState
import com.nndesk.mobile.bridge.RemoteFsEntryUi
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 流式双向文件浏览与传输页 / 远控会话侧边抽屉：
 * - 签名严格对齐 `navigation` 契约，支持全屏直开与远控会话内 `380.dp` 抽屉双形态自适应；
 * - 全程基于 Android SAF（`OpenMultipleDocuments` / `CreateDocument`）与应用受控目录分享，无需申请全盘存储权限；
 * - 集成 [RemoteFileBrowser] 与 [TransferQueueSheet]，完整闭环上传、下载、BLAKE3 校验、二次确认取消与失败重试。
 */
@Composable
fun FileTransferScreen(
    controller: FileTransferController,
    onBack: () -> Unit,
    inSessionDrawer: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val uiState by controller.state.collectAsStateWithLifecycle()
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing

    var selectedPaths by remember { mutableStateOf<Set<String>>(emptySet()) }
    var sortField by rememberSaveable { mutableStateOf(RemoteFileSortField.NAME) }
    var sortOrder by rememberSaveable { mutableStateOf(RemoteFileSortOrder.ASC) }
    var showQueueSheet by rememberSaveable { mutableStateOf(false) }
    var showCreateFolderDialog by remember { mutableStateOf(false) }
    var newFolderDraft by remember { mutableStateOf("") }
    var newFolderValidationError by remember { mutableStateOf<String?>(null) }
    var pendingSaveEntry by remember { mutableStateOf<RemoteFsEntryUi?>(null) }

    // 切换目录时清空多选勾选状态
    LaunchedEffect(uiState.currentPath) {
        selectedPaths = emptySet()
    }

    // 返回键优先退出多选态，其次返回上一层页面/关闭抽屉
    BackHandler(enabled = true) {
        if (selectedPaths.isNotEmpty()) {
            selectedPaths = emptySet()
        } else {
            onBack()
        }
    }

    // 1. 手机多选文档/图片上传 SAF 启动器
    val uploadDocumentsLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        if (uris.isNotEmpty()) {
            controller.uploadUris(uris)
            showQueueSheet = true
        }
    }

    // 2. 远端文件下载另存为到手机指定目录 SAF 启动器
    val saveDocumentLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("*/*"),
    ) { destUri ->
        val target = pendingSaveEntry
        pendingSaveEntry = null
        if (destUri != null && target != null) {
            controller.downloadToUri(target, destUri)
            showQueueSheet = true
        }
    }

    val panelContent: @Composable (Modifier) -> Unit = { panelModifier ->
        Column(modifier = panelModifier.background(colors.background)) {
            FileTransferHeaderBar(
                uiState = uiState,
                inSessionDrawer = inSessionDrawer,
                onBack = onBack,
                onOpenQueue = { showQueueSheet = true },
            )

            FileTransferStatusBanner(
                statusMessage = uiState.statusMessage,
                onDismiss = controller::dismissMessage,
            )

            RemoteFileBrowser(
                currentPath = uiState.currentPath,
                entries = uiState.entries,
                loadingDirectory = uiState.loadingDirectory,
                directoryError = uiState.directoryError,
                selectedFilePaths = selectedPaths,
                sortField = sortField,
                sortOrder = sortOrder,
                onNavigateToRoots = controller::navigateToRoots,
                onNavigateToPath = controller::navigateTo,
                onNavigateUp = controller::navigateUp,
                onRefresh = controller::refreshDirectory,
                onRequestCreateFolder = {
                    newFolderDraft = ""
                    newFolderValidationError = null
                    showCreateFolderDialog = true
                },
                onSortChanged = { nextField, nextOrder ->
                    sortField = nextField
                    sortOrder = nextOrder
                },
                onToggleSelectFile = { entry ->
                    selectedPaths = if (entry.path in selectedPaths) {
                        selectedPaths - entry.path
                    } else {
                        selectedPaths + entry.path
                    }
                },
                onSelectAllFiles = { files ->
                    selectedPaths = files.mapTo(linkedSetOf()) { it.path }
                },
                onClearSelection = { selectedPaths = emptySet() },
                onDownloadToDevicePicker = { entry ->
                    pendingSaveEntry = entry
                    saveDocumentLauncher.launch(entry.name)
                },
                onDownloadAndShare = { entry ->
                    controller.downloadAndShare(entry)
                    showQueueSheet = true
                },
                onBatchDownloadAndShare = { files ->
                    files.forEach { controller.downloadAndShare(it) }
                    selectedPaths = emptySet()
                    showQueueSheet = true
                },
                modifier = Modifier.weight(1f),
            )

            FileTransferBottomActionBar(
                transfers = uiState.transfers,
                canUploadToCurrentPath = uiState.currentPath.isNotEmpty(),
                onOpenQueueSheet = { showQueueSheet = true },
                onUploadClick = {
                    uploadDocumentsLauncher.launch(arrayOf("*/*"))
                },
            )
        }
    }

    if (inSessionDrawer) {
        val drawerShape = RoundedCornerShape(topStart = 20.dp, bottomStart = 20.dp)
        val rightDrawerCutoutInsets =
            WindowInsets.displayCutout.only(WindowInsetsSides.End + WindowInsetsSides.Vertical)
        val rightDrawerNavInsets =
            WindowInsets.navigationBars.only(WindowInsetsSides.End + WindowInsetsSides.Bottom)
        panelContent(
            modifier
                .width(spacing.fileDrawerWidth)
                .fillMaxHeight()
                .clip(drawerShape)
                .background(colors.background)
                .border(spacing.hairline, colors.popupBorder, drawerShape)
                .windowInsetsPadding(rightDrawerCutoutInsets)
                .windowInsetsPadding(rightDrawerNavInsets),
        )
    } else {
        panelContent(
            modifier
                .fillMaxSize()
                .background(colors.sidebar)
                .statusBarsPadding()
                .displayCutoutPadding()
                .navigationBarsPadding(),
        )
    }

    // 实时传输队列底部弹窗
    if (showQueueSheet) {
        TransferQueueSheet(
            transfers = uiState.transfers,
            onDismiss = { showQueueSheet = false },
            onCancelTransfer = controller::cancelTransfer,
            onRetryTransfer = controller::retryTransfer,
            onClearCompleted = controller::clearCompletedTransfers,
        )
    }

    // 新建远端文件夹输入弹窗（拦截斜杠与路径穿越符号）
    if (showCreateFolderDialog) {
        AlertDialog(
            onDismissRequest = { showCreateFolderDialog = false },
            title = { Text("新建远端文件夹", style = NnDeskTheme.typography.heading) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(spacing.xs)) {
                    OutlinedTextField(
                        value = newFolderDraft,
                        onValueChange = {
                            newFolderDraft = it.take(64)
                            newFolderValidationError = null
                        },
                        singleLine = true,
                        label = { Text("文件夹名称") },
                        isError = newFolderValidationError != null,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    val err = newFolderValidationError
                    if (err != null) {
                        Text(text = err, style = NnDeskTheme.typography.xs, color = colors.danger)
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val trimmed = newFolderDraft.trim()
                        val invalid = trimmed.isEmpty() ||
                            trimmed == "." ||
                            trimmed == ".." ||
                            trimmed.contains('/') ||
                            trimmed.contains('\\')
                        if (invalid) {
                            newFolderValidationError = "请输入合法名称（不能包含 /、\\ 或 ..）"
                        } else {
                            controller.createRemoteDirectory(trimmed)
                            showCreateFolderDialog = false
                        }
                    },
                ) {
                    Text("创建")
                }
            },
            dismissButton = {
                TextButton(onClick = { showCreateFolderDialog = false }) {
                    Text("取消")
                }
            },
        )
    }
}

/** 顶部标题栏：展示远端主机名称与传输任务队列快捷开启角标。 */
@Composable
private fun FileTransferHeaderBar(
    uiState: FileTransferUiState,
    inSessionDrawer: Boolean,
    onBack: () -> Unit,
    onOpenQueue: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(if (inSessionDrawer) 48.dp else spacing.topBarHeight)
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(role = Role.Button, onClick = onBack),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (inSessionDrawer) Icons.Outlined.Close else Icons.AutoMirrored.Outlined.ArrowBack,
                contentDescription = if (inSessionDrawer) "收起文件抽屉" else "返回",
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }

        Column(modifier = Modifier.weight(1f).padding(horizontal = spacing.xs)) {
            Text(
                text = "${uiState.peerName} · 文件传输",
                style = typography.heading,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (uiState.currentPath.isEmpty()) {
                Text(
                    text = "请先进入具体磁盘目录后上传文件",
                    style = typography.micro,
                    color = colors.muted,
                    maxLines = 1,
                )
            }
        }

        Row(
            modifier = Modifier
                .padding(end = spacing.sm)
                .clip(shapes.pill)
                .background(colors.surface)
                .border(spacing.hairline, colors.borderStrong, shapes.pill)
                .clickable(role = Role.Button, onClick = onOpenQueue)
                .padding(horizontal = spacing.sm, vertical = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            Icon(
                imageVector = Icons.Outlined.SwapVert,
                contentDescription = null,
                tint = colors.accent,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = "${uiState.transfers.size}",
                style = typography.monoXs,
                color = colors.foreground,
            )
        }
    }
}

/** 轻量无抖动顶部操作反馈条（如新建文件夹成功提示）。 */
@Composable
private fun FileTransferStatusBanner(
    statusMessage: String?,
    onDismiss: () -> Unit,
) {
    if (statusMessage.isNullOrBlank()) return
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.accentSoft)
            .border(spacing.hairline, colors.border)
            .padding(horizontal = spacing.md, vertical = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = statusMessage,
            style = typography.xs,
            color = colors.foreground,
            modifier = Modifier.weight(1f),
        )
        Icon(
            imageVector = Icons.Outlined.Close,
            contentDescription = "关闭状态提示",
            tint = colors.muted,
            modifier = Modifier
                .size(16.dp)
                .clickable(role = Role.Button, onClick = onDismiss),
        )
    }
}

@Preview(showBackground = true, widthDp = 390, heightDp = 760)
@Composable
private fun FileTransferScreenPreview() {
    NnDeskTheme {
        FileTransferScreen(
            controller = remember { FakeFileTransferController() },
            onBack = {},
        )
    }
}
