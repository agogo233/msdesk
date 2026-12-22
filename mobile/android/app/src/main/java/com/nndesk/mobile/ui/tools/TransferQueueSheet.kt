// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.DeleteSweep
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material.icons.outlined.Verified
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.TransferDirectionUi
import com.nndesk.mobile.bridge.TransferItemUi
import com.nndesk.mobile.bridge.TransferPhaseUi
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 实时双向文件传输任务队列底部抽屉：
 * - 清晰展示上传/下载方向徽标、文件名、实时吞吐率 `MB/s`、平滑进度条与 `BLAKE3` 完整性校验绿色徽标；
 * - 进行中任务点击取消需行内二次确认防止误触中断；失败任务提供中文诊断与一键重试；支持一键清空已完成。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TransferQueueSheet(
    transfers: List<TransferItemUi>,
    onDismiss: () -> Unit,
    onCancelTransfer: (transferId: String) -> Unit,
    onRetryTransfer: (transferId: String) -> Unit,
    onClearCompleted: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val shapes = NnDeskTheme.shapes
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = shapes.bottomSheet,
        containerColor = colors.surface,
        scrimColor = colors.scrim,
    ) {
        TransferQueuePanelContent(
            transfers = transfers,
            onCancelTransfer = onCancelTransfer,
            onRetryTransfer = onRetryTransfer,
            onClearCompleted = onClearCompleted,
        )
    }
}

/** 传输任务列表正文内容组件，与外层模态容器解耦以便复用与预览。 */
@Composable
fun TransferQueuePanelContent(
    transfers: List<TransferItemUi>,
    onCancelTransfer: (transferId: String) -> Unit,
    onRetryTransfer: (transferId: String) -> Unit,
    onClearCompleted: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing

    var confirmingCancelId by remember { mutableStateOf<String?>(null) }
    val hasFinished = remember(transfers) {
        transfers.any {
            it.state == TransferPhaseUi.COMPLETED || it.state == TransferPhaseUi.CANCELLED
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 240.dp, max = 520.dp)
            .padding(bottom = spacing.lg),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = spacing.lg, vertical = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "传输队列 (${transfers.size})",
                style = typography.heading,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                onClick = onClearCompleted,
                enabled = hasFinished,
                modifier = Modifier.height(spacing.minTouchTarget),
            ) {
                Icon(Icons.Outlined.DeleteSweep, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(modifier = Modifier.width(spacing.xxs))
                Text(text = "清空已完成", style = typography.smMedium)
            }
        }

        HorizontalDivider(thickness = spacing.hairline, color = colors.border)

        if (transfers.isEmpty()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 48.dp, horizontal = spacing.xxl),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(Icons.Outlined.SwapVert, contentDescription = null, tint = colors.subtle, modifier = Modifier.size(32.dp))
                Spacer(modifier = Modifier.height(spacing.sm))
                Text("暂无文件传输任务", style = typography.bodyMedium, color = colors.foreground)
                Spacer(modifier = Modifier.height(spacing.xxs))
                Text(
                    text = "点击远端文件下载到手机，或点击「上传文件」批量发送",
                    style = typography.xs,
                    color = colors.muted,
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxWidth(),
                contentPadding = PaddingValues(vertical = spacing.xs),
            ) {
                items(items = transfers, key = { it.transferId }) { item ->
                    TransferTaskRow(
                        item = item,
                        isConfirmingCancel = confirmingCancelId == item.transferId,
                        onRequestCancelConfirm = { confirmingCancelId = item.transferId },
                        onDismissCancelConfirm = { confirmingCancelId = null },
                        onConfirmCancel = {
                            confirmingCancelId = null
                            onCancelTransfer(item.transferId)
                        },
                        onRetry = { onRetryTransfer(item.transferId) },
                    )
                    HorizontalDivider(
                        thickness = spacing.hairline,
                        color = colors.border,
                        modifier = Modifier.padding(horizontal = spacing.lg),
                    )
                }
            }
        }
    }
}

/** 单条传输任务卡片行：含方向徽标、平滑进度条、吞吐率/ETA、BLAKE3 校验绿标及二次确认取消。 */
@Composable
private fun TransferTaskRow(
    item: TransferItemUi,
    isConfirmingCancel: Boolean,
    onRequestCancelConfirm: () -> Unit,
    onDismissCancelConfirm: () -> Unit,
    onConfirmCancel: () -> Unit,
    onRetry: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val isUpload = item.direction == TransferDirectionUi.UPLOAD
    val isActive = item.state == TransferPhaseUi.QUEUED ||
        item.state == TransferPhaseUi.IN_PROGRESS ||
        item.state == TransferPhaseUi.PAUSED ||
        item.state == TransferPhaseUi.VERIFYING
    val isCompleted = item.state == TransferPhaseUi.COMPLETED
    val isFailedOrCancelled = item.state == TransferPhaseUi.FAILED ||
        item.state == TransferPhaseUi.CANCELLED

    val progress = computeSmoothProgress(
        transferredBytes = item.transferredBytes,
        totalBytes = item.totalBytes,
        isCompleted = isCompleted,
    )
    val blake3Label = formatBlake3BadgeText(
        blake3Hex = item.blake3Hex,
        verified = item.blake3Verified || isCompleted,
        isVerifying = item.state == TransferPhaseUi.VERIFYING,
    )

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = spacing.lg, vertical = spacing.md),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            Row(
                modifier = Modifier
                    .clip(shapes.sm)
                    .background(if (isUpload) colors.accentSoft else colors.surfaceSubtle)
                    .border(spacing.hairline, colors.border, shapes.sm)
                    .padding(horizontal = spacing.xs, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Icon(
                    imageVector = if (isUpload) Icons.Outlined.ArrowUpward else Icons.Outlined.ArrowDownward,
                    contentDescription = null,
                    tint = if (isUpload) colors.accent else colors.success,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    text = if (isUpload) "上传" else "下载",
                    style = typography.micro,
                    color = if (isUpload) colors.accent else colors.success,
                )
            }

            Text(
                text = ellipsizeFileNameMiddle(item.fileName, maxCodePoints = 26),
                style = typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                modifier = Modifier.weight(1f),
            )

            when {
                isActive && isConfirmingCancel -> {
                    Row(horizontalArrangement = Arrangement.spacedBy(spacing.xs)) {
                        Text(
                            text = "保留",
                            style = typography.xs,
                            color = colors.muted,
                            modifier = Modifier
                                .clip(shapes.sm)
                                .clickable(role = Role.Button, onClick = onDismissCancelConfirm)
                                .padding(horizontal = spacing.sm, vertical = spacing.xs),
                        )
                        Text(
                            text = "确认取消",
                            style = typography.xs,
                            color = colors.danger,
                            modifier = Modifier
                                .clip(shapes.sm)
                                .background(colors.dangerSoft)
                                .clickable(role = Role.Button, onClick = onConfirmCancel)
                                .padding(horizontal = spacing.sm, vertical = spacing.xs),
                        )
                    }
                }
                isActive && item.state != TransferPhaseUi.VERIFYING -> {
                    Text(
                        text = "取消",
                        style = typography.xs,
                        color = colors.muted,
                        modifier = Modifier
                            .clip(shapes.sm)
                            .clickable(role = Role.Button, onClick = onRequestCancelConfirm)
                            .padding(horizontal = spacing.sm, vertical = spacing.xs),
                    )
                }
                isFailedOrCancelled -> {
                    Row(
                        modifier = Modifier
                            .clip(shapes.sm)
                            .background(colors.accentSoft)
                            .clickable(role = Role.Button, onClick = onRetry)
                            .padding(horizontal = spacing.sm, vertical = spacing.xs),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                    ) {
                        Icon(Icons.Outlined.Refresh, contentDescription = null, tint = colors.accent, modifier = Modifier.size(14.dp))
                        Text(text = "重试", style = typography.xs, color = colors.accent)
                    }
                }
                blake3Label != null -> {
                    Row(
                        modifier = Modifier
                            .clip(shapes.pill)
                            .background(colors.surfaceSubtle)
                            .border(spacing.hairline, colors.border, shapes.pill)
                            .padding(horizontal = spacing.sm, vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(3.dp),
                    ) {
                        if (isCompleted) {
                            Icon(Icons.Outlined.Verified, contentDescription = null, tint = colors.success, modifier = Modifier.size(13.dp))
                        }
                        Text(
                            text = blake3Label,
                            style = typography.monoXs,
                            color = if (isCompleted) colors.success else colors.accent,
                        )
                    }
                }
            }
        }

        LinearProgressIndicator(
            progress = { progress },
            color = when (item.state) {
                TransferPhaseUi.COMPLETED -> colors.success
                TransferPhaseUi.FAILED -> colors.danger
                TransferPhaseUi.CANCELLED -> colors.subtle
                else -> colors.accent
            },
            trackColor = colors.hover,
            modifier = Modifier
                .fillMaxWidth()
                .height(5.dp)
                .clip(shapes.pill),
        )

        when (item.state) {
            TransferPhaseUi.FAILED -> {
                val diag = classifyTransferError(item.errorMessage)
                Text(text = "${diag.summary} · ${diag.suggestion}", style = typography.xs, color = colors.danger)
            }
            TransferPhaseUi.CANCELLED -> {
                Text(
                    text = "已手动取消传输 (${formatFileSize(item.transferredBytes)} / ${formatFileSize(item.totalBytes)})",
                    style = typography.monoXs,
                    color = colors.muted,
                )
            }
            TransferPhaseUi.COMPLETED -> {
                Text(text = "${formatFileSize(item.totalBytes)} · 端到端完整校验完成", style = typography.monoXs, color = colors.muted)
            }
            TransferPhaseUi.VERIFYING -> {
                Text(text = "${formatFileSize(item.totalBytes)} · 正在核对接收端 BLAKE3 摘要…", style = typography.monoXs, color = colors.accent)
            }
            else -> {
                val remaining = (item.totalBytes - item.transferredBytes).coerceAtLeast(0L)
                val eta = formatTransferEta(remaining, item.bytesPerSec)
                val speed = formatTransferSpeed(item.bytesPerSec)
                val statusLine = buildString {
                    append("${formatFileSize(item.transferredBytes)} / ${formatFileSize(item.totalBytes)} · $speed")
                    if (eta != null) append(" · $eta")
                }
                Text(text = statusLine, style = typography.monoXs, color = colors.muted)
            }
        }
    }
}
