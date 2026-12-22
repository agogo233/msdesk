// @author kongweiguang
package com.nndesk.mobile.ui.session

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.LockOpen
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.SessionInteractionMode
import com.nndesk.mobile.bridge.SessionLifecyclePhase
import com.nndesk.mobile.bridge.SessionTelemetryUi
import com.nndesk.mobile.bridge.TransportPathUi
import com.nndesk.mobile.theme.NnDeskTheme
import kotlin.math.roundToInt

/**
 * 顶缘非阻塞状态微胶囊叠加层（`SessionTopStatusOverlay`）：
 * 1. 可选展示紧凑性能监控微胶囊（`LAN P2P · 4ms · 60fps`）；
 * 2. 观看模式（`VIEW_ONLY`）顶部防误触安全锁提示与一键解锁入口；
 * 3. 网络波动重连中或系统回执横幅；
 * 4. 当 `ControlCenterSheet` 或外部抽屉打开（[overlayOpen] 为 `true`）时自动隐藏，彻底消除抽屉背景透底重影。
 */
@Composable
fun SessionTopStatusOverlay(
    showTelemetryPill: Boolean,
    interactionMode: SessionInteractionMode,
    phase: SessionLifecyclePhase,
    reconnectAttempt: Int,
    telemetry: SessionTelemetryUi,
    bannerMessage: String?,
    onUnlockViewOnly: () -> Unit,
    onRetryReconnect: () -> Unit,
    onExitSession: () -> Unit,
    onDismissBanner: () -> Unit,
    modifier: Modifier = Modifier,
    grantedFullControl: Boolean = true,
    overlayOpen: Boolean = false,
    inputElevationRequired: Boolean = false,
    inputElevationPending: Boolean = false,
    onRequestInputElevation: () -> Unit = {},
    onDismissInputElevation: () -> Unit = {},
) {
    if (overlayOpen) return

    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    val cutout = WindowInsets.displayCutout.asPaddingValues()

    Box(
        modifier = modifier
            .fillMaxSize()
            .padding(cutout)
            .padding(horizontal = metrics.md, vertical = metrics.sm),
    ) {
        if (showTelemetryPill && phase == SessionLifecyclePhase.STREAMING) {
            val statusDot = when {
                telemetry.rttMs >= 180 -> colors.danger
                telemetry.path == TransportPathUi.RELAY || telemetry.rttMs >= 90 -> colors.warning
                else -> colors.hudAccent
            }
            Row(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .clip(shapes.pill)
                    .background(colors.hudSurface)
                    .border(metrics.hairline, colors.hudBorder, shapes.pill)
                    .padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(6.dp)
                        .clip(shapes.pill)
                        .background(statusDot),
                )
                val fpsInt = telemetry.fps.roundToInt().coerceAtLeast(0)
                Text(
                    text = "${telemetry.pathBadgeText()} · ${telemetry.rttMs}ms · ${fpsInt}fps",
                    style = typography.monoXs,
                    color = colors.hudForeground,
                )
            }
        }

        Column(
            modifier = Modifier
                .align(Alignment.TopCenter)
                .fillMaxWidth(),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(metrics.xs),
        ) {
            if (interactionMode == SessionInteractionMode.VIEW_ONLY &&
                phase == SessionLifecyclePhase.STREAMING
            ) {
                // 外层透明容器保证「解锁操控」>= 48dp 热区并拦截底板边缘误触，内层视觉胶囊维持 36dp 紧凑高度
                Box(
                    modifier = Modifier.clickable(remember { MutableInteractionSource() }, null, onClick = {}),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .matchParentSize()
                            .padding(vertical = 6.dp)
                            .clip(shapes.pill)
                            .background(colors.hudSurface)
                            .border(metrics.hairline, colors.hudBorder, shapes.pill),
                    )
                    Row(
                        modifier = Modifier
                            .heightIn(min = metrics.minTouchTarget)
                            .padding(start = 12.dp, end = if (grantedFullControl) 4.dp else 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Lock,
                            contentDescription = null,
                            tint = colors.warning,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = if (grantedFullControl) "观看模式 · 防误触已锁" else "只读观看授权 · 仅限浏览",
                            style = typography.xs,
                            color = colors.hudForeground,
                        )
                        if (grantedFullControl) {
                            Box(
                                modifier = Modifier
                                    .defaultMinSize(minWidth = metrics.minTouchTarget, minHeight = metrics.minTouchTarget)
                                    .clickable(role = Role.Button, onClick = onUnlockViewOnly),
                                contentAlignment = Alignment.Center,
                            ) {
                                Row(
                                    modifier = Modifier
                                        .heightIn(min = 28.dp)
                                        .clip(shapes.pill)
                                        .background(colors.accentSoft)
                                        .padding(horizontal = 10.dp, vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.LockOpen,
                                        contentDescription = null,
                                        tint = colors.accent,
                                        modifier = Modifier.size(13.dp),
                                    )
                                    Text(
                                        text = "解锁操控",
                                        style = typography.micro,
                                        color = colors.hudForeground,
                                    )
                                }
                            }
                        }
                    }
                }
            }

            if (phase == SessionLifecyclePhase.RECONNECTING) {
                Box(
                    modifier = Modifier.clickable(remember { MutableInteractionSource() }, null, onClick = {}),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .matchParentSize()
                            .padding(vertical = 6.dp)
                            .clip(shapes.pill)
                            .background(colors.hudSurface)
                            .border(metrics.hairline, colors.warning, shapes.pill),
                    )
                    Row(
                        modifier = Modifier
                            .heightIn(min = metrics.minTouchTarget)
                            .padding(start = 14.dp, end = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        val attemptLabel = if (reconnectAttempt > 0) "（第 $reconnectAttempt 次）" else ""
                        Text(
                            text = "网络波动，正在自动重连$attemptLabel…",
                            style = typography.xs,
                            color = colors.hudForeground,
                            modifier = Modifier.padding(end = 4.dp),
                        )
                        Box(
                            modifier = Modifier
                                .defaultMinSize(minWidth = metrics.minTouchTarget, minHeight = metrics.minTouchTarget)
                                .clip(shapes.sm)
                                .clickable(role = Role.Button, onClick = onRetryReconnect)
                                .padding(horizontal = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(text = "立即重试", style = typography.smMedium, color = colors.accent)
                        }
                        Box(
                            modifier = Modifier
                                .defaultMinSize(minWidth = metrics.minTouchTarget, minHeight = metrics.minTouchTarget)
                                .clip(shapes.sm)
                                .clickable(role = Role.Button, onClick = onExitSession)
                                .padding(horizontal = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(text = "退出", style = typography.smMedium, color = colors.danger)
                        }
                    }
                }
            }

            if (inputElevationRequired && grantedFullControl && phase == SessionLifecyclePhase.STREAMING &&
                interactionMode != SessionInteractionMode.VIEW_ONLY
            ) {
                InputElevationBanner(
                    pending = inputElevationPending,
                    onRequest = onRequestInputElevation,
                    onDismiss = onDismissInputElevation,
                )
            }
        }
    }
}

/**
 * Windows UIPI / 高权限窗口受限横幅（对齐 iOS `RemoteSessionView` 顶缘可操作提示条）。
 *
 * 设计原因：被控端前台是管理员/UAC 窗口时普通用户态注入会被 UIPI 静默丢弃，用户只会感觉「点不动」，
 * 因此用顶缘非阻塞横幅解释原因并提供一键 `[启用高权限控制]`；等待服务接管期间按钮原位变为
 * 「等待远端确认…」并禁用，防止重复请求（30s 超时由会话控制器复位）。按钮与关闭项热区均 >= 48dp。
 */
@Composable
private fun InputElevationBanner(
    pending: Boolean,
    onRequest: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    Row(
        modifier = Modifier
            .clip(shapes.pill)
            .background(colors.hudSurface)
            .border(metrics.hairline, colors.warning, shapes.pill)
            .padding(start = 14.dp, end = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Shield,
            contentDescription = null,
            tint = colors.warning,
            modifier = Modifier.size(15.dp),
        )
        Text(
            text = "远端为管理员窗口，普通权限无法操控",
            style = typography.xs,
            color = colors.hudForeground,
        )
        Box(
            modifier = Modifier
                .heightIn(min = metrics.minTouchTarget)
                .clip(shapes.sm)
                .clickable(enabled = !pending, role = Role.Button, onClick = onRequest)
                .padding(horizontal = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = if (pending) "等待远端确认…" else "启用高权限控制",
                style = typography.smMedium,
                color = if (pending) colors.subtle else colors.accent,
            )
        }
        Box(
            modifier = Modifier
                .size(metrics.minTouchTarget)
                .clip(shapes.pill)
                .clickable(role = Role.Button, onClick = onDismiss),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "关闭高权限提示",
                tint = colors.muted,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}
