// @author kongweiguang
package com.nndesk.mobile.bridge

import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * 内存可交互端口映射控制器实现，供 `@Preview`、JVM 单元测试及无 `.so` 兜底环境驱动完整隧道状态机。
 */
class FakePortForwardController(
    peerName: String = "bwy-workstation",
    endpointId: String = "75181fff98ab45ef0ac4",
    initialTunnels: List<PortForwardTunnelUi> = emptyList(),
) : PortForwardController {

    var lastCopiedText: String? = null
        private set

    var lastOpenedBrowserUrl: String? = null
        private set

    private val _state = MutableStateFlow(
        PortForwardUiState(
            peerName = peerName,
            endpointId = endpointId,
            tunnels = initialTunnels,
        ),
    )
    override val state: StateFlow<PortForwardUiState> = _state.asStateFlow()

    override fun checkLocalPort(preferredPort: Int): LocalPortCheckUi {
        val result = evaluateLocalPort(preferredPort, _state.value.tunnels)
        _state.update { it.copy(lastPortCheck = result) }
        return result
    }

    override fun suggestLocalPort(remotePort: Int): Int =
        evaluateLocalPort(remotePort, _state.value.tunnels).suggestedPort

    override fun addTunnel(
        name: String,
        localPort: Int,
        remoteHost: String,
        remotePort: Int,
    ) {
        val cleanHost = remoteHost.trim().ifEmpty { PortForwardPresetUi.DEFAULT_LOOPBACK_HOST }
        if (remotePort !in 1..65535) {
            _state.update { it.copy(errorMessage = "远端目标端口须在 1..65535 范围内") }
            return
        }
        val portCheck = evaluateLocalPort(localPort, _state.value.tunnels)
        if (!portCheck.available) {
            _state.update {
                it.copy(
                    lastPortCheck = portCheck,
                    errorMessage = portCheck.reason ?: "本地端口 $localPort 不可用，建议使用 ${portCheck.suggestedPort}",
                )
            }
            return
        }

        val cleanName = name.trim().ifEmpty { "转发 $cleanHost:$remotePort" }
        val urlHint = if (
            PortForwardPresetUi.isLikelyHttpPort(remotePort) ||
            PortForwardPresetUi.isLikelyHttpPort(localPort)
        ) {
            "http://${PortForwardPresetUi.DEFAULT_LOOPBACK_HOST}:$localPort"
        } else {
            null
        }
        val created = PortForwardTunnelUi(
            ruleId = "pf-${UUID.randomUUID().toString().take(8)}",
            name = cleanName,
            bindHost = PortForwardPresetUi.DEFAULT_LOOPBACK_HOST,
            localPort = localPort,
            remoteHost = cleanHost,
            remotePort = remotePort,
            enabled = true,
            state = PortTunnelStateUi.LISTENING,
            localUrlHint = urlHint,
        )
        _state.update { cur ->
            cur.copy(
                tunnels = listOf(created) + cur.tunnels,
                lastPortCheck = null,
                statusMessage = "已开启本地映射 127.0.0.1:$localPort → $cleanHost:$remotePort",
                errorMessage = null,
            )
        }
    }

    override fun setTunnelEnabled(ruleId: String, enabled: Boolean) {
        _state.update { cur ->
            val target = cur.tunnels.find { it.ruleId == ruleId } ?: return@update cur
            if (enabled) {
                val others = cur.tunnels.filterNot { it.ruleId == ruleId }
                val check = evaluateLocalPort(target.localPort, others)
                if (!check.available) {
                    return@update cur.copy(
                        lastPortCheck = check,
                        errorMessage = check.reason,
                    )
                }
            }
            cur.copy(
                tunnels = cur.tunnels.map { item ->
                    if (item.ruleId == ruleId) {
                        item.copy(
                            enabled = enabled,
                            state = if (enabled) PortTunnelStateUi.LISTENING else PortTunnelStateUi.STOPPED,
                            activeConnections = if (enabled) item.activeConnections else 0,
                        )
                    } else {
                        item
                    }
                },
                errorMessage = null,
            )
        }
    }

    override fun removeTunnel(ruleId: String) {
        _state.update { cur ->
            val removed = cur.tunnels.find { it.ruleId == ruleId }
            cur.copy(
                tunnels = cur.tunnels.filterNot { it.ruleId == ruleId },
                statusMessage = removed?.let { "已断开映射 127.0.0.1:${it.localPort}" } ?: cur.statusMessage,
                errorMessage = null,
            )
        }
    }

    override fun refreshTunnels() {
        _state.update { it.copy(connecting = false, errorMessage = null) }
    }

    override fun copyLocalAddress(tunnel: PortForwardTunnelUi) {
        val text = if (tunnel.supportsBrowserPreview) {
            tunnel.browserPreviewUrl
        } else {
            tunnel.localEndpointText
        }
        copyText("本地访问地址", text)
    }

    override fun copyText(label: String, text: String) {
        if (text.isBlank()) return
        lastCopiedText = text
        _state.update { it.copy(statusMessage = "已复制$label：$text", errorMessage = null) }
    }

    override fun openInBrowser(tunnel: PortForwardTunnelUi) {
        val url = tunnel.browserPreviewUrl
        lastOpenedBrowserUrl = url
        _state.update { it.copy(statusMessage = "已在浏览器打开 $url", errorMessage = null) }
    }

    override fun dismissMessage() {
        _state.update { it.copy(statusMessage = null, errorMessage = null) }
    }

    override fun close() = Unit

    private fun evaluateLocalPort(
        requestedPort: Int,
        existingTunnels: List<PortForwardTunnelUi>,
    ): LocalPortCheckUi {
        if (requestedPort !in 1..65535) {
            return LocalPortCheckUi(
                requestedPort = requestedPort,
                available = false,
                suggestedPort = findNextFreePort(8080, existingTunnels),
                reason = "端口号须在 1024..65535 范围内",
            )
        }
        if (requestedPort < 1024) {
            val baseSuggestion = PortForwardPresetUi.defaultSuggestedLocalPort(requestedPort)
            val suggested = findNextFreePort(baseSuggestion, existingTunnels)
            return LocalPortCheckUi(
                requestedPort = requestedPort,
                available = false,
                suggestedPort = suggested,
                reason = "Android 系统限制绑定 1024 以下特权端口，已推荐空闲端口 $suggested",
            )
        }
        val conflict = existingTunnels.find { it.enabled && it.localPort == requestedPort }
        if (conflict != null) {
            val suggested = findNextFreePort(requestedPort + 1, existingTunnels)
            return LocalPortCheckUi(
                requestedPort = requestedPort,
                available = false,
                suggestedPort = suggested,
                reason = "本地端口 $requestedPort 已被「${conflict.name}」占用，建议改用 $suggested",
            )
        }
        return LocalPortCheckUi(
            requestedPort = requestedPort,
            available = true,
            suggestedPort = requestedPort,
            reason = null,
        )
    }

    private fun findNextFreePort(
        startPort: Int,
        existingTunnels: List<PortForwardTunnelUi>,
    ): Int {
        val occupied = existingTunnels.filter { it.enabled }.map { it.localPort }.toSet()
        var candidate = startPort.coerceIn(1024, 65535)
        while (candidate <= 65535 && candidate in occupied) {
            candidate += 1
        }
        return if (candidate <= 65535) candidate else 18080
    }
}
