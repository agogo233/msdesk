// @author kongweiguang
package com.nndesk.mobile.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.DeviceReachability
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 设备在线/离线状态胶囊，1:1 对齐 `design-mobile.md` §2.2 `successPillBg` 语义绿样式。
 */
@Composable
fun StatusPill(
    reachability: DeviceReachability,
    modifier: Modifier = Modifier,
    offlineDetail: String? = null,
) {
    val colors = NnDeskTheme.colors
    val shapes = NnDeskTheme.shapes
    val typography = NnDeskTheme.typography
    val isOnline = reachability == DeviceReachability.ONLINE

    val (bg, fg) = colors.statusPillColors(isOnline)
    val label = when {
        isOnline -> "在线"
        !offlineDetail.isNullOrBlank() -> "离线 $offlineDetail"
        else -> "离线"
    }

    Row(
        modifier = modifier
            .clip(shapes.pill)
            .background(bg)
            .then(
                if (isOnline) {
                    Modifier.border(1.dp, colors.successPillBorder, shapes.pill)
                } else {
                    Modifier.border(1.dp, colors.border, shapes.pill)
                },
            )
            .padding(horizontal = 8.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Box(
            modifier = Modifier
                .size(6.dp)
                .clip(CircleShape)
                .background(if (isOnline) colors.successDot else colors.subtle),
        )
        Text(
            text = label,
            style = typography.xs.copy(fontWeight = FontWeight.Medium),
            color = fg,
        )
    }
}

/**
 * 轻量网络链路或校验徽标（如 `LAN 直连`、`P2P`、`✓ BLAKE3 已校验`）。
 */
@Composable
fun AccentTagPill(
    text: String,
    modifier: Modifier = Modifier,
    isSuccess: Boolean = false,
    isWarning: Boolean = false,
) {
    val colors = NnDeskTheme.colors
    val bg = when {
        isSuccess -> colors.success.copy(alpha = 0.14f)
        isWarning -> colors.warningSoft
        else -> colors.accentSoft
    }
    val fg = when {
        isSuccess -> colors.success
        isWarning -> colors.warning
        else -> colors.accent
    }
    Box(
        modifier = modifier
            .clip(NnDeskTheme.shapes.pill)
            .background(bg)
            .padding(horizontal = 8.dp, vertical = 2.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = text,
            style = NnDeskTheme.typography.xs.copy(fontWeight = FontWeight.Medium),
            color = fg,
        )
    }
}
