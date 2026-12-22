// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.outlined.Sort
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.SelectAll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.RemoteEntryKind
import com.nndesk.mobile.bridge.RemoteFsEntryUi
import com.nndesk.mobile.theme.NnDeskTheme

private val BROWSER_TOOLBAR_HEIGHT = 48.dp

/**
 * 远端电脑目录浏览器主体：
 * - 顶部 `48.dp` 面包屑导航栏（上级、逐级路径点击跳转、新建文件夹、文件夹优先排序、静默刷新）；
 * - 支持单击文件夹/盘符深入浏览、单击文件另存为或快速下载分享、长按文件进入多选批量下载模式。
 */
@Composable
fun RemoteFileBrowser(
    currentPath: String,
    entries: List<RemoteFsEntryUi>,
    loadingDirectory: Boolean,
    directoryError: String?,
    selectedFilePaths: Set<String>,
    sortField: RemoteFileSortField,
    sortOrder: RemoteFileSortOrder,
    onNavigateToRoots: () -> Unit,
    onNavigateToPath: (String) -> Unit,
    onNavigateUp: () -> Unit,
    onRefresh: () -> Unit,
    onRequestCreateFolder: () -> Unit,
    onSortChanged: (RemoteFileSortField, RemoteFileSortOrder) -> Unit,
    onToggleSelectFile: (RemoteFsEntryUi) -> Unit,
    onSelectAllFiles: (List<RemoteFsEntryUi>) -> Unit,
    onClearSelection: () -> Unit,
    onDownloadToDevicePicker: (RemoteFsEntryUi) -> Unit,
    onDownloadAndShare: (RemoteFsEntryUi) -> Unit,
    onBatchDownloadAndShare: (List<RemoteFsEntryUi>) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing

    val sortedEntries = remember(entries, sortField, sortOrder) {
        sortRemoteEntriesFolderFirst(
            entries = entries,
            field = sortField,
            order = sortOrder,
            kindRankSelector = { entry ->
                when (entry.kind) {
                    RemoteEntryKind.DRIVE -> 0
                    RemoteEntryKind.DIRECTORY -> 1
                    RemoteEntryKind.FILE -> 2
                }
            },
            nameSelector = { it.name },
            sizeSelector = { it.sizeBytes },
            modifiedSelector = { it.modifiedUnixSecs },
        )
    }

    val selectableFiles = remember(sortedEntries) {
        sortedEntries.filter { it.kind == RemoteEntryKind.FILE }
    }
    val multiSelectActive = selectedFilePaths.isNotEmpty()

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.background),
    ) {
        BreadcrumbToolbar(
            currentPath = currentPath,
            loading = loadingDirectory,
            sortField = sortField,
            sortOrder = sortOrder,
            onNavigateToRoots = onNavigateToRoots,
            onNavigateToPath = onNavigateToPath,
            onNavigateUp = onNavigateUp,
            onRefresh = onRefresh,
            onRequestCreateFolder = onRequestCreateFolder,
            onSortChanged = onSortChanged,
        )

        if (multiSelectActive) {
            MultiSelectionToolbar(
                selectedCount = selectedFilePaths.size,
                totalSelectableCount = selectableFiles.size,
                onSelectAll = {
                    if (selectedFilePaths.size == selectableFiles.size) {
                        onClearSelection()
                    } else {
                        onSelectAllFiles(selectableFiles)
                    }
                },
                onBatchDownload = {
                    val targets = selectableFiles.filter { it.path in selectedFilePaths }
                    if (targets.isNotEmpty()) onBatchDownloadAndShare(targets)
                },
                onClearSelection = onClearSelection,
            )
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when {
                directoryError != null -> {
                    DirectoryErrorState(
                        rawError = directoryError,
                        canGoUp = currentPath.isNotEmpty(),
                        onNavigateUp = onNavigateUp,
                        onRetry = onRefresh,
                    )
                }
                sortedEntries.isEmpty() && !loadingDirectory -> {
                    EmptyDirectoryState(isRoot = currentPath.isEmpty(), onRefresh = onRefresh)
                }
                else -> {
                    LazyColumn(
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(vertical = spacing.xs),
                    ) {
                        items(
                            items = sortedEntries,
                            key = { "${it.kind.name}:${it.path}" },
                        ) { entry ->
                            RemoteEntryRow(
                                entry = entry,
                                isSelected = entry.path in selectedFilePaths,
                                multiSelectActive = multiSelectActive,
                                onOpenFolder = { onNavigateToPath(entry.path) },
                                onToggleSelect = { onToggleSelectFile(entry) },
                                onSaveToDevice = { onDownloadToDevicePicker(entry) },
                                onQuickDownloadShare = { onDownloadAndShare(entry) },
                            )
                            HorizontalDivider(
                                thickness = spacing.hairline,
                                color = colors.border,
                                modifier = Modifier.padding(start = 56.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

/** 顶部 `48.dp` 面包屑与操作栏：上级、自动滚至尾部的可点击面包屑、新建文件夹、排序与静默微旋刷新。 */
@Composable
private fun BreadcrumbToolbar(
    currentPath: String,
    loading: Boolean,
    sortField: RemoteFileSortField,
    sortOrder: RemoteFileSortOrder,
    onNavigateToRoots: () -> Unit,
    onNavigateToPath: (String) -> Unit,
    onNavigateUp: () -> Unit,
    onRefresh: () -> Unit,
    onRequestCreateFolder: () -> Unit,
    onSortChanged: (RemoteFileSortField, RemoteFileSortOrder) -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val breadcrumbs = remember(currentPath) { parseBreadcrumbs(currentPath) }
    val scrollState = rememberScrollState()
    var sortMenuExpanded by remember { mutableStateOf(false) }
    val canGoUp = currentPath.isNotEmpty()

    LaunchedEffect(breadcrumbs) {
        scrollState.animateScrollTo(scrollState.maxValue)
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(BROWSER_TOOLBAR_HEIGHT)
            .background(colors.surfaceSubtle)
            .border(width = spacing.hairline, color = colors.border),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(enabled = canGoUp, role = Role.Button, onClick = onNavigateUp),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.ArrowUpward,
                contentDescription = "返回上级目录",
                tint = if (canGoUp) colors.foreground else colors.subtle,
                modifier = Modifier.size(19.dp),
            )
        }

        Row(
            modifier = Modifier
                .weight(1f)
                .horizontalScroll(scrollState)
                .padding(horizontal = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            breadcrumbs.forEachIndexed { idx, crumb ->
                val isLast = idx == breadcrumbs.lastIndex
                Box(
                    modifier = Modifier
                        .clip(shapes.sm)
                        .clickable(role = Role.Button) {
                            if (crumb.isRoot) onNavigateToRoots() else onNavigateToPath(crumb.targetPath)
                        }
                        .padding(horizontal = spacing.xs, vertical = spacing.xs),
                ) {
                    Text(
                        text = crumb.label,
                        style = if (isLast) typography.smMedium else typography.sm,
                        color = if (isLast) colors.foreground else colors.muted,
                        maxLines = 1,
                    )
                }
                if (!isLast) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.subtle,
                        modifier = Modifier.size(15.dp),
                    )
                }
            }
        }

        if (canGoUp) {
            Box(
                modifier = Modifier
                    .size(spacing.minTouchTarget)
                    .clickable(role = Role.Button, onClick = onRequestCreateFolder),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Outlined.CreateNewFolder, contentDescription = "新建远端文件夹", tint = colors.muted, modifier = Modifier.size(19.dp))
            }
        }

        Box {
            Box(
                modifier = Modifier
                    .size(spacing.minTouchTarget)
                    .clickable(role = Role.Button) { sortMenuExpanded = true },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.AutoMirrored.Outlined.Sort, contentDescription = "目录排序（文件夹优先）", tint = colors.muted, modifier = Modifier.size(19.dp))
            }
            DropdownMenu(
                expanded = sortMenuExpanded,
                onDismissRequest = { sortMenuExpanded = false },
                modifier = Modifier.background(colors.popupSurface),
            ) {
                RemoteFileSortField.entries.forEach { candidate ->
                    val active = candidate == sortField
                    val arrow = if (active) {
                        if (sortOrder == RemoteFileSortOrder.ASC) " ↑" else " ↓"
                    } else {
                        ""
                    }
                    DropdownMenuItem(
                        text = { Text("${candidate.label}$arrow (文件夹优先)") },
                        leadingIcon = if (active) {
                            { Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.accent, modifier = Modifier.size(16.dp)) }
                        } else {
                            null
                        },
                        onClick = {
                            sortMenuExpanded = false
                            val nextOrder = if (active) {
                                if (sortOrder == RemoteFileSortOrder.ASC) RemoteFileSortOrder.DESC else RemoteFileSortOrder.ASC
                            } else {
                                RemoteFileSortOrder.ASC
                            }
                            onSortChanged(candidate, nextOrder)
                        },
                    )
                }
            }
        }

        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(enabled = !loading, role = Role.Button, onClick = onRefresh),
            contentAlignment = Alignment.Center,
        ) {
            if (loading) {
                CircularProgressIndicator(strokeWidth = 2.dp, color = colors.accent, modifier = Modifier.size(16.dp))
            } else {
                Icon(Icons.Outlined.Refresh, contentDescription = "刷新目录", tint = colors.muted, modifier = Modifier.size(19.dp))
            }
        }
    }
}

/** 长按文件触发的多选批量下载操作条。 */
@Composable
private fun MultiSelectionToolbar(
    selectedCount: Int,
    totalSelectableCount: Int,
    onSelectAll: () -> Unit,
    onBatchDownload: () -> Unit,
    onClearSelection: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.selected)
            .border(width = spacing.hairline, color = colors.border)
            .padding(horizontal = spacing.sm, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Text(
            text = "已选 $selectedCount 项",
            style = typography.smMedium,
            color = colors.foreground,
            modifier = Modifier.padding(start = spacing.xs).weight(1f),
        )
        Row(
            modifier = Modifier
                .height(36.dp)
                .clip(shapes.ctrl)
                .clickable(role = Role.Button, onClick = onSelectAll)
                .padding(horizontal = spacing.sm),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            Icon(Icons.Outlined.SelectAll, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp))
            Text(
                text = if (selectedCount == totalSelectableCount && totalSelectableCount > 0) "取消全选" else "全选",
                style = typography.xs,
                color = colors.foreground,
            )
        }
        Row(
            modifier = Modifier
                .height(36.dp)
                .clip(shapes.ctrl)
                .background(colors.accent)
                .clickable(role = Role.Button, onClick = onBatchDownload)
                .padding(horizontal = spacing.md),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            Icon(Icons.Outlined.Download, contentDescription = null, tint = colors.primaryForeground, modifier = Modifier.size(15.dp))
            Text("批量下载", style = typography.xs, color = colors.primaryForeground)
        }
        Box(
            modifier = Modifier.size(36.dp).clip(shapes.ctrl).clickable(role = Role.Button, onClick = onClearSelection),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Outlined.Close, contentDescription = "退出多选", tint = colors.muted, modifier = Modifier.size(18.dp))
        }
    }
}
