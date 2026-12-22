// @author kongweiguang
package com.nndesk.mobile.ui.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AutoAwesome
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.NetworkCheck
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nndesk.mobile.bridge.AiPromptRoleUi
import com.nndesk.mobile.bridge.LinkDiagHealthUi
import com.nndesk.mobile.bridge.LinkDiagnosisUi
import com.nndesk.mobile.bridge.PeerNetEnvUi
import com.nndesk.mobile.bridge.ProxyRuleFlavorUi
import com.nndesk.mobile.theme.NnDeskTheme
import kotlinx.coroutines.delay

/**
 * 跨页面共享的白话链路诊断卡片（供会话控制中心连接头栏展开区与「我的」页网络体检复用）。
 *
 * 设计原因与小屏极简取舍：
 * 1. 去套娃扁平层级：外层单层弱底面（无重边框叠套），结论区仅用左侧状态点与色调衬底表达健康级别；
 * 2. 按 `suggestGuides` 智能折叠：直连健康时默认收起代理规则/AI 角色切换行，减少半屏噪音，点按仍可展开复制；
 * 3. 零截断 + 瞬时确认：双按钮精炼为「复制直连规则 | 复制 AI 提示词」，点击后原位 `1.5s` 变为 `✓ 已复制`，
 *    全部独立可点元素严格满足 `>= 48.dp` 热区与 100% `NnDeskTheme` 令牌。
 */
@Composable
fun LinkDiagnosisCard(
    diagnosis: LinkDiagnosisUi?,
    loading: Boolean,
    onRunDiagnosis: () -> Unit,
    onCopyProxyRules: (label: String, rules: String) -> Unit,
    onCopyAiPrompt: (label: String, prompt: String) -> Unit,
    modifier: Modifier = Modifier,
    title: String = "白话链路诊断",
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics
    val transitionMs = NnDeskTheme.motion.transitionDurationMs

    var ruleFlavor by rememberSaveable { mutableStateOf(ProxyRuleFlavorUi.CLASH_MIHOMO) }
    var aiRole by rememberSaveable { mutableStateOf(AiPromptRoleUi.CHAT) }
    var guidesExpanded by rememberSaveable(diagnosis?.suggestGuides) {
        mutableStateOf(diagnosis?.suggestGuides == true)
    }
    var copiedSlot by rememberSaveable { mutableStateOf<String?>(null) }

    LaunchedEffect(copiedSlot) {
        if (copiedSlot != null) {
            delay(COPY_CONFIRM_MS)
            copiedSlot = null
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shapes.ctrl)
            .background(colors.surfaceSubtle)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // 顶栏：标题 + 重新检测按钮
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier.weight(1f),
            ) {
                Icon(
                    imageVector = Icons.Outlined.NetworkCheck,
                    contentDescription = null,
                    tint = colors.accent,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = diagnosis?.pathLabel?.ifBlank { title } ?: title,
                    style = typography.smMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            Row(
                modifier = Modifier
                    .defaultMinSize(minWidth = metrics.minTouchTarget, minHeight = metrics.minTouchTarget)
                    .clip(shapes.ctrl)
                    .clickable(enabled = !loading, role = Role.Button, onClick = onRunDiagnosis)
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (loading) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                        color = colors.accent,
                    )
                } else {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = null,
                        tint = colors.accent,
                        modifier = Modifier.size(15.dp),
                    )
                }
                Text(
                    text = when {
                        loading -> "检测中…"
                        diagnosis == null -> "开始体检"
                        else -> "重新检测"
                    },
                    style = typography.xs,
                    color = if (loading) colors.subtle else colors.accent,
                    maxLines = 1,
                )
            }
        }

        if (diagnosis == null) {
            Text(
                text = if (loading) {
                    "正在检测 NAT 类型、IPv6 可达性、TUN 代理与链路延迟…"
                } else {
                    "点击「开始体检」一键排查中继原因、NAT/TUN 冲突，并生成专属代理直连规则与 AI 排障提示词。"
                },
                style = typography.xs,
                color = colors.muted,
            )
            return
        }

        // 扁平白话结论区（无套娃外边框）
        val levelTint = when (diagnosis.level) {
            LinkDiagHealthUi.GOOD -> colors.success
            LinkDiagHealthUi.WARNING -> colors.warning
            LinkDiagHealthUi.CRITICAL -> colors.danger
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shapes.sm)
                .background(colors.surface)
                .padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(shapes.pill)
                        .background(levelTint),
                )
                Text(
                    text = diagnosis.headline.ifBlank { "链路体检已完成" },
                    style = typography.bodyMedium,
                    color = colors.foreground,
                )
            }
            if (diagnosis.detail.isNotBlank()) {
                Text(text = diagnosis.detail, style = typography.xs, color = colors.muted)
            }
            val metricsLine = diagnosis.metricsSummary()
            if (metricsLine.isNotEmpty()) {
                Text(text = metricsLine, style = typography.monoXs, color = colors.muted)
            }
            Text(
                text = formatEnvBrief("本端", diagnosis.localEnv) +
                    if (diagnosis.hasRemotePeer &&
                        diagnosis.remoteEnv.natLabelZh.isNotBlank() &&
                        diagnosis.remoteAddr != null
                    ) {
                        " · " + formatEnvBrief("对端", diagnosis.remoteEnv)
                    } else {
                        ""
                    },
                style = typography.micro,
                color = colors.muted,
            )
        }

        // 直连健康时默认折叠高级工具，保持卡片极简清爽；异常时自动展开
        if (!diagnosis.suggestGuides) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = metrics.minTouchTarget)
                    .clip(shapes.sm)
                    .clickable(role = Role.Button) { guidesExpanded = !guidesExpanded }
                    .padding(horizontal = 4.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = if (guidesExpanded) "收起代理规则与 AI 工具 ▴" else "代理直连规则 / AI 排障工具 ▾",
                    style = typography.xs,
                    color = colors.accent,
                )
            }
        }

        AnimatedVisibility(
            visible = guidesExpanded || diagnosis.suggestGuides,
            enter = expandVertically(tween(transitionMs)) + fadeIn(tween(transitionMs)),
            exit = shrinkVertically(tween(transitionMs)) + fadeOut(tween(transitionMs)),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    ProxyRuleFlavorUi.entries.forEach { flavor ->
                        val selected = flavor == ruleFlavor
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = metrics.minTouchTarget)
                                .clip(shapes.sm)
                                .background(if (selected) colors.selected else colors.surface)
                                .clickable(role = Role.Tab) { ruleFlavor = flavor }
                                .padding(horizontal = 4.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = flavor.label,
                                style = typography.micro,
                                color = if (selected) colors.accent else colors.muted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    AiPromptRoleUi.entries.forEach { role ->
                        val selected = role == aiRole
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = metrics.minTouchTarget)
                                .clip(shapes.sm)
                                .background(if (selected) colors.selected else colors.surface)
                                .clickable(role = Role.Tab) { aiRole = role }
                                .padding(horizontal = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = role.label,
                                style = typography.micro,
                                color = if (selected) colors.accent else colors.muted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                val rulesText = diagnosis.proxyRulesFor(ruleFlavor)
                val promptText = diagnosis.aiPromptFor(aiRole)
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    DiagnosisCopyButton(
                        icon = if (copiedSlot == SLOT_RULES) Icons.Outlined.Check else Icons.Outlined.ContentCopy,
                        label = if (copiedSlot == SLOT_RULES) "已复制" else "复制直连规则",
                        confirmed = copiedSlot == SLOT_RULES,
                        enabled = rulesText.isNotEmpty(),
                        onClick = {
                            copiedSlot = SLOT_RULES
                            onCopyProxyRules("${ruleFlavor.label} 代理规则", rulesText)
                        },
                        modifier = Modifier.weight(1f),
                    )
                    DiagnosisCopyButton(
                        icon = if (copiedSlot == SLOT_PROMPT) Icons.Outlined.Check else Icons.Outlined.AutoAwesome,
                        label = if (copiedSlot == SLOT_PROMPT) "已复制" else "复制 AI 提示词",
                        confirmed = copiedSlot == SLOT_PROMPT,
                        enabled = promptText.isNotEmpty(),
                        onClick = {
                            copiedSlot = SLOT_PROMPT
                            onCopyAiPrompt("AI 排障提示词", promptText)
                        },
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

@Composable
private fun DiagnosisCopyButton(
    icon: ImageVector,
    label: String,
    confirmed: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val shapes = NnDeskTheme.shapes
    val metrics = NnDeskTheme.metrics

    Row(
        modifier = modifier
            .heightIn(min = metrics.minTouchTarget)
            .clip(shapes.ctrl)
            .background(if (confirmed) colors.selected else colors.surface)
            .border(metrics.hairline, if (confirmed) colors.success else colors.borderStrong, shapes.ctrl)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = when {
                !enabled -> colors.subtle
                confirmed -> colors.success
                else -> colors.accent
            },
            modifier = Modifier.size(14.dp),
        )
        Text(
            text = label,
            style = typography.xs,
            color = when {
                !enabled -> colors.subtle
                confirmed -> colors.success
                else -> colors.foreground
            },
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private fun formatEnvBrief(prefix: String, env: PeerNetEnvUi): String {
    val tags = buildList {
        if (env.natLabelZh.isNotBlank()) add(env.natLabelZh)
        if (env.hasGlobalIpv6) add("IPv6")
        env.tunInterface?.let { add("TUN:$it") }
        if (env.proxyDetected) add("代理")
        if (env.hwEncode) add("硬编")
    }
    return "$prefix ${tags.joinToString("/").ifEmpty { "常规网络" }}"
}

private const val COPY_CONFIRM_MS: Long = 1_500L
private const val SLOT_RULES: String = "rules"
private const val SLOT_PROMPT: String = "prompt"
