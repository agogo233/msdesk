// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AddLink
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.SwapHoriz
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.PortForwardPresetUi
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 常用服务一键模板流式胶囊卡片：
 * 覆盖 `Web 5173 / Web 8080 / Web 3000 / SSH 22 / RDP 3389 / MySQL 3306 / Redis 6379`，
 * 点击任意胶囊自动填充远端端口并智能匹配本地空闲监听端口。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PortForwardPresetCard(
    presets: List<PortForwardPresetUi>,
    selectedPresetId: String?,
    onSelectPreset: (PortForwardPresetUi) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shapes.card)
            .background(colors.surface)
            .border(spacing.hairline, colors.border, shapes.card)
            .padding(spacing.md),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            Text(
                text = "常用服务一键模板",
                style = typography.smMedium,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = "点选自动填表",
                style = typography.micro,
                color = colors.muted,
            )
        }

        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            verticalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            presets.forEach { preset ->
                val isSelected = preset.id == selectedPresetId
                Row(
                    modifier = Modifier
                        .height(34.dp)
                        .clip(shapes.pill)
                        .background(if (isSelected) colors.accentSoft else colors.surfaceSubtle)
                        .border(
                            width = spacing.hairline,
                            color = if (isSelected) colors.accent else colors.borderStrong,
                            shape = shapes.pill,
                        )
                        .clickable(role = Role.Button) { onSelectPreset(preset) }
                        .padding(horizontal = spacing.md),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (preset.isWebHttp) {
                        Box(
                            modifier = Modifier
                                .size(6.dp)
                                .clip(shapes.pill)
                                .background(if (isSelected) colors.accent else colors.successDot),
                        )
                    }
                    Text(
                        text = preset.label,
                        style = typography.monoXs,
                        color = if (isSelected) colors.accent else colors.foreground,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/**
 * 自定义「手机本地端口 ↔ 远端目标 IP:端口」配置表单卡片，内置特权端口与端口占用智能推荐条。
 */
@Composable
internal fun PortForwardFormCard(
    nameDraft: String,
    remoteHostDraft: String,
    remotePortDraft: String,
    localPortDraft: String,
    validation: PortForwardFormValidation,
    showValidationErrors: Boolean,
    submitting: Boolean,
    onNameChange: (String) -> Unit,
    onRemoteHostChange: (String) -> Unit,
    onRemotePortChange: (String) -> Unit,
    onLocalPortChange: (String) -> Unit,
    onApplySuggestedLocalPort: (Int) -> Unit,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val spacing = NnDeskTheme.spacing

    val suggestedPort = validation.suggestedLocalPort
    val hasPortConflictOrPrivilegeHint = validation.localPortError != null &&
        suggestedPort != null &&
        localPortDraft.isNotBlank()

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shapes.card)
            .background(colors.surface)
            .border(spacing.hairline, colors.border, shapes.card)
            .padding(spacing.md),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Text(
            text = "新建本地 TCP 映射规则",
            style = typography.smMedium,
            color = colors.foreground,
        )

        OutlinedTextField(
            value = nameDraft,
            onValueChange = { onNameChange(it.take(40)) },
            singleLine = true,
            label = { Text("规则名称（选填，如 Vite 开发服）") },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
            modifier = Modifier.fillMaxWidth(),
        )

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
            verticalAlignment = Alignment.Top,
        ) {
            OutlinedTextField(
                value = remoteHostDraft,
                onValueChange = { onRemoteHostChange(it.take(128)) },
                singleLine = true,
                label = { Text("远端目标 IP") },
                placeholder = { Text("127.0.0.1") },
                isError = showValidationErrors && validation.remoteHostError != null,
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Ascii,
                    imeAction = ImeAction.Next,
                ),
                modifier = Modifier.weight(1.35f),
            )
            OutlinedTextField(
                value = remotePortDraft,
                onValueChange = { onRemotePortChange(sanitizePortDigits(it)) },
                singleLine = true,
                label = { Text("远端端口") },
                placeholder = { Text("5173") },
                isError = showValidationErrors && validation.remotePortError != null,
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Number,
                    imeAction = ImeAction.Next,
                ),
                modifier = Modifier.weight(1f),
            )
        }

        if (showValidationErrors && validation.remoteHostError != null) {
            Text(validation.remoteHostError, style = typography.xs, color = colors.danger)
        }
        if (showValidationErrors && validation.remotePortError != null) {
            Text(validation.remotePortError, style = typography.xs, color = colors.danger)
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shapes.ctrl)
                .background(colors.surfaceSubtle)
                .padding(horizontal = spacing.sm, vertical = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            Icon(
                imageVector = Icons.Outlined.SwapHoriz,
                contentDescription = null,
                tint = colors.accent,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = "手机本机监听 127.0.0.1",
                style = typography.monoXs,
                color = colors.muted,
                modifier = Modifier.weight(1f),
            )
        }

        OutlinedTextField(
            value = localPortDraft,
            onValueChange = { onLocalPortChange(sanitizePortDigits(it)) },
            singleLine = true,
            label = { Text("手机本地监听端口 (1024–65535)") },
            placeholder = { Text("5173") },
            prefix = { Text("127.0.0.1:", style = typography.monoSm, color = colors.muted) },
            isError = (showValidationErrors && validation.localPortError != null) || hasPortConflictOrPrivilegeHint,
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Number,
                imeAction = ImeAction.Done,
            ),
            modifier = Modifier.fillMaxWidth(),
        )

        if (suggestedPort != null && validation.localPortError != null && localPortDraft.isNotBlank()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(shapes.ctrl)
                    .background(colors.warningSoft)
                    .border(spacing.hairline, colors.warning.copy(alpha = 0.4f), shapes.ctrl)
                    .padding(horizontal = spacing.sm, vertical = spacing.xs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Info,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = validation.localPortError.orEmpty(),
                    style = typography.xs,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                Box(
                    modifier = Modifier
                        .clip(shapes.pill)
                        .background(colors.accent)
                        .clickable(role = Role.Button) { onApplySuggestedLocalPort(suggestedPort) }
                        .padding(horizontal = spacing.sm, vertical = 4.dp),
                ) {
                    Text(
                        text = "改用 $suggestedPort",
                        style = typography.micro,
                        color = colors.primaryForeground,
                        maxLines = 1,
                    )
                }
            }
        } else if (showValidationErrors && validation.localPortError != null) {
            Text(validation.localPortError, style = typography.xs, color = colors.danger)
        }

        Button(
            onClick = onSubmit,
            enabled = !submitting,
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.accent,
                contentColor = colors.primaryForeground,
            ),
            modifier = Modifier
                .fillMaxWidth()
                .height(spacing.minTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.AddLink,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(spacing.xs))
            Text(
                text = if (submitting) "正在建立映射隧道…" else "立即开启端口映射",
                style = typography.bodyMedium,
            )
        }
    }
}
