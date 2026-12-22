// @author kongweiguang
package com.nndesk.mobile.ui.session

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.RemoteCursorState
import com.nndesk.mobile.bridge.SessionInteractionMode
import com.nndesk.mobile.theme.NnDeskColorScheme
import com.nndesk.mobile.theme.NnDeskPalette
import com.nndesk.mobile.theme.NnDeskTheme
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * 本地内置高清矢量光标形态分类：当远端尚未下发自定义 RGBA 光标位图或采用标准热区特征时，
 * 提供零延迟、任意倍率锐利无锯齿的本地矢量渲染（标准箭头、文本 I-Beam、手型点击、精准十字）。
 */
enum class BuiltinCursorShape {
    ARROW,
    IBEAM,
    HAND,
    CROSSHAIR,
}

/**
 * 触屏直点模式（`TOUCH`）下点击瞬间的轻量视觉反馈涟漪快照。
 */
@Immutable
data class DirectTouchRippleState(
    val containerX: Float,
    val containerY: Float,
    val progress: Float,
)

/**
 * 0ms 零延迟本地光标与触点反馈叠加层（`CursorOverlay`）：
 * 1. **鼠标指针模式（`POINTER`）**或外接物理鼠标激活时，直接消费本地即时更新的 `(cursorU, cursorV)` 单位坐标，
 *    无需等待网络 RTT 即可在同一 VSync 帧内跟手绘制，且杜绝与远端画面产生双光标叠影；
 * 2. 若协议层已同步有效 RGBA32 自定义光标位图（`RemoteCursorState.rgbaBytes`），按 `shapeId`、尺寸与像素内容缓存转换为
 *    `ImageBitmap` 并严格扣减 `(hotspotX, hotspotY)` 绘制；否则自动渲染内置高对比度矢量光标；
 * 3. **触屏直点模式（`TOUCH`）**与**观看模式（`VIEW_ONLY`）**自动隐藏鼠标指针（`TOUCH` 下可选渲染 `140ms` 触点轻涟漪）；
 * 4. 全程仅消费 `NnDeskTheme.colors.cursorFill / cursorStroke / accent`，零硬编码色值。
 */
@Composable
fun CursorOverlay(
    interactionMode: SessionInteractionMode,
    externalMouseActive: Boolean,
    cursorU: Float,
    cursorV: Float,
    remoteCursor: RemoteCursorState,
    geometry: SessionViewportGeometry,
    touchRipple: DirectTouchRippleState? = null,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val density = LocalDensity.current

    // 仅在鼠标指针模式（或触屏/滚屏模式下插入了蓝牙/USB 物理鼠标且非观看模式）渲染光标。
    // Rust 会将视频内嵌、远端隐藏及重连复位统一映射为 visible=false；shapeId=0
    // 不能重新开启回退箭头，否则 SCK/PipeWire 视频内光标会与本地箭头重影。
    val shouldShowCursor = when (interactionMode) {
        SessionInteractionMode.VIEW_ONLY -> false
        SessionInteractionMode.POINTER -> remoteCursor.visible
        SessionInteractionMode.TOUCH,
        SessionInteractionMode.SCROLL,
        -> externalMouseActive && remoteCursor.visible
    }

    // 像素内容也参与缓存身份，防止同 ID 复用或 epoch 翻转时出现新元数据配旧位图。
    val cachedCustomBitmap = remember(
        remoteCursor.shapeId,
        remoteCursor.width,
        remoteCursor.height,
        remoteCursor.visible,
        remoteCursor.rgbaBytes.contentHashCode(),
    ) {
        if (remoteCursor.visible &&
            remoteCursor.width > 0 &&
            remoteCursor.height > 0 &&
            remoteCursor.rgbaBytes.isNotEmpty()
        ) {
            NnDeskPalette.rgbaBytesToImageBitmap(
                rgbaBytes = remoteCursor.rgbaBytes,
                width = remoteCursor.width,
                height = remoteCursor.height,
            )
        } else {
            null
        }
    }

    val fallbackCursorDpPx = with(density) { 22.dp.toPx() }
    val rippleMaxRadiusPx = with(density) { 20.dp.toPx() }

    if (!shouldShowCursor && touchRipple == null) {
        return
    }

    Canvas(modifier = modifier.fillMaxSize().clipToBounds()) {
        if (touchRipple != null &&
            (interactionMode == SessionInteractionMode.TOUCH || interactionMode == SessionInteractionMode.SCROLL)
        ) {
            drawDirectTouchRipple(
                ripple = touchRipple,
                maxRadiusPx = rippleMaxRadiusPx,
                colors = colors,
            )
        }

        if (!shouldShowCursor || geometry.videoRect.isEmpty) {
            return@Canvas
        }

        val bitmap = cachedCustomBitmap
        if (bitmap != null) {
            val bounds = geometry.computeCursorDrawBounds(
                cursorU = cursorU,
                cursorV = cursorV,
                cursorWidthPx = remoteCursor.width,
                cursorHeightPx = remoteCursor.height,
                hotspotX = remoteCursor.hotspotX,
                hotspotY = remoteCursor.hotspotY,
                minPixelScale = (fallbackCursorDpPx / 32f).coerceAtLeast(0.75f),
            ) ?: return@Canvas

            drawImage(
                image = bitmap,
                dstOffset = IntOffset(bounds.left.roundToInt(), bounds.top.roundToInt()),
                dstSize = IntSize(
                    width = max(bounds.width.roundToInt(), 1),
                    height = max(bounds.height.roundToInt(), 1),
                ),
            )
        } else {
            val (hotspotX, hotspotY) = geometry.unitToContainer(cursorU, cursorV)
            val fallbackKind = inferBuiltinCursorShape(remoteCursor)
            drawBuiltinVectorCursor(
                kind = fallbackKind,
                tipX = hotspotX,
                tipY = hotspotY,
                baseSizePx = fallbackCursorDpPx,
                colors = colors,
            )
        }
    }
}

/**
 * 根据远端光标热点与尺寸特征推断最贴切的内置矢量光标形态（默认标准箭头）。
 */
internal fun inferBuiltinCursorShape(cursor: RemoteCursorState): BuiltinCursorShape {
    if (cursor.width <= 0 || cursor.height <= 0) return BuiltinCursorShape.ARROW
    val hx = cursor.hotspotX
    val hy = cursor.hotspotY
    val cx = cursor.width / 2
    val cy = cursor.height / 2
    return when {
        // I-Beam 文本光标热点通常居中且窄高，或宽高均居中但高显著大于宽
        absDiff(hx, cx) <= 3 && absDiff(hy, cy) <= 3 && cursor.height > cursor.width + 4 ->
            BuiltinCursorShape.IBEAM
        // 十字准星光标宽高接近且热点严格位于几何中心
        absDiff(hx, cx) <= 2 && absDiff(hy, cy) <= 2 && absDiff(cursor.width, cursor.height) <= 4 && hx >= 8 ->
            BuiltinCursorShape.CROSSHAIR
        // 手型链接点击光标指尖热点通常位于顶部偏左中（x 在 20%~45%，y <= 4）
        hy <= 4 && hx in (cursor.width / 5)..(cursor.width / 2) && hx >= 4 ->
            BuiltinCursorShape.HAND
        else -> BuiltinCursorShape.ARROW
    }
}

private fun absDiff(a: Int, b: Int): Int = kotlin.math.abs(a - b)

/**
 * 绘制高对比度内置矢量光标（外层深色抗锯齿描边 + 内层亮白填充，热点 `0.0px` 精确对齐 `(tipX, tipY)`）。
 */
private fun DrawScope.drawBuiltinVectorCursor(
    kind: BuiltinCursorShape,
    tipX: Float,
    tipY: Float,
    baseSizePx: Float,
    colors: NnDeskColorScheme,
) {
    val s = baseSizePx.coerceAtLeast(14f)
    when (kind) {
        BuiltinCursorShape.ARROW -> {
            val path = Path().apply {
                moveTo(tipX, tipY)
                lineTo(tipX, tipY + s * 0.92f)
                lineTo(tipX + s * 0.24f, tipY + s * 0.70f)
                lineTo(tipX + s * 0.40f, tipY + s * 1.04f)
                lineTo(tipX + s * 0.53f, tipY + s * 0.97f)
                lineTo(tipX + s * 0.37f, tipY + s * 0.64f)
                lineTo(tipX + s * 0.66f, tipY + s * 0.64f)
                close()
            }
            drawPath(
                path = path,
                color = colors.cursorStroke,
                style = Stroke(
                    width = max(s * 0.11f, 2f),
                    cap = StrokeCap.Round,
                    join = StrokeJoin.Round,
                ),
            )
            drawPath(path = path, color = colors.cursorFill)
        }

        BuiltinCursorShape.IBEAM -> {
            val halfH = s * 0.48f
            val barW = s * 0.24f
            val strokeOuter = max(s * 0.15f, 3f)
            val strokeInner = max(s * 0.07f, 1.5f)
            fun drawIBeamPass(color: androidx.compose.ui.graphics.Color, strokeWidth: Float) {
                drawLine(
                    color = color,
                    start = Offset(tipX, tipY - halfH),
                    end = Offset(tipX, tipY + halfH),
                    strokeWidth = strokeWidth,
                    cap = StrokeCap.Round,
                )
                drawLine(
                    color = color,
                    start = Offset(tipX - barW, tipY - halfH),
                    end = Offset(tipX + barW, tipY - halfH),
                    strokeWidth = strokeWidth,
                    cap = StrokeCap.Round,
                )
                drawLine(
                    color = color,
                    start = Offset(tipX - barW, tipY + halfH),
                    end = Offset(tipX + barW, tipY + halfH),
                    strokeWidth = strokeWidth,
                    cap = StrokeCap.Round,
                )
            }
            drawIBeamPass(colors.cursorStroke, strokeOuter)
            drawIBeamPass(colors.cursorFill, strokeInner)
        }

        BuiltinCursorShape.HAND -> {
            // 食指指尖精确锚定在 (tipX, tipY)
            val path = Path().apply {
                moveTo(tipX - s * 0.08f, tipY + s * 0.46f)
                lineTo(tipX - s * 0.08f, tipY + s * 0.06f)
                lineTo(tipX, tipY)
                lineTo(tipX + s * 0.09f, tipY + s * 0.06f)
                lineTo(tipX + s * 0.09f, tipY + s * 0.36f)
                lineTo(tipX + s * 0.42f, tipY + s * 0.36f)
                lineTo(tipX + s * 0.46f, tipY + s * 0.84f)
                lineTo(tipX + s * 0.04f, tipY + s * 0.94f)
                lineTo(tipX - s * 0.24f, tipY + s * 0.62f)
                lineTo(tipX - s * 0.16f, tipY + s * 0.50f)
                close()
            }
            drawPath(
                path = path,
                color = colors.cursorStroke,
                style = Stroke(width = max(s * 0.11f, 2f), join = StrokeJoin.Round),
            )
            drawPath(path = path, color = colors.cursorFill)
        }

        BuiltinCursorShape.CROSSHAIR -> {
            val arm = s * 0.45f
            val outer = max(s * 0.14f, 3f)
            val inner = max(s * 0.06f, 1.5f)
            drawLine(colors.cursorStroke, Offset(tipX - arm, tipY), Offset(tipX + arm, tipY), outer, StrokeCap.Round)
            drawLine(colors.cursorStroke, Offset(tipX, tipY - arm), Offset(tipX, tipY + arm), outer, StrokeCap.Round)
            drawLine(colors.cursorFill, Offset(tipX - arm, tipY), Offset(tipX + arm, tipY), inner, StrokeCap.Round)
            drawLine(colors.cursorFill, Offset(tipX, tipY - arm), Offset(tipX, tipY + arm), inner, StrokeCap.Round)
        }
    }
}

private fun DrawScope.drawDirectTouchRipple(
    ripple: DirectTouchRippleState,
    maxRadiusPx: Float,
    colors: NnDeskColorScheme,
) {
    val p = ripple.progress.coerceIn(0f, 1f)
    val alpha = (1f - p) * 0.65f
    if (alpha <= 0.02f) return
    val radius = maxRadiusPx * (0.35f + 0.65f * p)
    val center = Offset(ripple.containerX, ripple.containerY)
    drawCircle(
        color = colors.accent.copy(alpha = alpha * 0.35f),
        radius = radius,
        center = center,
    )
    drawCircle(
        color = colors.primaryForeground.copy(alpha = alpha),
        radius = radius,
        center = center,
        style = Stroke(width = max(maxRadiusPx * 0.10f, 1.5f)),
    )
}
