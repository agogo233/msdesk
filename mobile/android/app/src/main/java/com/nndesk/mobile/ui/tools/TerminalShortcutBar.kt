// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.KeyboardHide
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.theme.NnDeskTheme

private val SHORTCUT_BAR_HEIGHT = 42.dp
private val KEY_CAP_HEIGHT = 32.dp
private val KEY_CAP_MIN_WIDTH = 44.dp
private val RIGHT_EDGE_FADE_WIDTH = 28.dp

/** 按频率排序的底部极客终端快捷栏键位表（对齐 `design-mobile.md` §5.1）。 */
private val ORDERED_TERMINAL_SHORTCUTS: List<TerminalShortcutKey> = listOf(
    TerminalShortcutKey.ESC,
    TerminalShortcutKey.TAB,
    TerminalShortcutKey.CTRL,
    TerminalShortcutKey.CTRL_C,
    TerminalShortcutKey.CTRL_D,
    TerminalShortcutKey.CTRL_L,
    TerminalShortcutKey.ARROW_UP,
    TerminalShortcutKey.ARROW_DOWN,
    TerminalShortcutKey.ARROW_LEFT,
    TerminalShortcutKey.ARROW_RIGHT,
    TerminalShortcutKey.SLASH,
    TerminalShortcutKey.DASH,
    TerminalShortcutKey.PIPE,
    TerminalShortcutKey.TILDE,
    TerminalShortcutKey.UNDERSCORE,
    TerminalShortcutKey.ASTERISK,
    TerminalShortcutKey.AMPERSAND,
    TerminalShortcutKey.GREATER_THAN,
)

/**
 * 远程终端底部专属极客快捷栏：提供 `Esc/Tab/三态Ctrl/Ctrl+C/方向键/常用符号` 与内置极客键盘/系统输入法显隐切换。
 *
 * 视觉与交互保障：
 * 1. 左侧滚动区强制使用 `Modifier.weight(1f).fillMaxHeight().clipToBounds()` 配合 `LazyRow` `contentPadding`
 *    以及右边缘 `28.dp` 多段同色渐隐层（最右 `8.dp` 100% 纯实心底色），彻底消除右侧按钮旁露出半截残碎按键边框；
 * 2. 右侧采用贯通高度的 `1.dp` 细分隔线与键盘切换区隔离；
 * 3. 在系统输入法激活态下额外展示「极客键盘」一键切回胶囊，闭环中英文双键盘无缝切换。
 */
@Composable
fun TerminalShortcutBar(
    ctrlLatchState: TerminalCtrlLatchState,
    keyboardMode: TerminalKeyboardMode,
    enabled: Boolean,
    onCtrlLatchChanged: (TerminalCtrlLatchState) -> Unit,
    onSendBytes: (ByteArray) -> Unit,
    onToggleKeyboard: () -> Unit,
    onSwitchToGeekKeyboard: () -> Unit = {},
    modifier: Modifier = Modifier,
    appCursorMode: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing
    val shapes = NnDeskTheme.shapes
    val typography = NnDeskTheme.typography
    val haptic = LocalHapticFeedback.current
    val listState = rememberLazyListState()
    var lastCtrlTapAtMs by remember { mutableLongStateOf(0L) }
    val isAnyKeyboardOpen = keyboardMode != TerminalKeyboardMode.HIDDEN

    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(SHORTCUT_BAR_HEIGHT)
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxHeight()
                .clipToBounds(),
        ) {
            LazyRow(
                state = listState,
                modifier = Modifier
                    .fillMaxWidth()
                    .fillMaxHeight(),
                contentPadding = PaddingValues(start = spacing.sm, end = spacing.lg),
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                items(
                    items = ORDERED_TERMINAL_SHORTCUTS,
                    key = { it.name },
                ) { key ->
                    TerminalKeyCap(
                        key = key,
                        ctrlLatchState = ctrlLatchState,
                        enabled = enabled,
                        onClick = {
                            if (!enabled) return@TerminalKeyCap
                            haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            if (key == TerminalShortcutKey.CTRL) {
                                val now = System.currentTimeMillis()
                                val elapsed = if (lastCtrlTapAtMs == 0L) Long.MAX_VALUE else now - lastCtrlTapAtMs
                                lastCtrlTapAtMs = now
                                onCtrlLatchChanged(nextTerminalCtrlLatchState(ctrlLatchState, elapsed))
                            } else {
                                val encoded = encodeShortcutKey(key = key, appCursorMode = appCursorMode)
                                if (encoded != null) {
                                    onSendBytes(encoded)
                                    if (ctrlLatchState == TerminalCtrlLatchState.LATCHED) {
                                        onCtrlLatchChanged(TerminalCtrlLatchState.IDLE)
                                    }
                                }
                            }
                        },
                    )
                }
            }

            // 当右侧仍有未滚完按键时叠加 28dp 多段渐隐带（最右 8dp 纯实心底色，上下留 hairline 不遮外框线）
            if (listState.canScrollForward) {
                Box(
                    modifier = Modifier
                        .align(Alignment.CenterEnd)
                        .width(RIGHT_EDGE_FADE_WIDTH)
                        .fillMaxHeight()
                        .padding(vertical = spacing.hairline)
                        .background(
                            Brush.horizontalGradient(
                                0.0f to colors.sidebar.copy(alpha = 0f),
                                0.45f to colors.sidebar.copy(alpha = 0.82f),
                                0.71f to colors.sidebar,
                                1.0f to colors.sidebar,
                            ),
                        ),
                )
            }
        }

        // 1dp 贯通细分隔线
        Box(
            modifier = Modifier
                .width(1.dp)
                .fillMaxHeight()
                .background(colors.border),
        )

        // 系统输入法打开时，提供一键切回内置极客全键盘胶囊
        if (keyboardMode == TerminalKeyboardMode.SYSTEM_IME) {
            Box(
                modifier = Modifier
                    .padding(start = spacing.xs)
                    .height(KEY_CAP_HEIGHT)
                    .clip(shapes.ctrl)
                    .background(colors.accentSoft)
                    .border(width = spacing.hairline, color = colors.accent, shape = shapes.ctrl)
                    .clickable(role = Role.Button) {
                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSwitchToGeekKeyboard()
                    }
                    .padding(horizontal = spacing.sm),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "极客键盘",
                    style = typography.xs,
                    color = colors.accent,
                    maxLines = 1,
                )
            }
        }

        KeyboardToggleAction(
            isKeyboardVisible = isAnyKeyboardOpen,
            onToggleKeyboard = {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onToggleKeyboard()
            },
        )
    }
}

/**
 * 渲染单枚终端快捷按键胶囊：对 `Ctrl` 三态粘滞与 `Ctrl+C` 信号中断做清晰语义视觉区分。
 */
@Composable
private fun TerminalKeyCap(
    key: TerminalShortcutKey,
    ctrlLatchState: TerminalCtrlLatchState,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val isCtrlModifier = key == TerminalShortcutKey.CTRL
    val isInterruptKey = key == TerminalShortcutKey.CTRL_C

    val containerBg = when {
        isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LOCKED -> colors.accent
        isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LATCHED -> colors.accentSoft
        isInterruptKey -> colors.dangerSoft
        else -> colors.surface
    }
    val borderColor = when {
        isCtrlModifier && ctrlLatchState.isActive -> colors.accent
        isInterruptKey -> colors.danger.copy(alpha = 0.35f)
        else -> colors.borderStrong
    }
    val contentColor = when {
        !enabled -> colors.subtle
        isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LOCKED -> colors.primaryForeground
        isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LATCHED -> colors.accent
        isInterruptKey -> colors.danger
        else -> colors.foreground
    }

    Box(
        modifier = Modifier
            .height(KEY_CAP_HEIGHT)
            .widthIn(min = KEY_CAP_MIN_WIDTH)
            .clip(shapes.ctrl)
            .background(containerBg)
            .border(width = spacing.hairline, color = borderColor, shape = shapes.ctrl)
            .clickable(
                enabled = enabled,
                role = Role.Button,
                onClick = onClick,
            )
            .semantics { contentDescription = key.contentDescription }
            .padding(horizontal = spacing.sm),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            Text(
                text = key.label,
                style = typography.monoSm.copy(
                    fontWeight = if (isCtrlModifier && ctrlLatchState.isActive) {
                        FontWeight.Bold
                    } else {
                        FontWeight.Medium
                    },
                ),
                color = contentColor,
                maxLines = 1,
            )
            if (isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LOCKED) {
                Icon(
                    imageVector = Icons.Outlined.Lock,
                    contentDescription = null,
                    tint = contentColor,
                    modifier = Modifier.size(11.dp),
                )
            }
        }
        if (isCtrlModifier && ctrlLatchState == TerminalCtrlLatchState.LATCHED) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 3.dp, end = 3.dp)
                    .size(5.dp)
                    .clip(shapes.pill)
                    .background(colors.accent),
            )
        }
    }
}

/**
 * 右侧固定虚拟键盘显隐切换按钮（保证 `>= 48dp` 水平触控热区，默认一键呼出内置紧凑极客终端全键盘）。
 */
@Composable
private fun KeyboardToggleAction(
    isKeyboardVisible: Boolean,
    onToggleKeyboard: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing
    val desc = if (isKeyboardVisible) "收起虚拟键盘" else "展开内置终端键盘"

    Box(
        modifier = Modifier
            .width(spacing.minTouchTarget)
            .fillMaxHeight()
            .clickable(role = Role.Button, onClick = onToggleKeyboard)
            .semantics { contentDescription = desc },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = if (isKeyboardVisible) {
                Icons.Outlined.KeyboardHide
            } else {
                Icons.Outlined.Keyboard
            },
            contentDescription = desc,
            tint = if (isKeyboardVisible) colors.accent else colors.muted,
            modifier = Modifier.size(20.dp),
        )
    }
}
