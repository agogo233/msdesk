// @author kongweiguang
package com.nndesk.mobile.ui.console

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.DeviceAppsSectionUi
import com.nndesk.mobile.bridge.RemoteAppItemUi
import com.nndesk.mobile.bridge.filterQuickLaunchApps
import com.nndesk.mobile.theme.NnDeskTheme
import com.nndesk.mobile.ui.components.ConfirmActionDialog

/**
 * 网格单元联合类型：真实/自定义远端应用 或 末尾 `+ 添加应用` 入口。
 */
private sealed interface QuickLaunchGridSlot {
    data class App(val item: RemoteAppItemUi) : QuickLaunchGridSlot
    data object AddCustom : QuickLaunchGridSlot
}

/** 设备维度隔离搜索和弹层，自动刷新只随可用性变化触发。 */
@Composable
internal fun QuickLaunchAppsSection(
    endpointId: String,
    reachable: Boolean,
    columns: Int,
    section: DeviceAppsSectionUi,
    onRefreshApps: () -> Unit,
    onLaunchApp: (RemoteAppItemUi) -> Unit,
    onAddCustomApp: (name: String, executablePath: String, args: List<String>) -> Unit,
    onRemoveCustomApp: (RemoteAppItemUi) -> Unit,
    modifier: Modifier = Modifier,
    autoRefreshOnAppear: Boolean = true,
) {
    val colors = NnDeskTheme.colors
    val spacing = NnDeskTheme.spacing
    val motionAllowed = NnDeskTheme.motionAllowed
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current

    var showAddDialog by rememberSaveable(endpointId) { mutableStateOf(false) }
    var searchQuery by rememberSaveable(endpointId) { mutableStateOf("") }
    var pendingDeleteCustom by remember(endpointId) { mutableStateOf<RemoteAppItemUi?>(null) }

    val normalizedEndpoint = endpointId.trim().lowercase()
    var sawOffline by remember(endpointId) { mutableStateOf(false) }
    LaunchedEffect(normalizedEndpoint, reachable, autoRefreshOnAppear, section.loading) {
        if (!reachable) sawOffline = true
        if (
            autoRefreshOnAppear &&
            reachable &&
            normalizedEndpoint.isNotEmpty() &&
            section.needsAutomaticRefresh(sawOffline)
        ) {
            sawOffline = false
            onRefreshApps()
        }
    }

    val spinAngle = if (section.loading && motionAllowed) {
        val transition = rememberInfiniteTransition(label = "apps-refresh-spin")
        val angle by transition.animateFloat(
            initialValue = 0f,
            targetValue = 360f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 800, easing = LinearEasing),
                repeatMode = RepeatMode.Restart,
            ),
            label = "apps-spin-angle",
        )
        angle
    } else {
        0f
    }

    val mergedApps = section.mergedApps
    val filteredApps = remember(mergedApps, searchQuery) {
        filterQuickLaunchApps(mergedApps, searchQuery)
    }
    val safeCols = columns.coerceIn(2, 3)
    val slots = remember(filteredApps, searchQuery) {
        val base = filteredApps.map { QuickLaunchGridSlot.App(it) }
        if (searchQuery.isBlank()) base + QuickLaunchGridSlot.AddCustom else base
    }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text("常用应用", style = NnDeskTheme.typography.heading, color = colors.foreground)
            Box(
                modifier = Modifier
                    .defaultMinSize(minHeight = spacing.minTouchTarget)
                    .clip(NnDeskTheme.shapes.pill)
                    .clickable(enabled = !section.loading, role = Role.Button, onClick = onRefreshApps),
                contentAlignment = Alignment.CenterEnd,
            ) {
                Row(
                    modifier = Modifier
                        .height(30.dp)
                        .clip(NnDeskTheme.shapes.pill)
                        .background(colors.surface)
                        .border(1.dp, colors.border, NnDeskTheme.shapes.pill)
                        .padding(horizontal = 11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Refresh,
                        contentDescription = null,
                        tint = colors.muted,
                        modifier = Modifier
                            .size(14.dp)
                            .rotate(spinAngle),
                    )
                    Text(
                        text = "刷新应用",
                        style = NnDeskTheme.typography.xs,
                        color = colors.foreground,
                    )
                }
            }
        }

        // 顶部拼音/首字母搜索框（存在任意应用时展示）
        androidx.compose.animation.AnimatedVisibility(visible = mergedApps.size >= 8 || searchQuery.isNotEmpty(),
            enter = androidx.compose.animation.fadeIn(tween(if (motionAllowed) 140 else 0)),
            exit = androidx.compose.animation.fadeOut(tween(if (motionAllowed) 140 else 0))) {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = { searchQuery = it },
                singleLine = true,
                placeholder = {
                    Text(
                        text = "搜索应用",
                        style = NnDeskTheme.typography.xs,
                        color = colors.subtle,
                    )
                },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Rounded.Search,
                        contentDescription = null,
                        tint = colors.muted,
                        modifier = Modifier.size(18.dp),
                    )
                },
                trailingIcon = if (searchQuery.isNotEmpty()) {
                    {
                        Box(
                            modifier = Modifier
                                .defaultMinSize(minWidth = spacing.minTouchTarget, minHeight = spacing.minTouchTarget)
                                .clip(NnDeskTheme.shapes.pill)
                                .clickable(role = Role.Button) { searchQuery = "" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = "清空搜索",
                                tint = colors.muted,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                } else {
                    null
                },
                textStyle = NnDeskTheme.typography.sm.copy(color = colors.foreground),
                shape = NnDeskTheme.shapes.ctrl,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(
                    onSearch = {
                        focusManager.clearFocus()
                        keyboardController?.hide()
                    },
                ),
                modifier = Modifier.fillMaxWidth(),
            )
        }

        val hint = when {
            !reachable -> "设备离线，可管理自定义路径"
            !section.errorMessage.isNullOrBlank() -> "${section.errorMessage} · 点击刷新应用重试"
            mergedApps.isEmpty() && !section.loading && !autoRefreshOnAppear && !section.hasLoadedOnce -> "点击「刷新应用」验证后加载电脑应用"
            mergedApps.isEmpty() && section.hasLoadedOnce -> "未发现应用"
            else -> null
        }
        if (hint != null) Text(hint, style = NnDeskTheme.typography.xs, color = colors.muted)
        if (searchQuery.isNotBlank() && filteredApps.isEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(NnDeskTheme.shapes.ctrl)
                    .background(colors.surface)
                    .border(1.dp, colors.border, NnDeskTheme.shapes.ctrl)
                    .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "未找到匹配「${searchQuery.trim()}」的应用",
                    style = NnDeskTheme.typography.xs,
                    color = colors.muted,
                    modifier = Modifier.weight(1f),
                )
                Box(
                    modifier = Modifier
                        .defaultMinSize(minWidth = spacing.minTouchTarget, minHeight = spacing.minTouchTarget)
                        .clip(NnDeskTheme.shapes.ctrl)
                        .clickable(role = Role.Button) {
                            searchQuery = ""
                            focusManager.clearFocus()
                            keyboardController?.hide()
                        }
                        .padding(horizontal = 10.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = "清空搜索",
                        style = NnDeskTheme.typography.xs,
                        color = colors.accent,
                    )
                }
            }
        }

        // 跟随外层页面滚动。
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            slots.chunked(safeCols).forEach { rowSlots ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    rowSlots.forEach { slot ->
                        when (slot) {
                            is QuickLaunchGridSlot.App -> QuickLaunchAppTile(
                                app = slot.item,
                                dimmed = !reachable,
                                onClick = { onLaunchApp(slot.item) },
                                onLongClick = if (slot.item.isCustom) {
                                    { pendingDeleteCustom = slot.item }
                                } else {
                                    null
                                },
                                modifier = Modifier.weight(1f),
                            )

                            QuickLaunchGridSlot.AddCustom -> AddCustomAppTile(
                                onClick = { showAddDialog = true },
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                    repeat(safeCols - rowSlots.size) {
                        Spacer(modifier = Modifier.weight(1f))
                    }
                }
            }
        }
    }

    if (showAddDialog) {
        AddCustomRemoteAppDialog(
            onConfirm = { name, path, args ->
                onAddCustomApp(name, path, args)
                showAddDialog = false
            },
            onDismiss = { showAddDialog = false },
        )
    }

    pendingDeleteCustom?.let { target ->
        ConfirmActionDialog(
            title = "移除自定义应用",
            message = "确定从常用应用中移除「${target.name}」吗？远端电脑上的原程序不受影响。",
            confirmLabel = "移除",
            onConfirm = {
                onRemoveCustomApp(target)
                pendingDeleteCustom = null
            },
            onDismiss = { pendingDeleteCustom = null },
        )
    }
}
