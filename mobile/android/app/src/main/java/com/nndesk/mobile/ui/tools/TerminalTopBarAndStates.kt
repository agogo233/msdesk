// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.TerminalSessionTabUi
import com.nndesk.mobile.bridge.TerminalUiState
import com.nndesk.mobile.theme.NnDeskTheme

private val TERMINAL_TOP_BAR_HEIGHT = 48.dp

/**
 * 顶部紧凑多会话标签栏（高 `48.dp`）：支持最多 5 个命名会话秒切、长按重命名、新建 Shell 选择与剪贴板粘贴。
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TerminalSessionTopBar(
    uiState: TerminalUiState,
    onNavigateBack: () -> Unit,
    onSelectSession: (String) -> Unit,
    onRequestRename: (TerminalSessionTabUi) -> Unit,
    onRequestKill: (TerminalSessionTabUi) -> Unit,
    onCreateSession: (shell: String?) -> Unit,
    onPasteClipboard: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing
    val tabScroll = rememberScrollState()
    var shellMenuExpanded by remember { mutableStateOf(false) }
    val canOpenMore = uiState.sessions.size < uiState.maxSessions

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(TERMINAL_TOP_BAR_HEIGHT)
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(role = Role.Button, onClick = onNavigateBack),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                contentDescription = "返回",
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }

        Row(
            modifier = Modifier
                .weight(1f)
                .fillMaxHeight()
                .horizontalScroll(tabScroll)
                .padding(horizontal = spacing.xs),
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (uiState.sessions.isEmpty()) {
                Text(
                    text = "${uiState.peerName} · 远程终端",
                    style = typography.bodyMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = spacing.sm),
                )
            } else {
                uiState.sessions.forEach { tab ->
                    val isSelected = tab.sessionId == uiState.activeSessionId
                    Row(
                        modifier = Modifier
                            .height(36.dp)
                            .clip(shapes.ctrl)
                            .background(if (isSelected) colors.selected else colors.surfaceSubtle)
                            .border(
                                width = spacing.hairline,
                                color = if (isSelected) colors.accent else colors.border,
                                shape = shapes.ctrl,
                            )
                            .combinedClickable(
                                onClick = { onSelectSession(tab.sessionId) },
                                onLongClick = { onRequestRename(tab) },
                            )
                            .padding(start = spacing.sm, end = spacing.xs),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .clip(shapes.pill)
                                .background(if (tab.alive) colors.successDot else colors.osOffline),
                        )
                        Text(
                            text = tab.name,
                            style = if (isSelected) typography.smMedium else typography.sm,
                            color = if (isSelected) colors.foreground else colors.muted,
                            maxLines = 1,
                        )
                        if (isSelected) {
                            Box(
                                modifier = Modifier
                                    .size(24.dp)
                                    .clip(shapes.sm)
                                    .clickable(role = Role.Button) { onRequestRename(tab) },
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.Edit,
                                    contentDescription = "重命名会话",
                                    tint = colors.muted,
                                    modifier = Modifier.size(13.dp),
                                )
                            }
                        }
                        Box(
                            modifier = Modifier
                                .size(24.dp)
                                .clip(shapes.sm)
                                .clickable(role = Role.Button) { onRequestKill(tab) },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = "关闭终端会话",
                                tint = colors.muted,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                }
            }
        }

        Box {
            Box(
                modifier = Modifier
                    .size(spacing.minTouchTarget)
                    .clickable(enabled = canOpenMore, role = Role.Button) {
                        shellMenuExpanded = true
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Add,
                    contentDescription = "新建持久化终端会话 (${uiState.sessions.size}/${uiState.maxSessions})",
                    tint = if (canOpenMore) colors.foreground else colors.subtle,
                    modifier = Modifier.size(20.dp),
                )
            }
            DropdownMenu(
                expanded = shellMenuExpanded,
                onDismissRequest = { shellMenuExpanded = false },
                modifier = Modifier.background(colors.popupSurface),
            ) {
                DropdownMenuItem(
                    text = { Text("新建默认终端 (自动探测)") },
                    onClick = {
                        shellMenuExpanded = false
                        onCreateSession(null)
                    },
                )
                DropdownMenuItem(
                    text = { Text("PowerShell (pwsh)") },
                    onClick = {
                        shellMenuExpanded = false
                        onCreateSession("pwsh")
                    },
                )
                DropdownMenuItem(
                    text = { Text("Windows CMD") },
                    onClick = {
                        shellMenuExpanded = false
                        onCreateSession("cmd")
                    },
                )
                DropdownMenuItem(
                    text = { Text("POSIX Shell (bash / sh)") },
                    onClick = {
                        shellMenuExpanded = false
                        onCreateSession("sh")
                    },
                )
            }
        }

        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(role = Role.Button, onClick = onPasteClipboard),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.ContentPaste,
                contentDescription = "粘贴手机剪贴板",
                tint = colors.foreground,
                modifier = Modifier.size(19.dp),
            )
        }
    }
}

/**
 * 终端顶部非阻塞状态与断线恢复横幅：连接中、错误恢复回放或复制成功轻提示。
 */
@Composable
internal fun TerminalNoticeBanner(
    uiState: TerminalUiState,
    onRetryAttach: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing

    val error = uiState.errorMessage
    val status = uiState.statusMessage
    if (!uiState.connecting && error == null && status == null) return

    val isError = error != null
    val bg = when {
        isError -> colors.dangerSoft
        uiState.connecting -> colors.accentSoft
        else -> colors.surfaceSubtle
    }
    val fg = if (isError) colors.danger else colors.foreground

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(bg)
            .border(width = spacing.hairline, color = colors.border)
            .padding(horizontal = spacing.md, vertical = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        if (uiState.connecting) {
            CircularProgressIndicator(
                strokeWidth = 2.dp,
                color = colors.accent,
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = error ?: status ?: "正在连接远端持久化终端并同步历史缓冲…",
            style = typography.xs,
            color = fg,
            modifier = Modifier.weight(1f),
        )
        if (isError) {
            Row(
                modifier = Modifier
                    .clip(NnDeskTheme.shapes.pill)
                    .clickable(role = Role.Button, onClick = onRetryAttach)
                    .padding(horizontal = spacing.sm, vertical = spacing.xxs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Refresh,
                    contentDescription = null,
                    tint = colors.accent,
                    modifier = Modifier.size(14.dp),
                )
                Text("重连回放", style = typography.xs, color = colors.accent)
            }
        }
        if (!uiState.connecting) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "关闭提示",
                tint = colors.muted,
                modifier = Modifier
                    .size(16.dp)
                    .clickable(role = Role.Button, onClick = onDismiss),
            )
        }
    }
}

/** 无打开终端会话时的清爽空状态引导卡片。 */
@Composable
internal fun EmptyTerminalState(
    peerName: String,
    onCreateDefault: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(spacing.xxl),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Icon(
            imageVector = Icons.Outlined.Terminal,
            contentDescription = null,
            tint = colors.accent,
            modifier = Modifier.size(36.dp),
        )
        Spacer(modifier = Modifier.height(spacing.md))
        Text(
            text = "$peerName · 暂无活跃终端会话",
            style = typography.heading,
            color = colors.termFg,
        )
        Spacer(modifier = Modifier.height(spacing.xs))
        Text(
            text = "最多可同时保活 5 个命名终端会话，断网重连自动无缝回放后台输出",
            style = typography.xs,
            color = colors.muted,
        )
        Spacer(modifier = Modifier.height(spacing.lg))
        Button(
            onClick = onCreateDefault,
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.accent,
                contentColor = colors.primaryForeground,
            ),
            modifier = Modifier.height(spacing.minTouchTarget),
        ) {
            Text("新建持久化终端", style = typography.bodyMedium)
        }
    }
}
