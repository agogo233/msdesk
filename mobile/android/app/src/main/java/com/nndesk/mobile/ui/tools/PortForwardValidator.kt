// @author kongweiguang
package com.nndesk.mobile.ui.tools

import com.nndesk.mobile.bridge.LocalPortCheckUi
import com.nndesk.mobile.bridge.PortForwardPresetUi
import com.nndesk.mobile.bridge.PortForwardTunnelUi
import com.nndesk.mobile.bridge.PortTunnelStateUi

/** 合法端口号下限。 */
const val MIN_TCP_PORT: Int = 1

/** Android 非特权用户空间可监听最小本地端口。 */
const val MIN_UNPRIVILEGED_LOCAL_PORT: Int = 1024

/** 合法端口号上限。 */
const val MAX_TCP_PORT: Int = 65535

/** 远端目标主机允许的合法字符正则（IPv4、域名、`localhost` 或简写 IPv6）。 */
private val VALID_HOST_REGEX = Regex("^[A-Za-z0-9._:\\-]+$")

/**
 * 端口映射表单校验结果模型。
 */
data class PortForwardFormValidation(
    val isValid: Boolean,
    val normalizedName: String = "",
    val normalizedRemoteHost: String = PortForwardPresetUi.DEFAULT_LOOPBACK_HOST,
    val remotePort: Int = 0,
    val localPort: Int = 0,
    val remoteHostError: String? = null,
    val remotePortError: String? = null,
    val localPortError: String? = null,
    val suggestedLocalPort: Int? = null,
)

/**
 * 过滤端口输入框文本：仅保留最多 5 位 ASCII 数字，杜绝粘贴空格或非数字字符引发解析失败。
 */
fun sanitizePortDigits(raw: String): String =
    raw.filter { it in '0'..'9' }.take(5)

/**
 * 校验自定义「手机本地端口 ↔ 远端目标 IP:端口」表单输入，并融合本地端口冲突预检结果给出智能推荐。
 *
 * 设计约束：
 * - 远端目标主机留空时默认回退为 `127.0.0.1`（映射被控电脑本机回环服务）；
 * - 远端端口支持 `1..65535` 全范围（如 SSH `22`、HTTP `80`）；
 * - 手机本地监听端口须满足 Android 非特权约束 `1024..65535` 且未与活跃隧道冲突，冲突或特权端口时返回 `suggestedLocalPort`。
 */
fun validatePortForwardForm(
    nameDraft: String,
    remoteHostDraft: String,
    remotePortDraft: String,
    localPortDraft: String,
    existingTunnels: List<PortForwardTunnelUi>,
    portCheckProvider: ((Int) -> LocalPortCheckUi?)? = null,
): PortForwardFormValidation {
    val cleanHost = remoteHostDraft.trim().ifEmpty { PortForwardPresetUi.DEFAULT_LOOPBACK_HOST }
    val hostErr = if (!VALID_HOST_REGEX.matches(cleanHost) || cleanHost.length > 253) {
        "请输入合法的远端 IP 或主机名（如 127.0.0.1）"
    } else {
        null
    }

    val remotePort = remotePortDraft.trim().toIntOrNull()
    val remotePortErr = when {
        remotePortDraft.isBlank() -> "请填写远端目标端口"
        remotePort == null || remotePort !in MIN_TCP_PORT..MAX_TCP_PORT ->
            "远端端口须在 $MIN_TCP_PORT..$MAX_TCP_PORT 之间"
        else -> null
    }

    val localPort = localPortDraft.trim().toIntOrNull()
    var suggestedPort: Int? = null
    val localPortErr: String? = when {
        localPortDraft.isBlank() -> "请填写手机本地监听端口"
        localPort == null || localPort !in MIN_TCP_PORT..MAX_TCP_PORT -> {
            suggestedPort = PortForwardPresetUi.defaultSuggestedLocalPort(remotePort ?: 8080)
            "本地端口须在 $MIN_UNPRIVILEGED_LOCAL_PORT..$MAX_TCP_PORT 之间"
        }
        localPort < MIN_UNPRIVILEGED_LOCAL_PORT -> {
            val check = portCheckProvider?.invoke(localPort)
            suggestedPort = check?.suggestedPort
                ?: findFallbackAvailablePort(PortForwardPresetUi.defaultSuggestedLocalPort(localPort), existingTunnels)
            check?.reason ?: "Android 限制绑定 1024 以下特权端口，建议改用 $suggestedPort"
        }
        else -> {
            val activeConflict = existingTunnels.find { it.enabled && it.localPort == localPort }
            if (activeConflict != null) {
                suggestedPort = portCheckProvider?.invoke(localPort)?.suggestedPort
                    ?: findFallbackAvailablePort(localPort + 1, existingTunnels)
                "本地端口 $localPort 已被「${activeConflict.name}」占用，建议改用 $suggestedPort"
            } else {
                val externalCheck = portCheckProvider?.invoke(localPort)
                if (externalCheck != null && !externalCheck.available) {
                    suggestedPort = externalCheck.suggestedPort
                    externalCheck.reason ?: "本地端口 $localPort 已被本机其他进程占用，建议改用 $suggestedPort"
                } else {
                    null
                }
            }
        }
    }

    val valid = hostErr == null && remotePortErr == null && localPortErr == null &&
        remotePort != null && localPort != null
    val resolvedName = nameDraft.trim().take(40).ifEmpty {
        if (remotePort != null) "转发 $cleanHost:$remotePort" else ""
    }

    return PortForwardFormValidation(
        isValid = valid,
        normalizedName = resolvedName,
        normalizedRemoteHost = cleanHost,
        remotePort = remotePort ?: 0,
        localPort = localPort ?: 0,
        remoteHostError = hostErr,
        remotePortError = remotePortErr,
        localPortError = localPortErr,
        suggestedLocalPort = suggestedPort,
    )
}

/**
 * 将隧道状态枚举转换为简明中文胶囊文案。
 */
fun formatTunnelStateLabel(state: PortTunnelStateUi): String = when (state) {
    PortTunnelStateUi.STARTING -> "启动中"
    PortTunnelStateUi.LISTENING -> "监听中"
    PortTunnelStateUi.STOPPED -> "已暂停"
    PortTunnelStateUi.ERROR -> "异常"
}

/**
 * 格式化单条端口转发隧道的实时连接与累计上下行流量摘要文案。
 */
fun formatTunnelTelemetrySummary(tunnel: PortForwardTunnelUi): String {
    val connText = "活跃 ${tunnel.activeConnections} · 累计 ${tunnel.totalConnections} 连"
    if (tunnel.bytesTx <= 0L && tunnel.bytesRx <= 0L) return connText
    return "$connText · ↑${formatFileSize(tunnel.bytesTx)} ↓${formatFileSize(tunnel.bytesRx)}"
}

private fun findFallbackAvailablePort(
    preferredStart: Int,
    existingTunnels: List<PortForwardTunnelUi>,
): Int {
    val occupied = existingTunnels.filter { it.enabled }.map { it.localPort }.toSet()
    var candidate = preferredStart.coerceIn(MIN_UNPRIVILEGED_LOCAL_PORT, MAX_TCP_PORT)
    while (candidate <= MAX_TCP_PORT && candidate in occupied) {
        candidate++
    }
    return if (candidate <= MAX_TCP_PORT) candidate else 18080
}
