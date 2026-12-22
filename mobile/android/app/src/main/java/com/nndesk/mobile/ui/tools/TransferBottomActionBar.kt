// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CloudUpload
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.TransferItemUi
import com.nndesk.mobile.bridge.TransferPhaseUi
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 文件浏览器常驻底部双动作栏（高 `64.dp`）：
 * - 左侧展示实时传输队列汇总胶囊（进行中数量、汇总吞吐率 `MB/s`、失败计数，点击拉起 [TransferQueueSheet]）；
 * - 右侧放置唯一实心苹果蓝主操作按钮「上传文件」（拉起系统 `OpenMultipleDocuments` 多选上传）。
 */
@Composable
fun FileTransferBottomActionBar(
    transfers: List<TransferItemUi>,
    canUploadToCurrentPath: Boolean,
    onOpenQueueSheet: () -> Unit,
    onUploadClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val activeItems = remember(transfers) {
        transfers.filter {
            it.state == TransferPhaseUi.QUEUED ||
                it.state == TransferPhaseUi.IN_PROGRESS ||
                it.state == TransferPhaseUi.VERIFYING
        }
    }
    val failedCount = remember(transfers) {
        transfers.count { it.state == TransferPhaseUi.FAILED }
    }
    val totalSpeedBps = remember(activeItems) {
        activeItems.sumOf { it.bytesPerSec.coerceAtLeast(0L) }
    }

    val summaryTitle = when {
        activeItems.isNotEmpty() ->
            "${activeItems.size} 项传输中 · ${formatTransferSpeed(totalSpeedBps)}"
        failedCount > 0 ->
            "$failedCount 项失败 · 共 ${transfers.size} 项"
        else -> "传输队列 (${transfers.size})"
    }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(spacing.bottomBarHeight)
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border)
            .padding(horizontal = spacing.md),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .height(spacing.minTouchTarget)
                .clip(shapes.ctrl)
                .background(colors.surface)
                .border(
                    width = spacing.hairline,
                    color = if (failedCount > 0) colors.danger else colors.borderStrong,
                    shape = shapes.ctrl,
                )
                .clickable(role = Role.Button, onClick = onOpenQueueSheet)
                .padding(horizontal = spacing.md),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            Icon(
                imageVector = Icons.Outlined.SwapVert,
                contentDescription = null,
                tint = when {
                    failedCount > 0 -> colors.danger
                    activeItems.isNotEmpty() -> colors.accent
                    else -> colors.muted
                },
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = summaryTitle,
                style = typography.monoXs,
                color = if (failedCount > 0) colors.danger else colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = Icons.Outlined.KeyboardArrowUp,
                contentDescription = "展开传输任务队列",
                tint = colors.muted,
                modifier = Modifier.size(18.dp),
            )
        }

        Button(
            onClick = onUploadClick,
            enabled = canUploadToCurrentPath,
            shape = shapes.ctrl,
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.accent,
                contentColor = colors.primaryForeground,
                disabledContainerColor = colors.hover,
                disabledContentColor = colors.subtle,
            ),
            modifier = Modifier.height(spacing.minTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.CloudUpload,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(spacing.xs))
            Text(text = "上传文件", style = typography.bodyMedium)
        }
    }
}
