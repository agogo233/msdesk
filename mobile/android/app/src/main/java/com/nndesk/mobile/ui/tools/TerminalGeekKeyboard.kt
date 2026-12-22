// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.Language
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nndesk.mobile.theme.NnDeskTheme
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private const val REPEAT_INITIAL_DELAY_MS = 380L
private const val REPEAT_INTERVAL_MS = 65L

/**
 * 内置紧凑极客终端全键盘（6 行 × 10 单位等宽网格）。
 *
 * 设计原因与核心特性：
 * - 零英文自动纠错、零候选词劫持，敲命令、路径、管道、重定向与快捷键直通 PTY；
 * - 6 行 × 10 等比例列宽紧凑排布（竖屏单行 `36.dp`，横屏自适应压缩至 `28.dp`），保留大面积终端输出区；
 * - `Shift` / `Ctrl` / `Alt` 均支持「单击单次粘滞（`LATCHED`）+ 300ms 双击常驻锁定（`LOCKED`）」；
 * - 顶栏常驻 **`[中 / 系统输入法]`** 按钮，需要输入中文或语音时一键无缝切换系统输入法。
 */
@Composable
fun TerminalGeekKeyboard(
    ctrlLatchState: TerminalCtrlLatchState,
    altLatchState: TerminalModifierLatchState,
    shiftLatchState: TerminalModifierLatchState,
    enabled: Boolean,
    onCtrlLatchChanged: (TerminalCtrlLatchState) -> Unit,
    onAltLatchChanged: (TerminalModifierLatchState) -> Unit,
    onShiftLatchChanged: (TerminalModifierLatchState) -> Unit,
    onSendBytes: (ByteArray) -> Unit,
    onSwitchToSystemIme: () -> Unit,
    onCollapseKeyboard: () -> Unit,
    modifier: Modifier = Modifier,
    appCursorMode: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing
    val haptic = LocalHapticFeedback.current
    val configuration = LocalConfiguration.current
    val isCompactLandscape = configuration.screenHeightDp < 480
    val rowHeight: Dp = if (isCompactLandscape) 28.dp else 36.dp
    val rowGap: Dp = if (isCompactLandscape) 3.dp else 4.dp
    val keyGap: Dp = if (isCompactLandscape) 3.dp else 3.5.dp

    var lastCtrlTapMs by remember { mutableLongStateOf(0L) }
    var lastAltTapMs by remember { mutableLongStateOf(0L) }
    var lastShiftTapMs by remember { mutableLongStateOf(0L) }

    val latestCtrl = rememberUpdatedState(ctrlLatchState)
    val latestAlt = rememberUpdatedState(altLatchState)
    val latestShift = rememberUpdatedState(shiftLatchState)

    fun dispatchSpecTrigger(spec: TerminalGeekKeySpec) {
        if (!enabled) return
        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        val now = System.currentTimeMillis()
        when (spec.kind) {
            GeekKeyKind.MOD_CTRL -> {
                val elapsed = if (lastCtrlTapMs == 0L) Long.MAX_VALUE else now - lastCtrlTapMs
                lastCtrlTapMs = now
                onCtrlLatchChanged(nextTerminalCtrlLatchState(latestCtrl.value, elapsed))
            }
            GeekKeyKind.MOD_ALT -> {
                val elapsed = if (lastAltTapMs == 0L) Long.MAX_VALUE else now - lastAltTapMs
                lastAltTapMs = now
                onAltLatchChanged(nextTerminalCtrlLatchState(latestAlt.value, elapsed))
            }
            GeekKeyKind.MOD_SHIFT -> {
                val elapsed = if (lastShiftTapMs == 0L) Long.MAX_VALUE else now - lastShiftTapMs
                lastShiftTapMs = now
                onShiftLatchChanged(nextTerminalCtrlLatchState(latestShift.value, elapsed))
            }
            GeekKeyKind.CHAR, GeekKeyKind.SPECIAL -> {
                val curCtrl = latestCtrl.value
                val curAlt = latestAlt.value
                val curShift = latestShift.value
                val bytes = encodeGeekKeyPress(
                    spec = spec,
                    shiftActive = curShift.isActive,
                    ctrlActive = curCtrl.isActive,
                    altActive = curAlt.isActive,
                    appCursorMode = appCursorMode,
                )
                if (bytes != null && bytes.isNotEmpty()) {
                    onSendBytes(bytes)
                }
                if (curCtrl == TerminalCtrlLatchState.LATCHED) {
                    onCtrlLatchChanged(TerminalCtrlLatchState.IDLE)
                }
                if (curAlt == TerminalCtrlLatchState.LATCHED) {
                    onAltLatchChanged(TerminalCtrlLatchState.IDLE)
                }
                if (curShift == TerminalCtrlLatchState.LATCHED) {
                    onShiftLatchChanged(TerminalCtrlLatchState.IDLE)
                }
            }
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border)
            .padding(horizontal = 4.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(rowGap),
    ) {
        GeekKeyboardControlStrip(
            ctrlLatchState = ctrlLatchState,
            altLatchState = altLatchState,
            shiftLatchState = shiftLatchState,
            onSwitchToSystemIme = {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onSwitchToSystemIme()
            },
            onCollapseKeyboard = {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onCollapseKeyboard()
            },
        )

        TERMINAL_GEEK_KEYBOARD_ROWS.forEach { rowSpecs ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(rowHeight),
                horizontalArrangement = Arrangement.spacedBy(keyGap),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                rowSpecs.forEach { spec ->
                    val modState = when (spec.kind) {
                        GeekKeyKind.MOD_CTRL -> ctrlLatchState
                        GeekKeyKind.MOD_ALT -> altLatchState
                        GeekKeyKind.MOD_SHIFT -> shiftLatchState
                        else -> TerminalCtrlLatchState.IDLE
                    }
                    GeekKeyCap(
                        spec = spec,
                        shiftActive = shiftLatchState.isActive,
                        modifierLatchState = modState,
                        enabled = enabled,
                        onTrigger = { dispatchSpecTrigger(spec) },
                        modifier = Modifier
                            .weight(spec.widthWeight)
                            .fillMaxHeight(),
                    )
                }
            }
        }
    }
}

/**
 * 极客全键盘顶栏：左侧展示当前修饰键激活提示，右侧提供 **`[中 / 系统输入法]`** 胶囊与 **`[收起 ⌄]`** 按钮。
 */
@Composable
private fun GeekKeyboardControlStrip(
    ctrlLatchState: TerminalCtrlLatchState,
    altLatchState: TerminalModifierLatchState,
    shiftLatchState: TerminalModifierLatchState,
    onSwitchToSystemIme: () -> Unit,
    onCollapseKeyboard: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val activeBadges = buildList {
        if (ctrlLatchState.isActive) {
            add(if (ctrlLatchState == TerminalCtrlLatchState.LOCKED) "Ctrl 锁定" else "Ctrl 单次")
        }
        if (altLatchState.isActive) {
            add(if (altLatchState == TerminalCtrlLatchState.LOCKED) "Alt 锁定" else "Alt 单次")
        }
        if (shiftLatchState.isActive) {
            add(if (shiftLatchState == TerminalCtrlLatchState.LOCKED) "Shift 锁定" else "Shift 单次")
        }
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(32.dp)
            .padding(horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Row(
            modifier = Modifier.weight(1f),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            if (activeBadges.isEmpty()) {
                Text(
                    text = "终端全键盘 · 无自动纠错",
                    style = typography.micro,
                    color = colors.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            } else {
                activeBadges.forEach { badge ->
                    Box(
                        modifier = Modifier
                            .clip(shapes.pill)
                            .background(colors.accentSoft)
                            .border(spacing.hairline, colors.accent, shapes.pill)
                            .padding(horizontal = spacing.sm, vertical = 2.dp),
                    ) {
                        Text(
                            text = badge,
                            style = typography.micro,
                            color = colors.accent,
                            maxLines = 1,
                        )
                    }
                }
            }
        }

        Row(
            modifier = Modifier
                .height(28.dp)
                .clip(shapes.pill)
                .background(colors.surface)
                .border(spacing.hairline, colors.borderStrong, shapes.pill)
                .clickable(role = Role.Button, onClick = onSwitchToSystemIme)
                .semantics { contentDescription = "中 / 系统输入法" }
                .padding(horizontal = spacing.sm),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Language,
                contentDescription = null,
                tint = colors.accent,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = "中 / 系统输入法",
                style = typography.xs,
                color = colors.foreground,
                maxLines = 1,
            )
        }

        Row(
            modifier = Modifier
                .height(28.dp)
                .clip(shapes.pill)
                .background(colors.surfaceSubtle)
                .border(spacing.hairline, colors.border, shapes.pill)
                .clickable(role = Role.Button, onClick = onCollapseKeyboard)
                .semantics { contentDescription = "收起极客全键盘" }
                .padding(horizontal = spacing.sm),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = "收起",
                style = typography.xs,
                color = colors.muted,
                maxLines = 1,
            )
            Icon(
                imageVector = Icons.Outlined.KeyboardArrowDown,
                contentDescription = null,
                tint = colors.muted,
                modifier = Modifier.size(15.dp),
            )
        }
    }
}

/**
 * 渲染单枚极客全键盘按键：支持 Shift 副标微字提示、三态粘滞高亮与按住连续触发（退格/方向键）。
 */
@Composable
private fun GeekKeyCap(
    spec: TerminalGeekKeySpec,
    shiftActive: Boolean,
    modifierLatchState: TerminalCtrlLatchState,
    enabled: Boolean,
    onTrigger: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing
    val scope = rememberCoroutineScope()
    val latestOnTrigger = rememberUpdatedState(onTrigger)

    val isModifier = spec.kind == GeekKeyKind.MOD_CTRL ||
        spec.kind == GeekKeyKind.MOD_ALT ||
        spec.kind == GeekKeyKind.MOD_SHIFT
    val isSpecial = spec.kind == GeekKeyKind.SPECIAL

    val bg = when {
        isModifier && modifierLatchState == TerminalCtrlLatchState.LOCKED -> colors.accent
        isModifier && modifierLatchState == TerminalCtrlLatchState.LATCHED -> colors.accentSoft
        isModifier || isSpecial -> colors.surfaceSubtle
        else -> colors.surface
    }
    val borderColor = when {
        isModifier && modifierLatchState.isActive -> colors.accent
        else -> colors.borderStrong
    }
    val textColor = when {
        !enabled -> colors.subtle
        isModifier && modifierLatchState == TerminalCtrlLatchState.LOCKED -> colors.primaryForeground
        isModifier && modifierLatchState == TerminalCtrlLatchState.LATCHED -> colors.accent
        spec.id == "enter" -> colors.accent
        else -> colors.foreground
    }

    val displayLabel = spec.resolveDisplayLabel(shiftActive)
    val showSecondaryHint = !shiftActive &&
        spec.kind == GeekKeyKind.CHAR &&
        spec.shiftLabel != null &&
        spec.shiftLabel != spec.primaryLabel

    val interactionModifier = if (spec.repeatable && enabled) {
        Modifier.pointerInput(spec.id, enabled) {
            awaitEachGesture {
                awaitFirstDown(requireUnconsumed = false)
                latestOnTrigger.value()
                val repeatJob: Job = scope.launch {
                    delay(REPEAT_INITIAL_DELAY_MS)
                    while (isActive) {
                        latestOnTrigger.value()
                        delay(REPEAT_INTERVAL_MS)
                    }
                }
                try {
                    waitForUpOrCancellation()
                } finally {
                    repeatJob.cancel()
                }
            }
        }
    } else {
        Modifier.clickable(
            enabled = enabled,
            role = Role.Button,
            onClick = { latestOnTrigger.value() },
        )
    }

    Box(
        modifier = modifier
            .clip(shapes.sm)
            .background(bg)
            .border(width = spacing.hairline, color = borderColor, shape = shapes.sm)
            .then(interactionModifier)
            .semantics { contentDescription = "终端键 ${spec.primaryLabel}" },
        contentAlignment = Alignment.Center,
    ) {
        if (showSecondaryHint) {
            Text(
                text = spec.shiftLabel.orEmpty(),
                style = typography.monoXs.copy(fontSize = 9.sp, lineHeight = 10.sp),
                color = colors.subtle,
                maxLines = 1,
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 1.dp, end = 3.dp),
            )
        }

        val isMultiCharLabel = displayLabel.length >= 3
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = displayLabel,
                style = if (isMultiCharLabel) {
                    typography.monoXs.copy(
                        fontSize = 10.5.sp,
                        fontWeight = if (isModifier && modifierLatchState.isActive) {
                            FontWeight.Bold
                        } else {
                            FontWeight.Medium
                        },
                    )
                } else {
                    typography.monoSm.copy(
                        fontWeight = FontWeight.SemiBold,
                    )
                },
                color = textColor,
                maxLines = 1,
            )
            if (isModifier && modifierLatchState == TerminalCtrlLatchState.LOCKED) {
                Icon(
                    imageVector = Icons.Outlined.Lock,
                    contentDescription = null,
                    tint = textColor,
                    modifier = Modifier.size(9.dp),
                )
            }
        }

        if (isModifier && modifierLatchState == TerminalCtrlLatchState.LATCHED) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 2.dp, end = 2.dp)
                    .size(4.dp)
                    .clip(shapes.pill)
                    .background(colors.accent),
            )
        }
    }
}
