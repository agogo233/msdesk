// @author kongweiguang
package com.nndesk.mobile.bridge

import androidx.compose.runtime.Immutable

/**
 * 移动端本地 TCP 端口转发隧道生命周期状态，1:1 映射 Rust `MobilePortTunnelState`。
 */
enum class PortTunnelStateUi {
    STARTING,
    LISTENING,
    STOPPED,
    ERROR,
}

/**
 * 手机本地监听端口可用性与智能推荐检测结果。
 *
 * 设计原因：Android 非 root 进程无法绑定 `< 1024` 特权端口（如 SSH `22`、HTTP `80`），
 * 且常见开发端口可能已被占用，统一由底层预检并返回可直接填入表单的 `suggestedPort`。
 */
@Immutable
data class LocalPortCheckUi(
    val requestedPort: Int,
    val available: Boolean,
    val suggestedPort: Int,
    val reason: String? = null,
)

/**
 * 「端口映射」常用服务一键模板胶囊模型。
 */
@Immutable
data class PortForwardPresetUi(
    val id: String,
    val label: String,
    val serviceTitle: String,
    val defaultRemoteHost: String = DEFAULT_LOOPBACK_HOST,
    val remotePort: Int,
    val suggestedLocalPort: Int,
    val isWebHttp: Boolean,
) {
    companion object {
        const val DEFAULT_LOOPBACK_HOST: String = "127.0.0.1"

        /**
         * 默认高频服务快捷模板集合（覆盖 Web 前后端、SSH、RDP、MySQL 与 Redis）。
         */
        val DEFAULT_PRESETS: List<PortForwardPresetUi> = listOf(
            PortForwardPresetUi(
                id = "web-5173",
                label = "Web 5173",
                serviceTitle = "Vite Web 开发服",
                remotePort = 5173,
                suggestedLocalPort = 5173,
                isWebHttp = true,
            ),
            PortForwardPresetUi(
                id = "web-8080",
                label = "Web 8080",
                serviceTitle = "本地 Web 服务 (8080)",
                remotePort = 8080,
                suggestedLocalPort = 8080,
                isWebHttp = true,
            ),
            PortForwardPresetUi(
                id = "web-3000",
                label = "Web 3000",
                serviceTitle = "Node / Web 服务 (3000)",
                remotePort = 3000,
                suggestedLocalPort = 3000,
                isWebHttp = true,
            ),
            PortForwardPresetUi(
                id = "ssh-22",
                label = "SSH 22",
                serviceTitle = "SSH 终端服务",
                remotePort = 22,
                suggestedLocalPort = 10022,
                isWebHttp = false,
            ),
            PortForwardPresetUi(
                id = "rdp-3389",
                label = "RDP 3389",
                serviceTitle = "Windows RDP 桌面",
                remotePort = 3389,
                suggestedLocalPort = 3389,
                isWebHttp = false,
            ),
            PortForwardPresetUi(
                id = "mysql-3306",
                label = "MySQL 3306",
                serviceTitle = "MySQL 数据库",
                remotePort = 3306,
                suggestedLocalPort = 3306,
                isWebHttp = false,
            ),
            PortForwardPresetUi(
                id = "redis-6379",
                label = "Redis 6379",
                serviceTitle = "Redis 缓存服务",
                remotePort = 6379,
                suggestedLocalPort = 6379,
                isWebHttp = false,
            ),
        )

        /**
         * 判断给定端口号是否属于常见 HTTP/Web 本地预览服务端口。
         */
        fun isLikelyHttpPort(port: Int): Boolean =
            port in setOf(80, 3000, 3001, 4173, 4200, 5000, 5173, 5174, 7860, 8000, 8080, 8081, 8888, 9000)

        /**
         * 将远端端口映射为 Android 非特权安全默认本地端口（`< 1024` 自动加偏移至 `10000+`）。
         */
        fun defaultSuggestedLocalPort(remotePort: Int): Int =
            when {
                remotePort <= 0 -> 8080
                remotePort < 1024 -> (10000 + remotePort).coerceAtMost(65535)
                else -> remotePort.coerceIn(1024, 65535)
            }
    }
}

/**
 * 单条本地 TCP 端口转发隧道视图状态。
 */
@Immutable
data class PortForwardTunnelUi(
    val ruleId: String,
    val name: String,
    val bindHost: String = PortForwardPresetUi.DEFAULT_LOOPBACK_HOST,
    val localPort: Int,
    val remoteHost: String = PortForwardPresetUi.DEFAULT_LOOPBACK_HOST,
    val remotePort: Int,
    val enabled: Boolean = true,
    val state: PortTunnelStateUi = PortTunnelStateUi.LISTENING,
    val activeConnections: Int = 0,
    val totalConnections: Long = 0L,
    val bytesTx: Long = 0L,
    val bytesRx: Long = 0L,
    val localUrlHint: String? = null,
    val lastError: String? = null,
) {
    /** 手机本地监听地址（如 `127.0.0.1:5173`）。 */
    val localEndpointText: String
        get() = "$bindHost:$localPort"

    /** 远端电脑目标地址（如 `127.0.0.1:5173`）。 */
    val remoteEndpointText: String
        get() = "$remoteHost:$remotePort"

    /** 是否支持一键调起手机浏览器预览远端 Web 页面。 */
    val supportsBrowserPreview: Boolean
        get() = !localUrlHint.isNullOrBlank() ||
            PortForwardPresetUi.isLikelyHttpPort(remotePort) ||
            PortForwardPresetUi.isLikelyHttpPort(localPort)

    /** 供浏览器预览打开的完整 HTTP URL。 */
    val browserPreviewUrl: String
        get() = localUrlHint?.takeIf { it.isNotBlank() } ?: "http://$bindHost:$localPort"
}

/**
 * 端口映射独立页 / 会话内抽屉的完整响应式视图状态。
 */
@Immutable
data class PortForwardUiState(
    val peerName: String = "远端主机",
    val endpointId: String = "",
    val connecting: Boolean = false,
    val submitting: Boolean = false,
    val tunnels: List<PortForwardTunnelUi> = emptyList(),
    val lastPortCheck: LocalPortCheckUi? = null,
    val presets: List<PortForwardPresetUi> = PortForwardPresetUi.DEFAULT_PRESETS,
    val statusMessage: String? = null,
    val errorMessage: String? = null,
)
