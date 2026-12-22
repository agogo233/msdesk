// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Hub
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.PauseCircleOutline
import androidx.compose.material.icons.outlined.PlayCircleOutline
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.PortForwardTunnelUi
import com.nndesk.mobile.bridge.PortTunnelStateUi
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 活跃端口映射隧道卡片：展示 `127.0.0.1:<localPort> → <remote>` 状态胶囊、一键复制、Web 浏览器预览与一键断开移除。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PortForwardTunnelCard(
    tunnel: PortForwardTunnelUi,
    onCopyAddress: () -> Unit,
    onOpenInBrowser: () -> Unit,
    onToggleEnabled: () -> Unit,
    onRemove: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val dotColor = when (tunnel.state) {
        PortTunnelStateUi.LISTENING -> colors.successDot
        PortTunnelStateUi.STARTING -> colors.accent
        PortTunnelStateUi.STOPPED -> colors.osOffline
        PortTunnelStateUi.ERROR -> colors.danger
    }
    val pillBg = when (tunnel.state) {
        PortTunnelStateUi.LISTENING -> colors.accentSoft
        PortTunnelStateUi.STARTING -> colors.accentSoft
        PortTunnelStateUi.STOPPED -> colors.surfaceSubtle
        PortTunnelStateUi.ERROR -> colors.dangerSoft
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shapes.card)
            .background(colors.surface)
            .border(spacing.hairline, colors.border, shapes.card)
            .padding(spacing.md),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            Text(
                text = tunnel.name,
                style = typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Row(
                modifier = Modifier
                    .clip(shapes.pill)
                    .background(pillBg)
                    .border(spacing.hairline, colors.borderStrong, shapes.pill)
                    .padding(horizontal = spacing.sm, vertical = 3.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(shapes.pill)
                        .background(dotColor),
                )
                Text(
                    text = formatTunnelStateLabel(tunnel.state),
                    style = typography.micro,
                    color = colors.foreground,
                    maxLines = 1,
                )
            }
        }

        // 核心状态链路胶囊：127.0.0.1:<localPort> → <remote>
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shapes.ctrl)
                .background(colors.surfaceSubtle)
                .border(spacing.hairline, colors.border, shapes.ctrl)
                .padding(horizontal = spacing.sm, vertical = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "${tunnel.localEndpointText} → ${tunnel.remoteEndpointText}",
                style = typography.monoSm,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }

        Text(
            text = formatTunnelTelemetrySummary(tunnel),
            style = typography.micro,
            color = colors.muted,
            maxLines = 1,
        )

        if (!tunnel.lastError.isNullOrBlank()) {
            Text(
                text = tunnel.lastError,
                style = typography.xs,
                color = colors.danger,
            )
        }

        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            verticalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            TunnelActionChip(
                icon = Icons.Outlined.ContentCopy,
                label = "复制地址",
                accented = false,
                danger = false,
                onClick = onCopyAddress,
            )

            if (tunnel.supportsBrowserPreview && tunnel.enabled) {
                TunnelActionChip(
                    icon = Icons.Outlined.OpenInBrowser,
                    label = "浏览器预览",
                    accented = true,
                    danger = false,
                    onClick = onOpenInBrowser,
                )
            }

            TunnelActionChip(
                icon = if (tunnel.enabled) Icons.Outlined.PauseCircleOutline else Icons.Outlined.PlayCircleOutline,
                label = if (tunnel.enabled) "暂停" else "恢复",
                accented = false,
                danger = false,
                onClick = onToggleEnabled,
            )

            TunnelActionChip(
                icon = Icons.Outlined.LinkOff,
                label = "断开移除",
                accented = false,
                danger = true,
                onClick = onRemove,
            )
        }
    }
}

@Composable
private fun TunnelActionChip(
    icon: ImageVector,
    label: String,
    accented: Boolean,
    danger: Boolean,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val bg = when {
        danger -> colors.dangerSoft
        accented -> colors.accentSoft
        else -> colors.surfaceSubtle
    }
    val border = when {
        danger -> colors.danger.copy(alpha = 0.35f)
        accented -> colors.accent
        else -> colors.borderStrong
    }
    val fg = when {
        danger -> colors.danger
        accented -> colors.accent
        else -> colors.foreground
    }

    Row(
        modifier = Modifier
            .height(34.dp)
            .clip(shapes.pill)
            .background(bg)
            .border(spacing.hairline, border, shapes.pill)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = spacing.md),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(imageVector = icon, contentDescription = null, tint = fg, modifier = Modifier.size(15.dp))
        Text(text = label, style = typography.xs, color = fg, maxLines = 1)
    }
}

/** 暂无活跃隧道时的清爽空状态引导卡片。 */
@Composable
internal fun EmptyPortForwardState(modifier: Modifier = Modifier) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shapes.card)
            .background(colors.surface)
            .border(spacing.hairline, colors.border, shapes.card)
            .padding(spacing.xl),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Icon(
            imageVector = Icons.Outlined.Hub,
            contentDescription = null,
            tint = colors.accent,
            modifier = Modifier.size(30.dp),
        )
        Text(
            text = "暂未开启活跃端口映射",
            style = typography.smMedium,
            color = colors.foreground,
        )
        Text(
            text = "点选上方 Web / SSH / 数据库模板，即可将电脑本地端口安全映射至本手机 127.0.0.1 直接访问",
            style = typography.xs,
            color = colors.muted,
        )
    }
}
