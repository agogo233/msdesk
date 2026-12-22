// @author kongweiguang
package com.nndesk.mobile.ui.session

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DragIndicator
import androidx.compose.material.icons.outlined.UnfoldMore
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.RemoteMouseButton
import com.nndesk.mobile.bridge.RemoteSessionController
import com.nndesk.mobile.bridge.SessionLifecyclePhase
import com.nndesk.mobile.theme.NnDeskTheme
import kotlin.math.roundToInt

/**
 * 可选 **虚拟鼠标左右键 / 拖拽锁 / 滚轮快捷悬浮小胶囊**（`VirtualMouseFloatingPad`）：
 * - 专为单手框选文本、跨屏拖移窗口、高频右键菜单与单拇指平滑滚轮设计；
 * - 支持按住左侧握把自由拖拽定位，自动避让挖孔区与底部虚拟键盘可视高度；
 * - 内置零卡键释放守卫：隐藏胶囊、切换模式或退出会话时若「拖拽锁」处于按下态，立即自动补发左键释放。
 */
@Composable
fun VirtualMouseFloatingPad(
    visible: Boolean,
    canSendRemoteInput: Boolean,
    containerWidthPx: Float,
    containerHeightPx: Float,
    activeDisplayId: Int,
    cursorU: Float,
    cursorV: Float,
    controller: RemoteSessionController,
    onRemoteClickCompleted: () -> Unit,
    onRequestHide: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var leftDragLocked by remember { mutableStateOf(false) }
    val latestController = rememberUpdatedState(controller)
    val latestDisplayId = rememberUpdatedState(activeDisplayId)
    val latestCursorU = rememberUpdatedState(cursorU)
    val latestCursorV = rememberUpdatedState(cursorV)
    val latestOnCompleted = rememberUpdatedState(onRemoteClickCompleted)

    fun releaseDragLockIfNeeded() {
        if (leftDragLocked) {
            leftDragLocked = false
            latestController.value.sendMouseButtonUnit(
                button = RemoteMouseButton.LEFT,
                pressed = false,
                displayId = latestDisplayId.value,
                xUnit = latestCursorU.value,
                yUnit = latestCursorV.value,
            )
            latestOnCompleted.value()
        }
    }

    // 胶囊隐藏或无权限发包时立即释放左键拖拽锁，严防远端左键卡死
    DisposableEffect(visible, canSendRemoteInput) {
        if (!visible || !canSendRemoteInput) {
            releaseDragLockIfNeeded()
        }
        onDispose {
            releaseDragLockIfNeeded()
        }
    }

    if (!visible || !canSendRemoteInput || containerWidthPx <= 0f || containerHeightPx <= 0f) {
        return
    }

    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    val density = LocalDensity.current
    val layoutDirection = LocalLayoutDirection.current
    val haptics = LocalHapticFeedback.current
    val cutout = WindowInsets.displayCutout.asPaddingValues()

    val safeLeftPx = with(density) { (cutout.calculateLeftPadding(layoutDirection) + 10.dp).toPx() }
    val safeRightPx = with(density) { (cutout.calculateRightPadding(layoutDirection) + 10.dp).toPx() }
    val safeTopPx = with(density) { (cutout.calculateTopPadding() + 10.dp).toPx() }
    val safeBottomPx = with(density) { (cutout.calculateBottomPadding() + 10.dp).toPx() }

    var padWidthPx by remember { mutableFloatStateOf(with(density) { 276.dp.toPx() }) }
    var padHeightPx by remember { mutableFloatStateOf(with(density) { 48.dp.toPx() }) }
    var posXFraction by remember { mutableFloatStateOf(0.03f) }
    var posYFraction by remember { mutableFloatStateOf(0.84f) }

    val minX = safeLeftPx
    val maxX = (containerWidthPx - safeRightPx - padWidthPx).coerceAtLeast(minX)
    val minY = safeTopPx
    val maxY = (containerHeightPx - safeBottomPx - padHeightPx).coerceAtLeast(minY)

    val currentX = (minX + (maxX - minX) * posXFraction.coerceIn(0f, 1f)).coerceIn(minX, maxX)
    val currentY = (minY + (maxY - minY) * posYFraction.coerceIn(0f, 1f)).coerceIn(minY, maxY)
    val latestMinX = rememberUpdatedState(minX); val latestMaxX = rememberUpdatedState(maxX)
    val latestMinY = rememberUpdatedState(minY); val latestMaxY = rememberUpdatedState(maxY)
    val latestCurrentX = rememberUpdatedState(currentX); val latestCurrentY = rememberUpdatedState(currentY)
    val latestDensity = rememberUpdatedState(density.density)

    val wheelAccumulator = remember { WheelScrollAccumulator(dpPerWheelNotch = 26f) }

    // 外层 48dp 透明容器提供完整 48dp 触控热区并拦截边缘误触，内层保留 40dp 紧凑视觉胶囊
    Box(
        modifier = modifier
            .offset { IntOffset(currentX.roundToInt(), currentY.roundToInt()) }
            .onSizeChanged { sz ->
                if (sz.width > 0 && sz.height > 0) {
                    padWidthPx = sz.width.toFloat()
                    padHeightPx = sz.height.toFloat()
                }
            }
            .height(metrics.minTouchTarget)
            .clickable(remember { MutableInteractionSource() }, null, onClick = {}),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .padding(vertical = 4.dp)
                .clip(shapes.pill)
                .background(colors.hudSurface)
                .border(metrics.hairline, colors.controlBallBorder, shapes.pill),
        )
        Row(
            modifier = Modifier.height(metrics.minTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            // 1. 自由拖拽手柄（48dp × 48dp 透明热区，pointerInput(Unit) 读取最新坐标防二次起拖瞬移）
            Box(
                modifier = Modifier
                    .size(metrics.minTouchTarget)
                    .clip(shapes.pill)
                    .pointerInput(Unit) {
                        var dragX = 0f
                        var dragY = 0f
                        detectDragGestures(
                            onDragStart = {
                                dragX = latestCurrentX.value
                                dragY = latestCurrentY.value
                            },
                            onDrag = { change, amount ->
                                change.consume()
                                val lx = latestMinX.value; val rx = latestMaxX.value
                                val ty = latestMinY.value; val by = latestMaxY.value
                                dragX = (dragX + amount.x).coerceIn(lx, rx)
                                dragY = (dragY + amount.y).coerceIn(ty, by)
                                posXFraction = ((dragX - lx) / (rx - lx).coerceAtLeast(1f)).coerceIn(0f, 1f)
                                posYFraction = ((dragY - ty) / (by - ty).coerceAtLeast(1f)).coerceIn(0f, 1f)
                            },
                        )
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.DragIndicator,
                    contentDescription = "拖动虚拟鼠标胶囊",
                    tint = colors.hudForeground.copy(alpha = 0.65f),
                    modifier = Modifier.size(16.dp),
                )
            }

            // 2. 左键单击
            MouseCapsuleActionButton(
                label = "左键",
                highlighted = false,
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    if (leftDragLocked) {
                        releaseDragLockIfNeeded()
                    } else {
                        val u = latestCursorU.value; val v = latestCursorV.value
                        controller.sendMouseButtonUnit(RemoteMouseButton.LEFT, true, activeDisplayId, u, v)
                        controller.sendMouseButtonUnit(RemoteMouseButton.LEFT, false, activeDisplayId, u, v)
                        onRemoteClickCompleted()
                    }
                },
            )

            // 3. 单手框选/拖窗神器：左键按住拖拽锁
            MouseCapsuleActionButton(
                label = if (leftDragLocked) "拖拽中" else "拖拽",
                highlighted = leftDragLocked,
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                    if (leftDragLocked) {
                        releaseDragLockIfNeeded()
                    } else {
                        leftDragLocked = true
                        controller.sendMouseButtonUnit(
                            button = RemoteMouseButton.LEFT,
                            pressed = true,
                            displayId = activeDisplayId,
                            xUnit = latestCursorU.value,
                            yUnit = latestCursorV.value,
                        )
                    }
                },
            )

            // 4. 上下滑动高精度平滑滚轮区（48dp 透明热区高度，视觉维持 32dp 紧凑胶囊）
            Box(
                modifier = Modifier
                    .height(metrics.minTouchTarget)
                    .pointerInput(Unit) {
                        detectVerticalDragGestures(
                            onDragStart = { wheelAccumulator.reset() },
                            onVerticalDrag = { change, dragAmountY ->
                                change.consume()
                                wheelAccumulator.consumePanDelta(0f, dragAmountY, latestDensity.value)?.let { step ->
                                    latestController.value.sendMouseWheel(step.first, step.second, highRes = true)
                                }
                            },
                            onDragEnd = { wheelAccumulator.reset() },
                            onDragCancel = { wheelAccumulator.reset() },
                        )
                    }
                    .clickable(role = Role.Button) {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        controller.sendMouseWheel(0, -120, highRes = true)
                    },
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    modifier = Modifier
                        .height(32.dp)
                        .clip(shapes.pill)
                        .background(colors.hudForeground.copy(alpha = 0.12f))
                        .border(metrics.hairline, colors.hudBorder, shapes.pill)
                        .padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Icon(Icons.Outlined.UnfoldMore, contentDescription = null, tint = colors.hudForeground, modifier = Modifier.size(13.dp))
                    Text(text = "滚轮", style = typography.micro, color = colors.hudForeground, maxLines = 1)
                }
            }

            // 5. 右键单击
            MouseCapsuleActionButton(
                label = "右键",
                highlighted = false,
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                    releaseDragLockIfNeeded()
                    val u = latestCursorU.value; val v = latestCursorV.value
                    controller.sendMouseButtonUnit(RemoteMouseButton.RIGHT, true, activeDisplayId, u, v)
                    controller.sendMouseButtonUnit(RemoteMouseButton.RIGHT, false, activeDisplayId, u, v)
                    onRemoteClickCompleted()
                },
            )

            // 6. 快捷收起按钮（48dp × 48dp 透明热区）
            Box(
                modifier = Modifier
                    .size(metrics.minTouchTarget)
                    .clip(shapes.pill)
                    .clickable(role = Role.Button) {
                        releaseDragLockIfNeeded()
                        onRequestHide()
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = "隐藏虚拟鼠标胶囊",
                    tint = colors.hudForeground.copy(alpha = 0.65f),
                    modifier = Modifier.size(13.dp),
                )
            }
        }
    }
}

@Composable
private fun MouseCapsuleActionButton(
    label: String,
    highlighted: Boolean,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    Box(
        modifier = Modifier
            .height(metrics.minTouchTarget)
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .height(32.dp)
                .clip(shapes.pill)
                .background(if (highlighted) colors.accent else colors.hudForeground.copy(alpha = 0.14f))
                .border(metrics.hairline, if (highlighted) colors.accent else colors.hudBorder, shapes.pill)
                .padding(horizontal = 10.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = label,
                style = typography.micro.copy(fontWeight = if (highlighted) FontWeight.SemiBold else FontWeight.Medium),
                color = if (highlighted) colors.primaryForeground else colors.hudForeground,
                maxLines = 1,
            )
        }
    }
}

/**
 * 多阶段连接握手与终态失败恢复居中轻卡片（严格杜绝假进度条与不可取消死锁）。
 */
@Composable
internal fun SessionLifecycleStateCardOverlay(
    phase: SessionLifecyclePhase,
    peerName: String,
    errorMessage: String?,
    onRetry: () -> Unit,
    onCancelOrExit: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    val connectingStageText = when (phase) {
        SessionLifecyclePhase.IDLE,
        SessionLifecyclePhase.RESOLVING_PEER,
        -> "正在寻址远端主机…"
        SessionLifecyclePhase.CONNECTING_TRANSPORT -> "正在建立端到端加密通道…"
        SessionLifecyclePhase.AUTHENTICATING -> "正在验证连接权限与身份凭证…"
        SessionLifecyclePhase.NEGOTIATING_STREAM -> "正在协商超低延迟硬件视频流…"
        SessionLifecyclePhase.DISCONNECTING -> "正在安全回收远控会话…"
        else -> null
    }

    if (connectingStageText == null && phase != SessionLifecyclePhase.FAILED) {
        return
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.scrim),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .widthIn(min = 260.dp, max = 360.dp)
                .clip(shapes.card)
                .background(colors.popupSurface)
                .border(metrics.hairline, colors.popupBorder, shapes.card)
                .padding(metrics.xl),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(metrics.md),
        ) {
            if (phase == SessionLifecyclePhase.FAILED) {
                Text(
                    text = "连接未能建立",
                    style = typography.heading,
                    color = colors.foreground,
                )
                Text(
                    text = errorMessage?.takeIf { it.isNotBlank() } ?: "远端主机未响应或网络不可达，请检查设备在线状态后重试。",
                    style = typography.body,
                    color = colors.muted,
                    textAlign = TextAlign.Center,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(metrics.sm)) {
                    Box(
                        modifier = Modifier
                            .heightIn(min = metrics.minTouchTarget)
                            .clip(shapes.ctrl)
                            .background(colors.surfaceSubtle)
                            .border(metrics.hairline, colors.borderStrong, shapes.ctrl)
                            .clickable(role = Role.Button, onClick = onCancelOrExit)
                            .padding(horizontal = 18.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(text = "返回", style = typography.bodyMedium, color = colors.foreground)
                    }
                    Box(
                        modifier = Modifier
                            .heightIn(min = metrics.minTouchTarget)
                            .clip(shapes.ctrl)
                            .background(colors.accent)
                            .clickable(role = Role.Button, onClick = onRetry)
                            .padding(horizontal = 18.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(text = "重新连接", style = typography.bodyMedium, color = colors.primaryForeground)
                    }
                }
            } else {
                CircularProgressIndicator(
                    color = colors.accent,
                    strokeWidth = 2.5.dp,
                    modifier = Modifier.size(30.dp),
                )
                Text(
                    text = peerName,
                    style = typography.heading,
                    color = colors.foreground,
                )
                Text(
                    text = connectingStageText ?: "",
                    style = typography.sm,
                    color = colors.muted,
                    textAlign = TextAlign.Center,
                )
                Spacer(modifier = Modifier.height(2.dp))
                Box(
                    modifier = Modifier
                        .heightIn(min = metrics.minTouchTarget)
                        .clip(shapes.ctrl)
                        .background(colors.surfaceSubtle)
                        .border(metrics.hairline, colors.borderStrong, shapes.ctrl)
                        .clickable(role = Role.Button, onClick = onCancelOrExit)
                        .padding(horizontal = 20.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(text = "取消连接", style = typography.smMedium, color = colors.foreground)
                }
            }
        }
    }
}
