// @author kongweiguang
package com.nndesk.mobile.ui.session

import android.os.SystemClock
import android.view.KeyEvent as AndroidKeyEvent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.KeyboardHide
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.nndesk.mobile.bridge.DeviceOsKind
import com.nndesk.mobile.bridge.RemoteSessionController
import com.nndesk.mobile.bridge.SessionInteractionMode
import com.nndesk.mobile.bridge.SessionLifecyclePhase
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 死守「零卡键（Zero Stuck Keys）」铁律的全局生命周期与状态守卫：
 * 监听组件销毁、`ON_PAUSE` / `ON_STOP`、窗口失焦、切换至 `VIEW_ONLY` 观看模式以及非 `STREAMING` 阶段，
 * 一旦命中任一条件立即无条件清空本地粘滞状态并调用 `controller.releaseAllModifiers()`！
 */
@Composable
fun SessionModifierReleaseGuard(
    controller: RemoteSessionController,
    interactionMode: SessionInteractionMode,
    phase: SessionLifecyclePhase,
    onResetLocalStickyState: () -> Unit,
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    val windowInfo = LocalWindowInfo.current
    val latestController = rememberUpdatedState(controller)
    val latestReset = rememberUpdatedState(onResetLocalStickyState)

    fun triggerFullRelease() {
        latestReset.value()
        latestController.value.releaseAllModifiers()
    }

    // 1. 组件销毁与 Activity 前后台生命周期监听
    DisposableEffect(lifecycleOwner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP || event == Lifecycle.Event.ON_DESTROY) {
                triggerFullRelease()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            triggerFullRelease()
        }
    }

    // 2. 窗口焦点丢失、切入观看模式或脱离活跃推流阶段立即释放
    LaunchedEffect(windowInfo.isWindowFocused, interactionMode, phase) {
        if (!windowInfo.isWindowFocused ||
            interactionMode == SessionInteractionMode.VIEW_ONLY ||
            phase != SessionLifecyclePhase.STREAMING
        ) {
            triggerFullRelease()
        }
    }
}

/**
 * 系统输入法（`SYSTEM_IME`）模式下的紧凑组合键粘滞扩展栏与零双发输入桥接宿主（`ExtendedShortcutBar`）：
 * - 通过 [SessionImeInputArbiter] 统一仲裁 `onPreviewKeyEvent`（`KeyDown` 与 `KeyUp` 成对返回 `true` 彻底消费）
 *   与 `BasicTextField.onValueChange`（同步快照 LCP 增量比对），从底层锁死物理按键、`adb input text` 与各类中文输入法零双发；
 * - 横向滚动区严格施加 `clipToBounds()` 与分隔线，右端常驻 `[PC 键盘]` 一键切回内置紧凑键盘与 `[收起 ⌄]` 按钮。
 */
@Composable
fun ExtendedShortcutBar(
    visible: Boolean,
    peerOs: DeviceOsKind,
    modifierStates: Map<SessionModifierKey, StickyModifierState>,
    imeFocusRequester: FocusRequester,
    onModifierTap: (SessionModifierKey, Long) -> Unit,
    onOrdinaryKeyTap: (Int, Boolean) -> Unit,
    onHardwareKeyEdge: (Int, Boolean, Int) -> Unit,
    onChordTap: (List<SessionModifierKey>, Int) -> Unit,
    onSoftTextCommitted: (String) -> Unit,
    onSwitchToPcKeyboard: () -> Unit,
    onCollapseBar: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val keyboardController = LocalSoftwareKeyboardController.current
    val haptics = LocalHapticFeedback.current
    val colors = NnDeskTheme.colors
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    val layoutDirection = LocalLayoutDirection.current
    val cutout = WindowInsets.displayCutout.asPaddingValues()
    val isMacRemote = peerOs == DeviceOsKind.MACOS

    val imeArbiter = remember { SessionImeInputArbiter() }
    val latestOnOrdinaryKey = rememberUpdatedState(onOrdinaryKeyTap)
    val latestOnHardwareEdge = rememberUpdatedState(onHardwareKeyEdge)
    val latestOnSoftText = rememberUpdatedState(onSoftTextCommitted)

    fun dispatchArbiterActions(actions: List<SessionImeInputArbiter.Action>) {
        for (act in actions) {
            when (act) {
                is SessionImeInputArbiter.Action.OrdinaryHidKey -> {
                    latestOnOrdinaryKey.value(act.hidUsage, act.implicitShift)
                }
                is SessionImeInputArbiter.Action.HardwareHidKeyEdge -> {
                    latestOnHardwareEdge.value(act.hidUsage, act.pressed, act.hardwareModifiersMask)
                }
                is SessionImeInputArbiter.Action.CommitText -> {
                    latestOnSoftText.value(act.text)
                }
            }
        }
    }

    var imeField by remember {
        val initSentinel = imeArbiter.resetAndGetSentinelText()
        mutableStateOf(TextFieldValue(text = initSentinel, selection = TextRange(initSentinel.length)))
    }

    LaunchedEffect(visible) {
        if (visible) {
            val resetSentinel = imeArbiter.resetAndGetSentinelText()
            imeField = TextFieldValue(text = resetSentinel, selection = TextRange(resetSentinel.length))
            runCatching { imeFocusRequester.requestFocus() }
            keyboardController?.show()
        } else {
            imeArbiter.resetAndGetSentinelText()
            keyboardController?.hide()
        }
    }

    if (!visible) return

    // 隐藏软键盘捕获锚点（仅在 SYSTEM_IME 模式激活时挂载，通过唯一权威通道杜绝双发字符）
    BasicTextField(
        value = imeField,
        onValueChange = { next ->
            val comp = next.composition
            val outcome = imeArbiter.onTextFieldValueChanged(
                rawText = next.text,
                compositionStart = comp?.min ?: -1,
                compositionEnd = comp?.max ?: -1,
                nowMs = SystemClock.uptimeMillis(),
            )
            imeField = TextFieldValue(
                text = outcome.nextFieldText,
                selection = TextRange(outcome.nextSelectionCursor),
                composition = if (outcome.resetComposition) null else comp,
            )
            dispatchArbiterActions(outcome.actions)
        },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Text,
            imeAction = ImeAction.Send,
        ),
        keyboardActions = KeyboardActions(
            onSend = { latestOnOrdinaryKey.value(HidKeyCatalog.ENTER, false) },
            onDone = { latestOnOrdinaryKey.value(HidKeyCatalog.ENTER, false) },
        ),
        modifier = Modifier
            .size(1.dp)
            .alpha(0f)
            .focusRequester(imeFocusRequester)
            .onPreviewKeyEvent { keyEvent ->
                val native = keyEvent.nativeKeyEvent
                val dev = native.device
                val isVirtual = dev == null || dev.isVirtual
                val (consumed, actions) = imeArbiter.onInterceptKeyEvent(
                    keyCode = native.keyCode,
                    isKeyDown = native.action == AndroidKeyEvent.ACTION_DOWN,
                    isKeyUp = native.action == AndroidKeyEvent.ACTION_UP,
                    unicodeChar = native.unicodeChar,
                    isVirtualDevice = isVirtual,
                    isCtrlPressed = native.isCtrlPressed,
                    isAltPressed = native.isAltPressed,
                    isMetaPressed = native.isMetaPressed,
                    isShiftPressed = native.isShiftPressed,
                    repeatCount = native.repeatCount,
                    nowMs = SystemClock.uptimeMillis(),
                )
                dispatchArbiterActions(actions)
                consumed
            },
    )

    Row(
        modifier = modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .background(colors.hudSurface)
            .border(width = metrics.hairline, color = colors.hudBorder)
            .padding(
                start = cutout.calculateLeftPadding(layoutDirection) + 6.dp,
                end = cutout.calculateRightPadding(layoutDirection) + 6.dp,
            )
            .height(metrics.shortcutBarHeight),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .clipToBounds()
                .horizontalScroll(rememberScrollState())
                .padding(vertical = 4.dp, horizontal = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            ShortcutKeyChip(label = "Esc") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onOrdinaryKeyTap(HidKeyCatalog.ESCAPE, false)
            }
            ShortcutKeyChip(label = "Tab") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onOrdinaryKeyTap(HidKeyCatalog.TAB, false)
            }

            ShortcutBarDivider()

            SessionModifierKey.entries.forEach { modKey ->
                val state = modifierStates[modKey] ?: StickyModifierState.Idle
                StickyModifierChip(
                    label = modKey.displayLabel(isMacRemote),
                    state = state,
                    onClick = {
                        haptics.performHapticFeedback(
                            if (state == StickyModifierState.Latched) {
                                HapticFeedbackType.LongPress
                            } else {
                                HapticFeedbackType.TextHandleMove
                            },
                        )
                        onModifierTap(modKey, SystemClock.uptimeMillis())
                    },
                )
            }

            ShortcutBarDivider()

            ShortcutKeyChip("↑") { onOrdinaryKeyTap(HidKeyCatalog.ARROW_UP, false) }
            ShortcutKeyChip("↓") { onOrdinaryKeyTap(HidKeyCatalog.ARROW_DOWN, false) }
            ShortcutKeyChip("←") { onOrdinaryKeyTap(HidKeyCatalog.ARROW_LEFT, false) }
            ShortcutKeyChip("→") { onOrdinaryKeyTap(HidKeyCatalog.ARROW_RIGHT, false) }
            ShortcutKeyChip("Del") { onOrdinaryKeyTap(HidKeyCatalog.DELETE, false) }
            ShortcutKeyChip("Enter") { onOrdinaryKeyTap(HidKeyCatalog.ENTER, false) }

            ShortcutBarDivider()

            val primaryChordMod = if (isMacRemote) SessionModifierKey.Win else SessionModifierKey.Ctrl
            val chordPrefix = if (isMacRemote) "Cmd+" else "Ctrl+"
            ShortcutKeyChip("${chordPrefix}C") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onChordTap(listOf(primaryChordMod), HidKeyCatalog.KEY_C)
            }
            ShortcutKeyChip("${chordPrefix}V") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onChordTap(listOf(primaryChordMod), HidKeyCatalog.KEY_V)
            }
            ShortcutKeyChip("${chordPrefix}X") {
                onChordTap(listOf(primaryChordMod), HidKeyCatalog.KEY_X)
            }
            ShortcutKeyChip("${chordPrefix}Z") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onChordTap(listOf(primaryChordMod), HidKeyCatalog.KEY_Z)
            }
            ShortcutKeyChip("${chordPrefix}A") {
                onChordTap(listOf(primaryChordMod), HidKeyCatalog.KEY_A)
            }
            ShortcutKeyChip("Alt+Tab") {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onChordTap(listOf(SessionModifierKey.Alt), HidKeyCatalog.TAB)
            }

            ShortcutBarDivider()

            for (fnIndex in 1..12) {
                ShortcutKeyChip("F$fnIndex") {
                    onOrdinaryKeyTap(HidKeyCatalog.functionKey(fnIndex), false)
                }
            }
        }

        ShortcutBarDivider()

        // 右侧常驻：[PC 键盘] 一键切回内置全键盘 + [收起 ⌄]
        Row(
            modifier = Modifier
                .padding(start = 4.dp)
                .height(34.dp)
                .clip(shapes.sm)
                .background(colors.accentSoft)
                .border(metrics.hairline, colors.accent.copy(alpha = 0.65f), shapes.sm)
                .clickable(role = Role.Button) {
                    keyboardController?.hide()
                    onSwitchToPcKeyboard()
                }
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Keyboard,
                contentDescription = null,
                tint = colors.hudForeground,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = "PC 键盘",
                style = NnDeskTheme.typography.micro,
                color = colors.hudForeground,
            )
        }

        Box(
            modifier = Modifier
                .padding(start = 4.dp)
                .height(34.dp)
                .widthIn(min = 42.dp)
                .clip(shapes.sm)
                .background(colors.hudForeground.copy(alpha = 0.14f))
                .border(metrics.hairline, colors.hudBorder, shapes.sm)
                .clickable(role = Role.Button) {
                    keyboardController?.hide()
                    onCollapseBar()
                }
                .padding(horizontal = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.KeyboardHide,
                contentDescription = "收起扩展键盘栏",
                tint = colors.hudForeground,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
private fun StickyModifierChip(
    label: String,
    state: StickyModifierState,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    val bg = when (state) {
        StickyModifierState.Idle -> colors.hudForeground.copy(alpha = 0.14f)
        StickyModifierState.Latched -> colors.accentSoft
        StickyModifierState.Locked -> colors.accent
    }
    val borderColor = when (state) {
        StickyModifierState.Idle -> colors.hudBorder
        StickyModifierState.Latched, StickyModifierState.Locked -> colors.accent
    }
    val textColor = when (state) {
        StickyModifierState.Locked -> colors.primaryForeground
        StickyModifierState.Idle, StickyModifierState.Latched -> colors.hudForeground
    }

    Box(
        modifier = Modifier
            .height(34.dp)
            .widthIn(min = 46.dp)
            .clip(shapes.sm)
            .background(bg)
            .border(metrics.hairline, borderColor, shapes.sm)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = typography.monoXs,
            color = textColor,
        )
        if (state != StickyModifierState.Idle) {
            val dotColor = if (state == StickyModifierState.Locked) {
                colors.primaryForeground
            } else {
                colors.accent
            }
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 3.dp, end = 3.dp)
                    .size(5.dp)
                    .clip(shapes.pill)
                    .background(dotColor),
            )
        }
    }
}

@Composable
private fun ShortcutKeyChip(
    label: String,
    onClick: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    Box(
        modifier = Modifier
            .height(34.dp)
            .widthIn(min = 44.dp)
            .clip(shapes.sm)
            .background(colors.hudForeground.copy(alpha = 0.12f))
            .border(metrics.hairline, colors.hudBorder, shapes.sm)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = typography.monoXs,
            color = colors.hudForeground,
        )
    }
}

@Composable
private fun ShortcutBarDivider() {
    Box(
        modifier = Modifier
            .padding(horizontal = 2.dp)
            .width(1.dp)
            .height(20.dp)
            .background(NnDeskTheme.colors.hudBorder),
    )
}
