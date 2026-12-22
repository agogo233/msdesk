// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.nativeKeyCode
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.key.utf16CodePoint
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nndesk.mobile.bridge.TerminalGridUiSnapshot
import com.nndesk.mobile.theme.NnDeskTheme
import java.util.Locale
import kotlin.math.abs
import kotlinx.coroutines.delay

private val CANVAS_PADDING_X = 8.dp
private val CANVAS_PADDING_Y = 6.dp
private const val CURSOR_BLINK_INTERVAL_MS = 530L

/**
 * 零 WebView 原生远程终端字符网格交互画布：
 * - 通过 [TerminalInputCoordinator] 统一编排外接硬件键盘/`adb input text` 直通拦截与隐藏 IME 同步基准增量解析，
 *   彻底根治同一帧未重组导致的缓冲区前缀重发（`NNNDEESKK`）与双通道重复触发问题；
 * - 支持双指捏合调节字号（`10sp–20sp`）、单指上下滑动回溯滚屏、长按拖拽选区高亮与一键复制。
 */
@Composable
fun TerminalCanvas(
    grid: TerminalGridUiSnapshot?,
    isSessionAlive: Boolean,
    fontSizeSp: Float,
    selection: TerminalSelectionRange?,
    ctrlLatchState: TerminalCtrlLatchState,
    altLatchState: TerminalModifierLatchState,
    hardwareFocusRequester: FocusRequester,
    imeFocusRequester: FocusRequester,
    onFontSizeChange: (Float) -> Unit,
    onSelectionChange: (TerminalSelectionRange?) -> Unit,
    onCopySelection: () -> Unit,
    onResizeDebounced: (rows: Int, cols: Int) -> Unit,
    onScrollByLines: (deltaLines: Int) -> Unit,
    onScrollToBottom: () -> Unit,
    onSendStdin: (ByteArray) -> Unit,
    onConsumeCtrlAfterCombo: () -> Unit,
    onConsumeAltAfterCombo: () -> Unit,
    onRequestShowKeyboard: () -> Unit,
    onImeFocusChanged: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing
    val reduceMotion = NnDeskTheme.motion.reduceMotion
    val density = LocalDensity.current
    val haptic = LocalHapticFeedback.current
    val textMeasurer = rememberTextMeasurer(cacheSize = 512)

    val latestCtrlLatch = rememberUpdatedState(ctrlLatchState)
    val latestAltLatch = rememberUpdatedState(altLatchState)
    val latestAppCursorMode = rememberUpdatedState(grid?.isAlternateScreen == true)
    val latestSendStdin = rememberUpdatedState(onSendStdin)
    val latestConsumeCtrl = rememberUpdatedState(onConsumeCtrlAfterCombo)
    val latestConsumeAlt = rememberUpdatedState(onConsumeAltAfterCombo)
    val latestSelection = rememberUpdatedState(selection)
    val latestOnSelectionChange = rememberUpdatedState(onSelectionChange)
    val latestOnRequestShowKeyboard = rememberUpdatedState(onRequestShowKeyboard)
    val latestOnFontSizeChange = rememberUpdatedState(onFontSizeChange)
    val latestOnScrollByLines = rememberUpdatedState(onScrollByLines)

    val padXPx = with(density) { CANVAS_PADDING_X.toPx() }
    val padYPx = with(density) { CANVAS_PADDING_Y.toPx() }
    val clampedSp = clampTerminalFontSizeSp(fontSizeSp)

    val baseMonoStyle = remember(clampedSp) {
        TextStyle(
            fontFamily = FontFamily.Monospace,
            fontSize = clampedSp.sp,
            lineHeight = (clampedSp * 1.38f).sp,
        )
    }
    val (cellWidthPx, cellHeightPx) = remember(textMeasurer, baseMonoStyle, density) {
        val sample = textMeasurer.measure("M", style = baseMonoStyle)
        val cw = sample.size.width.toFloat().coerceAtLeast(6f)
        val ch = sample.size.height.toFloat()
            .coerceAtLeast(with(density) { (clampedSp * 1.35f).dp.toPx() })
        cw to ch
    }

    val latestClampedSp = rememberUpdatedState(clampedSp)
    val latestCellWidthPx = rememberUpdatedState(cellWidthPx)
    val latestCellHeightPx = rememberUpdatedState(cellHeightPx)

    val inputCoordinator = remember { TerminalInputCoordinator() }
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    var cursorBlinkOn by remember { mutableStateOf(true) }
    var hardwareFocused by remember { mutableStateOf(false) }
    var imeFocused by remember { mutableStateOf(false) }
    var showZoomToast by remember { mutableStateOf(false) }
    var composingPreviewText by remember { mutableStateOf("") }
    var imeFieldValue by remember {
        mutableStateOf(
            TextFieldValue(
                text = TERMINAL_IME_INITIAL_BUFFER,
                selection = TextRange(TERMINAL_IME_INITIAL_BUFFER.length),
            ),
        )
    }

    // 切换终端会话时同步重置输入协调器与隐藏缓冲快照
    LaunchedEffect(grid?.sessionId) {
        val initial = inputCoordinator.reset()
        composingPreviewText = ""
        imeFieldValue = TextFieldValue(
            text = initial,
            selection = TextRange(initial.length),
        )
    }

    LaunchedEffect(reduceMotion, isSessionAlive, grid?.cursor?.visible) {
        if (reduceMotion || !isSessionAlive || grid?.cursor?.visible != true) {
            cursorBlinkOn = true
            return@LaunchedEffect
        }
        while (true) {
            delay(CURSOR_BLINK_INTERVAL_MS)
            cursorBlinkOn = !cursorBlinkOn
        }
    }

    LaunchedEffect(showZoomToast, clampedSp) {
        if (showZoomToast) {
            delay(850L)
            showZoomToast = false
        }
    }

    LaunchedEffect(canvasSize, cellWidthPx, cellHeightPx, grid?.sessionId) {
        if (canvasSize.width <= 0 || canvasSize.height <= 0) return@LaunchedEffect
        val nextDims = computeTerminalGridDimensions(
            canvasWidthPx = canvasSize.width.toFloat(),
            canvasHeightPx = canvasSize.height.toFloat(),
            cellWidthPx = cellWidthPx,
            cellHeightPx = cellHeightPx,
            horizontalPaddingPx = padXPx * 2f,
            verticalPaddingPx = padYPx * 2f,
        )
        if (grid != null && grid.rows == nextDims.rows && grid.cols == nextDims.cols) {
            return@LaunchedEffect
        }
        delay(TERMINAL_RESIZE_DEBOUNCE_MS)
        onResizeDebounced(nextDims.rows, nextDims.cols)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.termBg)
            .onSizeChanged { canvasSize = it }
            .onPreviewKeyEvent { keyEvent ->
                val step = inputCoordinator.onKeyEvent(
                    isKeyDown = keyEvent.type == KeyEventType.KeyDown,
                    isKeyUp = keyEvent.type == KeyEventType.KeyUp,
                    nativeKeyCode = keyEvent.key.nativeKeyCode,
                    utf16CodePoint = keyEvent.utf16CodePoint,
                    isCtrlPressed = keyEvent.isCtrlPressed,
                    isAltPressed = keyEvent.isAltPressed,
                    isShiftPressed = keyEvent.isShiftPressed,
                    ctrlLatched = latestCtrlLatch.value.isActive,
                    altLatched = latestAltLatch.value.isActive,
                    appCursorMode = latestAppCursorMode.value,
                )
                if (step.bytesToSend.isNotEmpty()) {
                    latestSendStdin.value(step.bytesToSend)
                    cursorBlinkOn = true
                }
                if (step.consumeCtrlArmed) latestConsumeCtrl.value()
                if (step.consumeAltArmed) latestConsumeAlt.value()
                step.consumed
            }
            .focusRequester(hardwareFocusRequester)
            .onFocusChanged { hardwareFocused = it.isFocused }
            .focusable(),
    ) {
        BasicTextField(
            value = imeFieldValue,
            onValueChange = { updated ->
                val step = inputCoordinator.onImeValueChange(
                    updatedText = updated.text,
                    compositionStart = updated.composition?.start,
                    compositionEnd = updated.composition?.end,
                    ctrlLatched = latestCtrlLatch.value.isActive,
                    altLatched = latestAltLatch.value.isActive,
                )
                composingPreviewText = step.composingPreview
                if (step.bytesToSend.isNotEmpty()) {
                    latestSendStdin.value(step.bytesToSend)
                    cursorBlinkOn = true
                }
                if (step.consumeCtrlArmed) latestConsumeCtrl.value()
                if (step.consumeAltArmed) latestConsumeAlt.value()
                imeFieldValue = if (step.preserveRawFieldValue) {
                    updated
                } else {
                    TextFieldValue(
                        text = step.nextBufferText,
                        selection = TextRange(step.nextSelectionIndex),
                    )
                }
            },
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Text,
                imeAction = ImeAction.None,
            ),
            modifier = Modifier
                .size(1.dp)
                .offset(x = (-200).dp, y = (-200).dp)
                .alpha(0f)
                .focusRequester(imeFocusRequester)
                .onFocusChanged { focusState ->
                    imeFocused = focusState.isFocused
                    onImeFocusChanged(focusState.isFocused)
                },
        )

        if (grid != null) {
            val latestActiveRows = rememberUpdatedState(grid.rows.coerceAtLeast(1))
            val latestActiveCols = rememberUpdatedState(grid.cols.coerceAtLeast(2))

            Canvas(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(Unit) {
                        detectTapGestures {
                            if (latestSelection.value != null) {
                                latestOnSelectionChange.value(null)
                            } else {
                                latestOnRequestShowKeyboard.value()
                            }
                        }
                    }
                    .pointerInput(Unit) {
                        var anchorCoord: TerminalCellCoord? = null
                        detectDragGesturesAfterLongPress(
                            onDragStart = { offset ->
                                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                val coord = mapPointToTerminalCell(
                                    offset.x, offset.y, padXPx, padYPx,
                                    latestCellWidthPx.value, latestCellHeightPx.value,
                                    latestActiveRows.value, latestActiveCols.value,
                                )
                                anchorCoord = coord
                                latestOnSelectionChange.value(TerminalSelectionRange(coord, coord))
                            },
                            onDrag = { change, _ ->
                                val start = anchorCoord ?: return@detectDragGesturesAfterLongPress
                                change.consume()
                                val cur = mapPointToTerminalCell(
                                    change.position.x, change.position.y, padXPx, padYPx,
                                    latestCellWidthPx.value, latestCellHeightPx.value,
                                    latestActiveRows.value, latestActiveCols.value,
                                )
                                latestOnSelectionChange.value(TerminalSelectionRange(start, cur))
                            },
                        )
                    }
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            var scrollRemainderPx = 0f
                            var pinchBaseSp: Float? = null
                            var cumulativeZoom = 1f
                            do {
                                val event = awaitPointerEvent()
                                val pressedCount = event.changes.count { it.pressed }
                                if (pressedCount >= 2) {
                                    val baseSp = pinchBaseSp ?: latestClampedSp.value.also {
                                        pinchBaseSp = it
                                        cumulativeZoom = 1f
                                    }
                                    val zoom = event.calculateZoom()
                                    if (zoom.isFinite() && zoom > 0f && abs(zoom - 1f) > 0.005f) {
                                        cumulativeZoom *= zoom
                                        val nextSp = clampTerminalFontSizeSp(baseSp * cumulativeZoom)
                                        if (nextSp != latestClampedSp.value) {
                                            latestOnFontSizeChange.value(nextSp)
                                        }
                                        showZoomToast = true
                                        event.changes.forEach { if (it.positionChanged()) it.consume() }
                                    }
                                } else if (pressedCount == 1 && pinchBaseSp == null && latestSelection.value == null) {
                                    val pointer = event.changes.first()
                                    val dy = pointer.position.y - pointer.previousPosition.y
                                    val rowHeight = latestCellHeightPx.value.coerceAtLeast(1f)
                                    if (abs(dy) > 0.5f) {
                                        scrollRemainderPx += dy
                                        val lineDelta = (scrollRemainderPx / rowHeight).toInt()
                                        if (lineDelta != 0) {
                                            scrollRemainderPx -= lineDelta * rowHeight
                                            latestOnScrollByLines.value(lineDelta)
                                            pointer.consume()
                                        }
                                    }
                                }
                            } while (event.changes.any { it.pressed })
                        }
                    },
            ) {
                drawTerminalGridContent(
                    grid = grid,
                    colors = colors,
                    textMeasurer = textMeasurer,
                    baseMonoStyle = baseMonoStyle,
                    padXPx = padXPx,
                    padYPx = padYPx,
                    cellWidthPx = cellWidthPx,
                    cellHeightPx = cellHeightPx,
                    selection = selection,
                    showCursor = isSessionAlive && grid.cursor.visible && cursorBlinkOn,
                    inputFocused = hardwareFocused || imeFocused,
                )
            }
        }

        if (composingPreviewText.isNotEmpty()) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .padding(spacing.sm)
                    .clip(shapes.ctrl)
                    .background(colors.popupSurface)
                    .border(spacing.hairline, colors.accent, shapes.ctrl)
                    .padding(horizontal = spacing.sm, vertical = spacing.xs),
            ) {
                Text(composingPreviewText, style = typography.monoSm, color = colors.foreground)
            }
        }

        if (selection != null && selection.isNonEmpty) {
            Row(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(spacing.sm)
                    .clip(shapes.pill)
                    .background(colors.popupSurface)
                    .border(spacing.hairline, colors.popupBorder, shapes.pill)
                    .padding(horizontal = spacing.xs, vertical = spacing.xxs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            ) {
                Row(
                    modifier = Modifier
                        .clip(shapes.pill)
                        .background(colors.accent)
                        .clickable(role = Role.Button, onClick = onCopySelection)
                        .padding(horizontal = spacing.md, vertical = spacing.xs),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                ) {
                    Icon(Icons.Outlined.ContentCopy, contentDescription = null, tint = colors.primaryForeground, modifier = Modifier.size(14.dp))
                    Text("复制选中", style = typography.xs, color = colors.primaryForeground)
                }
                Box(
                    modifier = Modifier.size(28.dp).clip(shapes.pill).clickable(role = Role.Button) { onSelectionChange(null) },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Outlined.Close, contentDescription = "取消选区", tint = colors.muted, modifier = Modifier.size(15.dp))
                }
            }
        }

        val scrollOffset = grid?.scrollOffset ?: 0
        if (scrollOffset > 0) {
            Row(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(spacing.md)
                    .clip(shapes.pill)
                    .background(colors.popupSurface)
                    .border(spacing.hairline, colors.popupBorder, shapes.pill)
                    .clickable(role = Role.Button, onClick = onScrollToBottom)
                    .padding(horizontal = spacing.md, vertical = spacing.xs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            ) {
                Icon(Icons.Outlined.ArrowDownward, contentDescription = null, tint = colors.accent, modifier = Modifier.size(14.dp))
                Text("回到底部 ($scrollOffset)", style = typography.xs, color = colors.foreground)
            }
        }

        if (showZoomToast) {
            Box(
                modifier = Modifier
                    .align(Alignment.Center)
                    .clip(shapes.pill)
                    .background(colors.hudSurface)
                    .border(spacing.hairline, colors.hudBorder, shapes.pill)
                    .padding(horizontal = spacing.md, vertical = spacing.xs),
            ) {
                Text(
                    text = String.format(Locale.US, "终端字号 %.1f sp", clampedSp),
                    style = typography.monoSm,
                    color = colors.hudForeground,
                )
            }
        }
    }
}
