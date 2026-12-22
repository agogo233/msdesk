// @author kongweiguang
package com.nndesk.mobile.ui.tools

import android.view.KeyEvent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import com.nndesk.mobile.bridge.TerminalCellUi
import com.nndesk.mobile.bridge.TerminalColorSpec
import com.nndesk.mobile.bridge.TerminalGridUiSnapshot
import com.nndesk.mobile.theme.NnDeskColorScheme
import com.nndesk.mobile.theme.NnDeskPalette

/**
 * 在 [DrawScope] 内分层绘制网格背景色块、选区高亮、字符字形、下划线/删除线与光标。
 *
 * 设计约束：逐格锚定列坐标并跳过东亚双宽字符 `wideSpacer` 占位格，杜绝中英混排时右侧列偏移。
 */
internal fun DrawScope.drawTerminalGridContent(
    grid: TerminalGridUiSnapshot,
    colors: NnDeskColorScheme,
    textMeasurer: TextMeasurer,
    baseMonoStyle: TextStyle,
    padXPx: Float,
    padYPx: Float,
    cellWidthPx: Float,
    cellHeightPx: Float,
    selection: TerminalSelectionRange?,
    showCursor: Boolean,
    inputFocused: Boolean,
) {
    val rows = grid.rows
    val cols = grid.cols
    val underlineStroke = (cellHeightPx * 0.06f).coerceAtLeast(1.2f)

    for (r in 0 until rows) {
        val rowCells = grid.visibleLines.getOrNull(r).orEmpty()
        val topY = padYPx + r * cellHeightPx
        if (topY > size.height) break

        var c = 0
        while (c < cols) {
            val cell = rowCells.getOrNull(c) ?: TerminalCellUi()
            if (cell.wideSpacer) {
                c++
                continue
            }
            val spanCols = if (cell.wide) 2 else 1
            val leftX = padXPx + c * cellWidthPx
            val widthPx = cellWidthPx * spanCols

            val isCursorCell = showCursor && grid.cursor.row == r && grid.cursor.col == c
            val isSelected = selection?.contains(r, c) == true ||
                (spanCols == 2 && selection?.contains(r, c + 1) == true)

            val (fgBase, bgFill) = resolveTerminalCellPair(
                cell = cell,
                scheme = colors,
                isCursorBlock = isCursorCell && inputFocused,
                isSelected = isSelected,
            )

            if (bgFill != null) {
                drawRect(
                    color = bgFill,
                    topLeft = Offset(leftX, topY),
                    size = Size(widthPx + 0.5f, cellHeightPx + 0.5f),
                )
            }

            if (isCursorCell && !inputFocused) {
                drawRect(
                    color = colors.termCursor,
                    topLeft = Offset(leftX + 0.5f, topY + 0.5f),
                    size = Size(
                        width = (widthPx - 1f).coerceAtLeast(2f),
                        height = (cellHeightPx - 1f).coerceAtLeast(2f),
                    ),
                    style = Stroke(width = underlineStroke),
                )
            }

            val glyph = cell.text
            if (glyph.isNotEmpty() && glyph != " " && glyph.any { it > ' ' }) {
                val fg = if (cell.dim) fgBase.copy(alpha = 0.68f) else fgBase
                val cellStyle = baseMonoStyle.copy(
                    color = fg,
                    fontWeight = if (cell.bold) FontWeight.Bold else FontWeight.Normal,
                    fontStyle = if (cell.italic) FontStyle.Italic else FontStyle.Normal,
                )
                drawText(
                    textMeasurer = textMeasurer,
                    text = glyph,
                    topLeft = Offset(leftX, topY),
                    style = cellStyle,
                    softWrap = false,
                    maxLines = 1,
                )
            }

            if (cell.underline) {
                val lineY = topY + cellHeightPx - underlineStroke
                drawLine(
                    color = fgBase,
                    start = Offset(leftX, lineY),
                    end = Offset(leftX + widthPx, lineY),
                    strokeWidth = underlineStroke,
                )
            }
            if (cell.strikethrough) {
                val midY = topY + cellHeightPx * 0.52f
                drawLine(
                    color = fgBase,
                    start = Offset(leftX, midY),
                    end = Offset(leftX + widthPx, midY),
                    strokeWidth = underlineStroke,
                )
            }

            c += spanCols
        }
    }
}

/**
 * 复用 [NnDeskPalette.resolveTerminalColor] 解析单元格前景色与可选非默认背景色，支持反显、光标块与选区覆盖。
 */
private fun resolveTerminalCellPair(
    cell: TerminalCellUi,
    scheme: NnDeskColorScheme,
    isCursorBlock: Boolean,
    isSelected: Boolean,
): Pair<Color, Color?> {
    var fg = NnDeskPalette.resolveTerminalColor(cell.fg, isForeground = true, scheme = scheme)
    var bg: Color? = if (cell.bg == TerminalColorSpec.Default) {
        null
    } else {
        NnDeskPalette.resolveTerminalColor(cell.bg, isForeground = false, scheme = scheme)
    }

    if (cell.inverse) {
        val actualBg = bg ?: scheme.termBg
        bg = fg
        fg = actualBg
    }
    if (isCursorBlock) {
        bg = scheme.termCursor
        fg = scheme.primaryForeground
    } else if (isSelected) {
        bg = scheme.termSelection
    }
    return fg to bg
}

/** 将 Android `KeyEvent` 原生键码映射为 [encodeTerminalSpecialKey] 识别的标准键名。 */
internal fun mapNativeKeyCodeName(nativeCode: Int): String? = when (nativeCode) {
    KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> "enter"
    KeyEvent.KEYCODE_DEL -> "backspace"
    KeyEvent.KEYCODE_FORWARD_DEL -> "forward_del"
    KeyEvent.KEYCODE_TAB -> "tab"
    KeyEvent.KEYCODE_ESCAPE -> "escape"
    KeyEvent.KEYCODE_DPAD_UP -> "dpad_up"
    KeyEvent.KEYCODE_DPAD_DOWN -> "dpad_down"
    KeyEvent.KEYCODE_DPAD_LEFT -> "dpad_left"
    KeyEvent.KEYCODE_DPAD_RIGHT -> "dpad_right"
    KeyEvent.KEYCODE_MOVE_HOME -> "move_home"
    KeyEvent.KEYCODE_MOVE_END -> "move_end"
    KeyEvent.KEYCODE_INSERT -> "insert"
    KeyEvent.KEYCODE_PAGE_UP -> "page_up"
    KeyEvent.KEYCODE_PAGE_DOWN -> "page_down"
    KeyEvent.KEYCODE_F1 -> "f1"
    KeyEvent.KEYCODE_F2 -> "f2"
    KeyEvent.KEYCODE_F3 -> "f3"
    KeyEvent.KEYCODE_F4 -> "f4"
    KeyEvent.KEYCODE_F5 -> "f5"
    KeyEvent.KEYCODE_F6 -> "f6"
    KeyEvent.KEYCODE_F7 -> "f7"
    KeyEvent.KEYCODE_F8 -> "f8"
    KeyEvent.KEYCODE_F9 -> "f9"
    KeyEvent.KEYCODE_F10 -> "f10"
    KeyEvent.KEYCODE_F11 -> "f11"
    KeyEvent.KEYCODE_F12 -> "f12"
    else -> null
}
