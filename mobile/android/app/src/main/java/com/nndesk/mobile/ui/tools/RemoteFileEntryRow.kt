// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.InsertDriveFile
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.AudioFile
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.SelectAll
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material.icons.outlined.VideoFile
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.RemoteEntryKind
import com.nndesk.mobile.bridge.RemoteFsEntryUi
import com.nndesk.mobile.theme.NnDeskColorScheme
import com.nndesk.mobile.theme.NnDeskTheme

private val FILE_ROW_MIN_HEIGHT = 56.dp

/**
 * 单条远端目录项行：最小高 `56.dp`，文件名中间省略保留后缀，文件点击提供「另存为到手机 / 下载并分享 / 多选」。
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun RemoteEntryRow(
    entry: RemoteFsEntryUi,
    isSelected: Boolean,
    multiSelectActive: Boolean,
    onOpenFolder: () -> Unit,
    onToggleSelect: () -> Unit,
    onSaveToDevice: () -> Unit,
    onQuickDownloadShare: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing
    val haptic = LocalHapticFeedback.current
    var actionMenuExpanded by remember { mutableStateOf(false) }

    val isFile = entry.kind == RemoteEntryKind.FILE
    val category = remember(entry.name, entry.kind) {
        classifyFileVisualCategory(
            fileName = entry.name,
            isDrive = entry.kind == RemoteEntryKind.DRIVE,
            isDirectory = entry.kind == RemoteEntryKind.DIRECTORY,
        )
    }
    val (iconVec, iconTint) = resolveCategoryIconAndTint(category, colors)
    val displayTitle = remember(entry.name) { ellipsizeFileNameMiddle(entry.name, maxCodePoints = 30) }
    val subtitle = remember(entry.kind, entry.sizeBytes, entry.modifiedUnixSecs) {
        when (entry.kind) {
            RemoteEntryKind.DRIVE -> "磁盘分区 / 根目录"
            RemoteEntryKind.DIRECTORY -> {
                val time = formatModifiedTime(entry.modifiedUnixSecs)
                if (time == "--") "文件夹" else "文件夹 · $time"
            }
            RemoteEntryKind.FILE -> {
                val size = formatFileSize(entry.sizeBytes)
                val time = formatModifiedTime(entry.modifiedUnixSecs)
                if (time == "--") size else "$size · $time"
            }
        }
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = FILE_ROW_MIN_HEIGHT)
            .background(if (isSelected) colors.selected else colors.surface)
            .combinedClickable(
                onClick = {
                    if (!isFile) {
                        onOpenFolder()
                    } else if (multiSelectActive) {
                        onToggleSelect()
                    } else {
                        actionMenuExpanded = true
                    }
                },
                onLongClick = {
                    if (isFile) {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        onToggleSelect()
                    }
                },
            )
            .padding(start = spacing.md, end = spacing.xs, top = spacing.xs, bottom = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(36.dp)
                .clip(shapes.ctrl)
                .background(colors.surfaceSubtle),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = iconVec,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(20.dp),
            )
        }

        Spacer(modifier = Modifier.width(spacing.md))

        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = displayTitle,
                style = typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = subtitle,
                style = typography.monoXs,
                color = colors.muted,
                maxLines = 1,
            )
        }

        Box {
            if (!isFile) {
                Box(
                    modifier = Modifier.size(spacing.minTouchTarget),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                        contentDescription = "进入目录",
                        tint = colors.subtle,
                        modifier = Modifier.size(20.dp),
                    )
                }
            } else if (multiSelectActive) {
                Box(
                    modifier = Modifier.size(spacing.minTouchTarget),
                    contentAlignment = Alignment.Center,
                ) {
                    Checkbox(
                        checked = isSelected,
                        onCheckedChange = { onToggleSelect() },
                    )
                }
            } else {
                Box(
                    modifier = Modifier
                        .size(spacing.minTouchTarget)
                        .clickable(role = Role.Button) { actionMenuExpanded = true },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Download,
                        contentDescription = "下载 ${entry.name}",
                        tint = colors.accent,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }

            DropdownMenu(
                expanded = actionMenuExpanded,
                onDismissRequest = { actionMenuExpanded = false },
                modifier = Modifier.background(colors.popupSurface),
            ) {
                DropdownMenuItem(
                    text = { Text("另存为到手机目录…") },
                    leadingIcon = {
                        Icon(Icons.Outlined.Download, contentDescription = null, tint = colors.accent, modifier = Modifier.size(18.dp))
                    },
                    onClick = {
                        actionMenuExpanded = false
                        onSaveToDevice()
                    },
                )
                DropdownMenuItem(
                    text = { Text("快速下载并分享 / 打开") },
                    leadingIcon = {
                        Icon(Icons.Outlined.Share, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp))
                    },
                    onClick = {
                        actionMenuExpanded = false
                        onQuickDownloadShare()
                    },
                )
                DropdownMenuItem(
                    text = { Text("勾选多选批量下载") },
                    leadingIcon = {
                        Icon(Icons.Outlined.SelectAll, contentDescription = null, tint = colors.muted, modifier = Modifier.size(18.dp))
                    },
                    onClick = {
                        actionMenuExpanded = false
                        onToggleSelect()
                    },
                )
            }
        }
    }
}

/** 目录读取异常状态（权限拒绝、断线等），提供原位返回上级与重试入口。 */
@Composable
internal fun DirectoryErrorState(
    rawError: String,
    canGoUp: Boolean,
    onNavigateUp: () -> Unit,
    onRetry: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing
    val diag = remember(rawError) { classifyTransferError(rawError) }

    Column(
        modifier = Modifier.fillMaxSize().padding(spacing.xxl),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Text(text = diag.summary, style = typography.heading, color = colors.danger)
        Spacer(modifier = Modifier.height(spacing.xs))
        Text(text = diag.suggestion, style = typography.xs, color = colors.muted)
        Spacer(modifier = Modifier.height(spacing.lg))
        Row(horizontalArrangement = Arrangement.spacedBy(spacing.sm)) {
            if (canGoUp) {
                OutlinedButton(
                    onClick = onNavigateUp,
                    modifier = Modifier.height(spacing.minTouchTarget),
                ) {
                    Text("返回上级")
                }
            }
            OutlinedButton(
                onClick = onRetry,
                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.accent),
                modifier = Modifier.height(spacing.minTouchTarget),
            ) {
                Text("重试读取")
            }
        }
    }
}

/** 空目录友好引导视图。 */
@Composable
internal fun EmptyDirectoryState(
    isRoot: Boolean,
    onRefresh: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing

    Column(
        modifier = Modifier.fillMaxSize().padding(spacing.xxl),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Icon(
            imageVector = Icons.Outlined.FolderOpen,
            contentDescription = null,
            tint = colors.subtle,
            modifier = Modifier.size(36.dp),
        )
        Spacer(modifier = Modifier.height(spacing.sm))
        Text(
            text = if (isRoot) "未获取到远端磁盘列表" else "此文件夹为空",
            style = typography.bodyMedium,
            color = colors.foreground,
        )
        Spacer(modifier = Modifier.height(spacing.xxs))
        Text(
            text = if (isRoot) "请确认远端电脑在线后点击刷新" else "可点击底部「上传文件」从手机相册或文档批量传入",
            style = typography.xs,
            color = colors.muted,
        )
        if (isRoot) {
            Spacer(modifier = Modifier.height(spacing.md))
            OutlinedButton(onClick = onRefresh, modifier = Modifier.height(spacing.minTouchTarget)) {
                Text("重新加载")
            }
        }
    }
}

/** 根据文件视觉分类映射线性图标与主题语义强调色。 */
private fun resolveCategoryIconAndTint(
    category: RemoteFileVisualCategory,
    colors: NnDeskColorScheme,
): Pair<ImageVector, Color> = when (category) {
    RemoteFileVisualCategory.DRIVE -> Icons.Outlined.Storage to colors.accent
    RemoteFileVisualCategory.DIRECTORY -> Icons.Outlined.Folder to colors.warning
    RemoteFileVisualCategory.IMAGE -> Icons.Outlined.Image to colors.success
    RemoteFileVisualCategory.VIDEO -> Icons.Outlined.VideoFile to colors.accent
    RemoteFileVisualCategory.AUDIO -> Icons.Outlined.AudioFile to colors.osLinux
    RemoteFileVisualCategory.ARCHIVE -> Icons.Outlined.Archive to colors.warning
    RemoteFileVisualCategory.CODE -> Icons.Outlined.Code to colors.accent
    RemoteFileVisualCategory.DOCUMENT -> Icons.Outlined.Description to colors.foreground
    RemoteFileVisualCategory.BINARY -> Icons.AutoMirrored.Outlined.InsertDriveFile to colors.muted
}
