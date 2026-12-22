// @author kongweiguang
package com.nndesk.mobile.ui.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.theme.NnDeskTheme
import kotlinx.coroutines.delay

private const val INFO_BANNER_AUTO_DISMISS_MS = 2_400L
private const val ERROR_BANNER_AUTO_DISMISS_MS = 4_000L

/**
 * 悬浮叠层式实心底提示条：
 * 1. 先铺设不透明 `colors.surface` 基底（错误态再叠 `colors.dangerSoft`），彻底消除底层卡片文字穿透重影；
 * 2. 普通提示 `2400ms`、错误提示 `4000ms` 自动平滑消失，亦支持手动点击关闭；
 * 3. 叠层渲染不参与下方列表测量流，保证零布局抖动。
 */
@Composable
fun StableTopBanner(
    message: String?,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    isError: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val duration = NnDeskTheme.motion.transitionDurationMs
    val latestOnDismiss by rememberUpdatedState(onDismiss)

    LaunchedEffect(message, isError) {
        if (!message.isNullOrBlank()) {
            delay(if (isError) ERROR_BANNER_AUTO_DISMISS_MS else INFO_BANNER_AUTO_DISMISS_MS)
            latestOnDismiss()
        }
    }

    AnimatedVisibility(
        visible = !message.isNullOrBlank(),
        enter = fadeIn(animationSpec = tween(duration)),
        exit = fadeOut(animationSpec = tween(duration)),
        modifier = modifier,
    ) {
        val borderColor = if (isError) colors.danger.copy(alpha = 0.45f) else colors.borderStrong
        val textColor = if (isError) colors.danger else colors.foreground
        val shape = NnDeskTheme.shapes.ctrl

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 6.dp)
                .shadow(elevation = 4.dp, shape = shape)
                .clip(shape)
                .background(colors.surface)
                .then(
                    if (isError) Modifier.background(colors.dangerSoft) else Modifier,
                )
                .border(1.dp, borderColor, shape)
                .padding(start = 14.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = message.orEmpty(),
                style = NnDeskTheme.typography.smMedium,
                color = textColor,
                modifier = Modifier
                    .weight(1f)
                    .padding(vertical = 6.dp),
            )
            Box(
                modifier = Modifier
                    .defaultMinSize(
                        minWidth = NnDeskTheme.spacing.minTouchTarget,
                        minHeight = NnDeskTheme.spacing.minTouchTarget,
                    )
                    .clickable(onClick = onDismiss),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "关闭提示",
                    tint = colors.muted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}
