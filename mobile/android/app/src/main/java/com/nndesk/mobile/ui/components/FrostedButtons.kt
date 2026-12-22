// @author kongweiguang
package com.nndesk.mobile.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.theme.NnDeskTheme


/**
 * 主控台唯一主提交动作按钮（实心苹果蓝 `accent`，强制 `48dp` 触控高度）。
 */
@Composable
fun PrimaryActionButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    isDanger: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val bg = when {
        !enabled -> colors.hover
        isDanger -> colors.danger
        else -> colors.accent
    }
    val fg = if (enabled) colors.primaryForeground else colors.subtle

    Box(
        modifier = modifier
            .defaultMinSize(minHeight = NnDeskTheme.spacing.minTouchTarget)
            .clip(NnDeskTheme.shapes.ctrl)
            .background(bg)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = text,
            style = NnDeskTheme.typography.bodyMedium,
            color = fg,
        )
    }
}
/**
 * 次级轮廓按钮（克制中性描边，不与主操作争抢视觉焦点，满足 `48dp` 触控高度）。
 */
@Composable
fun OutlineActionButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    isDanger: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val fg = when {
        !enabled -> colors.subtle
        isDanger -> colors.danger
        else -> colors.foreground
    }
    val borderColor = if (isDanger && enabled) colors.danger.copy(alpha = 0.45f) else colors.borderStrong
    val bgColor = if (isDanger && enabled) colors.dangerSoft else colors.surface

    Box(
        modifier = modifier
            .defaultMinSize(minHeight = NnDeskTheme.spacing.minTouchTarget)
            .clip(NnDeskTheme.shapes.ctrl)
            .background(bgColor)
            .border(1.dp, borderColor, NnDeskTheme.shapes.ctrl)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 14.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = text,
            style = NnDeskTheme.typography.bodyMedium,
            color = fg,
        )
    }
}
