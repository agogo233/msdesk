// @author kongweiguang
package com.nndesk.mobile.ui.tools

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nndesk.mobile.bridge.FakePortForwardController
import com.nndesk.mobile.bridge.PortForwardController
import com.nndesk.mobile.bridge.PortForwardPresetUi
import com.nndesk.mobile.bridge.PortForwardTunnelUi
import com.nndesk.mobile.bridge.PortForwardUiState
import com.nndesk.mobile.theme.NnDeskTheme

/**
 * 「端口映射」独立全屏页 / 远控会话内 `380.dp` 右侧滑出抽屉：
 * - 签名严格对齐 `navigation` 与 `FileTransferScreen` 契约；
 * - 提供 `Web 5173 / 8080 / 3000 / SSH 22 / RDP 3389 / MySQL 3306 / Redis 6379` 常用服务一键模板胶囊；
 * - 支持自定义「手机本地端口 ↔ 远端目标 IP:端口（默认 `127.0.0.1`）」、特权端口与冲突智能推荐；
 * - 实时展示活跃隧道（`127.0.0.1:<localPort> → <remote>` 胶囊、一键复制地址、HTTP 端口调起手机浏览器预览、一键断开移除）。
 */
@Composable
fun PortForwardScreen(
    controller: PortForwardController,
    onBack: () -> Unit,
    inSessionDrawer: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val uiState by controller.state.collectAsStateWithLifecycle()
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing
    val focusManager = LocalFocusManager.current

    val initialPreset = uiState.presets.firstOrNull()
    var selectedPresetId by rememberSaveable { mutableStateOf(initialPreset?.id) }
    var nameDraft by rememberSaveable { mutableStateOf(initialPreset?.serviceTitle.orEmpty()) }
    var remoteHostDraft by rememberSaveable {
        mutableStateOf(initialPreset?.defaultRemoteHost ?: PortForwardPresetUi.DEFAULT_LOOPBACK_HOST)
    }
    var remotePortDraft by rememberSaveable {
        mutableStateOf(initialPreset?.remotePort?.toString() ?: "5173")
    }
    var localPortDraft by rememberSaveable {
        val initPort = initialPreset?.remotePort ?: 5173
        mutableStateOf(controller.suggestLocalPort(initPort).toString())
    }
    var localPortCustomized by rememberSaveable { mutableStateOf(false) }
    var showValidationErrors by remember { mutableStateOf(false) }

    BackHandler(enabled = true, onBack = onBack)

    val validation = remember(
        nameDraft,
        remoteHostDraft,
        remotePortDraft,
        localPortDraft,
        uiState.tunnels,
        uiState.lastPortCheck,
    ) {
        validatePortForwardForm(
            nameDraft = nameDraft,
            remoteHostDraft = remoteHostDraft,
            remotePortDraft = remotePortDraft,
            localPortDraft = localPortDraft,
            existingTunnels = uiState.tunnels,
            portCheckProvider = { candidatePort ->
                val cached = uiState.lastPortCheck
                if (cached != null && cached.requestedPort == candidatePort) {
                    cached
                } else {
                    null
                }
            },
        )
    }

    val panelContent: @Composable (Modifier) -> Unit = { panelModifier ->
        Column(modifier = panelModifier.background(colors.background)) {
            PortForwardHeaderBar(
                uiState = uiState,
                inSessionDrawer = inSessionDrawer,
                onBack = onBack,
                onRefresh = controller::refreshTunnels,
            )

            PortForwardNoticeBanner(
                uiState = uiState,
                onDismiss = controller::dismissMessage,
            )

            LazyColumn(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
                contentPadding = PaddingValues(
                    horizontal = spacing.md,
                    vertical = spacing.md,
                ),
                verticalArrangement = Arrangement.spacedBy(spacing.md),
            ) {
                item(key = "presets") {
                    PortForwardPresetCard(
                        presets = uiState.presets,
                        selectedPresetId = selectedPresetId,
                        onSelectPreset = { preset ->
                            selectedPresetId = preset.id
                            nameDraft = preset.serviceTitle
                            remoteHostDraft = preset.defaultRemoteHost
                            remotePortDraft = preset.remotePort.toString()
                            val check = controller.checkLocalPort(preset.suggestedLocalPort)
                            localPortDraft = (if (check.available) preset.suggestedLocalPort else check.suggestedPort)
                                .toString()
                            localPortCustomized = false
                            showValidationErrors = false
                        },
                    )
                }

                item(key = "form") {
                    PortForwardFormCard(
                        nameDraft = nameDraft,
                        remoteHostDraft = remoteHostDraft,
                        remotePortDraft = remotePortDraft,
                        localPortDraft = localPortDraft,
                        validation = validation,
                        showValidationErrors = showValidationErrors,
                        submitting = uiState.submitting,
                        onNameChange = { nameDraft = it },
                        onRemoteHostChange = {
                            remoteHostDraft = it
                            selectedPresetId = null
                        },
                        onRemotePortChange = { nextRemotePort ->
                            remotePortDraft = nextRemotePort
                            selectedPresetId = null
                            val parsed = nextRemotePort.toIntOrNull()
                            if (!localPortCustomized && parsed != null && parsed in MIN_TCP_PORT..MAX_TCP_PORT) {
                                localPortDraft = controller.suggestLocalPort(parsed).toString()
                            }
                        },
                        onLocalPortChange = { nextLocalPort ->
                            localPortDraft = nextLocalPort
                            localPortCustomized = true
                            val parsed = nextLocalPort.toIntOrNull()
                            if (parsed != null && parsed in MIN_TCP_PORT..MAX_TCP_PORT) {
                                controller.checkLocalPort(parsed)
                            }
                        },
                        onApplySuggestedLocalPort = { suggested ->
                            localPortDraft = suggested.toString()
                            controller.checkLocalPort(suggested)
                            showValidationErrors = false
                        },
                        onSubmit = {
                            val liveValidation = validatePortForwardForm(
                                nameDraft = nameDraft,
                                remoteHostDraft = remoteHostDraft,
                                remotePortDraft = remotePortDraft,
                                localPortDraft = localPortDraft,
                                existingTunnels = uiState.tunnels,
                                portCheckProvider = controller::checkLocalPort,
                            )
                            if (!liveValidation.isValid) {
                                showValidationErrors = true
                                return@PortForwardFormCard
                            }
                            showValidationErrors = false
                            focusManager.clearFocus()
                            controller.addTunnel(
                                name = liveValidation.normalizedName,
                                localPort = liveValidation.localPort,
                                remoteHost = liveValidation.normalizedRemoteHost,
                                remotePort = liveValidation.remotePort,
                            )
                            val nextFree = controller.suggestLocalPort(liveValidation.remotePort)
                            if (nextFree != liveValidation.localPort) {
                                localPortDraft = nextFree.toString()
                            }
                        },
                    )
                }

                item(key = "tunnels-header") {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "活跃映射隧道 (${uiState.tunnels.size})",
                            style = typography.smMedium,
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                        if (uiState.tunnels.isNotEmpty()) {
                            Text(
                                text = "本地仅绑定 127.0.0.1 回环防外网暴露",
                                style = typography.micro,
                                color = colors.muted,
                            )
                        }
                    }
                }

                if (uiState.tunnels.isEmpty()) {
                    item(key = "empty-tunnels") {
                        EmptyPortForwardState()
                    }
                } else {
                    items(
                        items = uiState.tunnels,
                        key = { it.ruleId },
                    ) { tunnel ->
                        PortForwardTunnelCard(
                            tunnel = tunnel,
                            onCopyAddress = { controller.copyLocalAddress(tunnel) },
                            onOpenInBrowser = { controller.openInBrowser(tunnel) },
                            onToggleEnabled = { controller.setTunnelEnabled(tunnel.ruleId, !tunnel.enabled) },
                            onRemove = { controller.removeTunnel(tunnel.ruleId) },
                        )
                    }
                }
            }
        }
    }

    if (inSessionDrawer) {
        val drawerShape = RoundedCornerShape(topStart = 20.dp, bottomStart = 20.dp)
        val rightDrawerCutoutInsets =
            WindowInsets.displayCutout.only(WindowInsetsSides.End + WindowInsetsSides.Vertical)
        val rightDrawerNavInsets =
            WindowInsets.navigationBars.only(WindowInsetsSides.End + WindowInsetsSides.Bottom)
        panelContent(
            modifier
                .width(spacing.fileDrawerWidth)
                .fillMaxHeight()
                .clip(drawerShape)
                .background(colors.background)
                .border(spacing.hairline, colors.popupBorder, drawerShape)
                .windowInsetsPadding(rightDrawerCutoutInsets)
                .windowInsetsPadding(rightDrawerNavInsets)
                .imePadding(),
        )
    } else {
        panelContent(
            modifier
                .fillMaxSize()
                .background(colors.sidebar)
                .statusBarsPadding()
                .displayCutoutPadding()
                .navigationBarsPadding()
                .imePadding(),
        )
    }
}

/** 端口映射顶部标题栏：展示受控电脑名称、活跃监听计数与手动刷新入口。 */
@Composable
private fun PortForwardHeaderBar(
    uiState: PortForwardUiState,
    inSessionDrawer: Boolean,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
) {
    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing
    val activeCount = uiState.tunnels.count { it.enabled }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(if (inSessionDrawer) 48.dp else spacing.topBarHeight)
            .background(colors.sidebar)
            .border(width = spacing.hairline, color = colors.border),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(role = Role.Button, onClick = onBack),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (inSessionDrawer) Icons.Outlined.Close else Icons.AutoMirrored.Outlined.ArrowBack,
                contentDescription = if (inSessionDrawer) "关闭端口映射抽屉" else "返回",
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }

        Column(modifier = Modifier.weight(1f).padding(horizontal = spacing.xs)) {
            Text(
                text = "${uiState.peerName} · 端口映射",
                style = typography.heading,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = if (activeCount > 0) "$activeCount 条本地 TCP 隧道监听中" else "映射远端服务至手机 127.0.0.1",
                style = typography.micro,
                color = colors.muted,
                maxLines = 1,
            )
        }

        Box(
            modifier = Modifier
                .size(spacing.minTouchTarget)
                .clickable(role = Role.Button, onClick = onRefresh),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.Refresh,
                contentDescription = "刷新端口映射状态",
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** 顶部轻量连接/复制/错误提示条。 */
@Composable
private fun PortForwardNoticeBanner(
    uiState: PortForwardUiState,
    onDismiss: () -> Unit,
) {
    val error = uiState.errorMessage
    val status = uiState.statusMessage
    if (!uiState.connecting && error.isNullOrBlank() && status.isNullOrBlank()) return

    val colors = NnDeskTheme.colors
    val typography = NnDeskTheme.typography
    val spacing = NnDeskTheme.spacing
    val isError = !error.isNullOrBlank()
    val bg = if (isError) colors.dangerSoft else colors.accentSoft
    val fg = if (isError) colors.danger else colors.foreground

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(bg)
            .border(spacing.hairline, colors.border)
            .padding(horizontal = spacing.md, vertical = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        if (uiState.connecting) {
            CircularProgressIndicator(
                strokeWidth = 2.dp,
                color = colors.accent,
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = error ?: status ?: "正在建立免视频加密隧道…",
            style = typography.xs,
            color = fg,
            modifier = Modifier.weight(1f),
        )
        if (!uiState.connecting) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "关闭提示",
                tint = colors.muted,
                modifier = Modifier
                    .size(16.dp)
                    .clickable(role = Role.Button, onClick = onDismiss),
            )
        }
    }
}

@Preview(showBackground = true, widthDp = 390, heightDp = 760)
@Composable
private fun PortForwardScreenPreview() {
    NnDeskTheme {
        PortForwardScreen(
            controller = remember {
                FakePortForwardController(
                    initialTunnels = listOf(
                        PortForwardTunnelUi(
                            ruleId = "pf-demo-1",
                            name = "Vite Web 开发服",
                            localPort = 5173,
                            remotePort = 5173,
                            activeConnections = 2,
                            totalConnections = 14,
                            bytesTx = 128_400L,
                            bytesRx = 2_450_800L,
                            localUrlHint = "http://127.0.0.1:5173",
                        ),
                    ),
                )
            },
            onBack = {},
        )
    }
}
