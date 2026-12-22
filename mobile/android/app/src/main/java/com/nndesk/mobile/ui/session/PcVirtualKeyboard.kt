// @author kongweiguang
package com.nndesk.mobile.ui.session

import android.os.SystemClock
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
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.KeyboardHide
import androidx.compose.material.icons.outlined.Language
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.DeviceOsKind
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 内置半透紧凑 PC 虚拟全键盘面板（`PcVirtualKeyboard`）：
 * - 横屏仅占屏幕底部约 `36%` 高度（半透毛玻璃暗底 `hudSurface`），彻底解决系统输入法遮挡 60% 桌面且英文被拼音劫持的痛点；
 * - 主键位页完整覆盖 `Esc 1..0`（Shift 态自动切换 `! @ # $ % ^ & * ( )` 并真实发送 `Shift+HID`）、`Tab q..p`、
 *   `Caps a..l Enter`、`Shift z..m ⌫`、`Ctrl Win(Cmd) Alt(Opt) Space ← ↑ ↓ →`；
 * - 扩展页签一键切换 `F1–F12`、`` ` - = [ ] \ ; ' , . / ``、`Ins / Del / Home / End / PgUp / PgDn` 及
 *   `Ctrl+C / V / X / Z / A / S / Alt+Tab / Win+D`；
 * - 顶栏右侧内置清晰的 `[中 / 系统输入法]` 一键切换按钮（方便中文整句/语音输入）与 `[收起 ⌄]` 按钮。
 */
@Composable
fun PcVirtualKeyboard(
    visible: Boolean,
    peerOs: DeviceOsKind,
    fullContainerWidthPx: Float,
    fullContainerHeightPx: Float,
    modifierStates: Map<SessionModifierKey, StickyModifierState>,
    onDispatchKeySpec: (PcKeySpec, Long, () -> Unit) -> Unit,
    onSwitchToSystemIme: () -> Unit,
    onCollapseKeyboard: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!visible) return

    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    val density = LocalDensity.current
    val layoutDirection = LocalLayoutDirection.current
    val haptics = LocalHapticFeedback.current
    val cutout = WindowInsets.displayCutout.asPaddingValues()

    val isLandscape = fullContainerWidthPx >= fullContainerHeightPx
    val containerHeightDp = with(density) { fullContainerHeightPx.coerceAtLeast(320f).toDp() }
    val targetPanelHeight: Dp = if (isLandscape) {
        (containerHeightDp * 0.36f).coerceIn(138.dp, 186.dp)
    } else {
        (containerHeightDp * 0.33f).coerceIn(204.dp, 256.dp)
    }

    var currentPage by rememberSaveable { mutableStateOf(PcKeyboardPage.MAIN) }
    var capsLockOn by rememberSaveable { mutableStateOf(false) }

    val isRemoteMac = peerOs == DeviceOsKind.MACOS
    val shiftState = modifierStates[SessionModifierKey.Shift] ?: StickyModifierState.Idle
    val shiftActive = shiftState != StickyModifierState.Idle
    val rows = remember(currentPage) { PcVirtualKeyboardCatalog.rowsForPage(currentPage) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.hudSurface)
            .border(width = metrics.hairline, color = colors.hudBorder)
            .navigationBarsPadding()
            .padding(
                start = cutout.calculateLeftPadding(layoutDirection) + 6.dp,
                end = cutout.calculateRightPadding(layoutDirection) + 6.dp,
                top = 4.dp,
                bottom = 5.dp,
            )
            .height(targetPanelHeight)
            // 阻断空白缝隙点击穿透到下层或误触
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
                onClick = {},
            ),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        // 顶栏：左侧 [主键盘 | Fn/符号] 页签切换，右侧 [中 / 系统输入法] 与 [收起 ⌄]
        PcKeyboardTopToolbar(
            currentPage = currentPage,
            onSelectPage = { page ->
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                currentPage = page
            },
            onSwitchToSystemIme = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onSwitchToSystemIme()
            },
            onCollapse = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onCollapseKeyboard()
            },
        )

        // 5 行紧凑自适应键帽矩阵（按 weight(1f) 均分行高，零溢出零截断）
        rows.forEach { rowSpecs ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
                horizontalArrangement = Arrangement.spacedBy(3.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                rowSpecs.forEach { spec ->
                    val stickyState = (spec.action as? PcKeyAction.StickyModifier)?.let {
                        modifierStates[it.modifier] ?: StickyModifierState.Idle
                    }
                    val isCapsKey = spec.action is PcKeyAction.CapsLock
                    val label = spec.resolveDisplayLabel(
                        shiftActive = shiftActive,
                        capsLockOn = capsLockOn,
                        isRemoteMacOs = isRemoteMac,
                    )
                    val secondaryHint = spec.resolveSecondaryHint(shiftActive = shiftActive)

                    PcKeyCapButton(
                        label = label,
                        secondaryHint = secondaryHint,
                        isFunctional = spec.isFunctional,
                        stickyState = stickyState,
                        isToggleOn = isCapsKey && capsLockOn,
                        modifier = Modifier
                            .weight(spec.weight)
                            .fillMaxHeight(),
                        onClick = {
                            val longVib = stickyState == StickyModifierState.Latched
                            haptics.performHapticFeedback(
                                if (longVib) HapticFeedbackType.LongPress else HapticFeedbackType.TextHandleMove,
                            )
                            onDispatchKeySpec(spec, SystemClock.uptimeMillis()) {
                                capsLockOn = !capsLockOn
                            }
                        },
                    )
                }
            }
        }
    }
}

/**
 * 内置 PC 键盘顶部切换工具条：页签切换 + 一键呼出系统中文输入法 + 收起键盘。
 */
@Composable
private fun PcKeyboardTopToolbar(
    currentPage: PcKeyboardPage,
    onSelectPage: (PcKeyboardPage) -> Unit,
    onSwitchToSystemIme: () -> Unit,
    onCollapse: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(28.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        // 左侧双页签切换胶囊
        Row(
            modifier = Modifier
                .fillMaxHeight()
                .clip(shapes.sm)
                .background(colors.hudForeground.copy(alpha = 0.08f))
                .border(metrics.hairline, colors.hudBorder, shapes.sm)
                .padding(2.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PcPageTabPill(
                title = "主键盘",
                selected = currentPage == PcKeyboardPage.MAIN,
                onClick = { onSelectPage(PcKeyboardPage.MAIN) },
            )
            PcPageTabPill(
                title = "Fn / 符号",
                selected = currentPage == PcKeyboardPage.FN_SYMBOL,
                onClick = { onSelectPage(PcKeyboardPage.FN_SYMBOL) },
            )
        }

        // 右侧：[中 / 系统输入法] + [收起 ⌄]
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier
                    .fillMaxHeight()
                    .clip(shapes.sm)
                    .background(colors.accentSoft)
                    .border(metrics.hairline, colors.accent.copy(alpha = 0.65f), shapes.sm)
                    .clickable(role = Role.Button, onClick = onSwitchToSystemIme)
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Language,
                    contentDescription = null,
                    tint = colors.hudForeground,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    text = "中 / 系统输入法",
                    style = typography.micro,
                    color = colors.hudForeground,
                    maxLines = 1,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxHeight()
                    .clip(shapes.sm)
                    .background(colors.hudForeground.copy(alpha = 0.12f))
                    .border(metrics.hairline, colors.hudBorder, shapes.sm)
                    .clickable(role = Role.Button, onClick = onCollapse)
                    .semantics { contentDescription = "收起虚拟键盘" }
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = "收起",
                    style = typography.micro,
                    color = colors.hudForeground,
                    maxLines = 1,
                )
                Icon(
                    imageVector = Icons.Outlined.KeyboardHide,
                    contentDescription = null,
                    tint = colors.hudForeground,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

@Composable
private fun PcPageTabPill(
    title: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes

    Box(
        modifier = Modifier
            .fillMaxHeight()
            .clip(shapes.sm)
            .background(if (selected) colors.accent else colors.hudForeground.copy(alpha = 0f))
            .clickable(role = Role.Tab, onClick = onClick)
            .padding(horizontal = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = title,
            style = typography.micro.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium),
            color = if (selected) colors.primaryForeground else colors.hudForeground.copy(alpha = 0.78f),
            maxLines = 1,
        )
    }
}

/**
 * 单个高对比半透键帽组件：支持普通键、功能键、三态粘滞修饰键高亮与右上角上档副符号微标。
 */
@Composable
private fun PcKeyCapButton(
    label: String,
    secondaryHint: String?,
    isFunctional: Boolean,
    stickyState: StickyModifierState?,
    isToggleOn: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    val bg = when {
        stickyState == StickyModifierState.Locked -> colors.accent
        stickyState == StickyModifierState.Latched || isToggleOn -> colors.accentSoft
        isFunctional -> colors.hudForeground.copy(alpha = 0.08f)
        else -> colors.hudForeground.copy(alpha = 0.15f)
    }
    val borderColor = when {
        stickyState == StickyModifierState.Locked ||
            stickyState == StickyModifierState.Latched ||
            isToggleOn -> colors.accent
        else -> colors.hudBorder
    }
    val fgColor = when {
        stickyState == StickyModifierState.Locked -> colors.primaryForeground
        else -> colors.hudForeground
    }

    Box(
        modifier = modifier
            .clip(shapes.sm)
            .background(bg)
            .border(metrics.hairline, borderColor, shapes.sm)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 2.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = if (label.length <= 2 && !isFunctional) {
                typography.monoSm
            } else {
                typography.monoXs
            },
            color = fgColor,
            maxLines = 1,
            overflow = TextOverflow.Clip,
        )

        // 未按 Shift 时在数字/符号键右上角轻量提示上档字符（如 1 右上角弱显 !）
        if (secondaryHint != null) {
            Text(
                text = secondaryHint,
                style = typography.micro,
                color = colors.hudForeground.copy(alpha = 0.46f),
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 1.dp, end = 3.dp),
            )
        }

        // 三态粘滞键或 CapsLock 激活态右上角圆点指示灯
        if ((stickyState != null && stickyState != StickyModifierState.Idle) || isToggleOn) {
            val dotColor = if (stickyState == StickyModifierState.Locked) {
                colors.primaryForeground
            } else {
                colors.accent
            }
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 2.dp, end = 2.dp)
                    .size(4.5.dp)
                    .clip(shapes.pill)
                    .background(dotColor),
            )
        }
    }
}

/**
 * 远控会话底部双模虚拟键盘停靠坞：统一承载内置紧凑 PC 虚拟全键盘与系统输入法扩展栏的一键无缝切换。
 */
@Composable
internal fun SessionBottomKeyboardDock(
    effectiveKeyboardMode: SessionKeyboardMode,
    peerOs: DeviceOsKind,
    fullWidthPx: Float,
    fullHeightPx: Float,
    canSendInput: Boolean,
    stickyMachine: StickyModifierMachine,
    modifierStates: Map<SessionModifierKey, StickyModifierState>,
    imeFocusRequester: FocusRequester,
    controller: com.nndesk.mobile.bridge.RemoteSessionController,
    onDispatchCommands: (List<KeyboardWireCommand>) -> Unit,
    onResetAndRelease: () -> Unit,
    onChangeMode: (SessionKeyboardMode) -> Unit,
) {
    PcVirtualKeyboard(
        visible = effectiveKeyboardMode == SessionKeyboardMode.BUILTIN_PC,
        peerOs = peerOs,
        fullContainerWidthPx = fullWidthPx,
        fullContainerHeightPx = fullHeightPx,
        modifierStates = modifierStates,
        onDispatchKeySpec = { spec, nowMs, onToggleCaps ->
            val cmds = PcVirtualKeyboardCatalog.dispatchKeySpec(
                spec = spec,
                stickyMachine = stickyMachine,
                isRemoteMacOs = peerOs == DeviceOsKind.MACOS,
                nowMs = nowMs,
                onToggleCapsLock = onToggleCaps,
            )
            onDispatchCommands(cmds)
        },
        onSwitchToSystemIme = { onChangeMode(SessionKeyboardMode.SYSTEM_IME) },
        onCollapseKeyboard = {
            onResetAndRelease()
            onChangeMode(SessionKeyboardMode.HIDDEN)
        },
    )

    ExtendedShortcutBar(
        visible = effectiveKeyboardMode == SessionKeyboardMode.SYSTEM_IME,
        peerOs = peerOs,
        modifierStates = modifierStates,
        imeFocusRequester = imeFocusRequester,
        onModifierTap = { mod, nowMs -> onDispatchCommands(stickyMachine.onModifierTap(mod, nowMs)) },
        onOrdinaryKeyTap = { hid, implicitShift ->
            onDispatchCommands(stickyMachine.onOrdinaryKeyTap(hid, implicitShift))
        },
        onHardwareKeyEdge = { hid, pressed, hwMask ->
            val combinedMask = stickyMachine.activeModifierMask() or hwMask
            if (canSendInput || !pressed) {
                controller.sendKeyHid(hid, pressed, combinedMask)
            }
        },
        onChordTap = { mods, hid -> onDispatchCommands(stickyMachine.onChordTap(mods, hid)) },
        onSoftTextCommitted = { text -> onDispatchCommands(stickyMachine.onSoftInputText(text)) },
        onSwitchToPcKeyboard = { onChangeMode(SessionKeyboardMode.BUILTIN_PC) },
        onCollapseBar = {
            onResetAndRelease()
            onChangeMode(SessionKeyboardMode.HIDDEN)
        },
    )
}
