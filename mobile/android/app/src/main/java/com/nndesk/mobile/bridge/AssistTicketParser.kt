// @author kongweiguang
package com.nndesk.mobile.bridge

import java.util.Base64
import org.json.JSONObject

/**
 * `nnd1:` 去中心化分享票据与完整协助口令纯 Kotlin 解析器。
 *
 * 设计原因：与 Rust `ShareTicket::decode` 保持 1:1 Base64URL JSON 编码规则，
 * 同时支持从微信/飞书多行分享文案中一步提取 `nnd1:...` 票据（或裸 `EndpointId`）与 6 位数字验证码（支持 `847 291` 空格分组）。
 */
object AssistTicketParser {
    private const val TICKET_PREFIX = "nnd1:"
    private val TICKET_REGEX = Regex("""nnd1:[A-Za-z0-9_-]{12,}""")
    private val GROUPED_PIN_REGEX = Regex("""(?<!\d)(\d{3})[\s-](\d{3})(?!\d)""")
    private val SIX_DIGIT_PIN_REGEX = Regex("""(?<![A-Za-z0-9_-])(\d{6})(?![A-Za-z0-9_-])""")
    private val ENDPOINT_TOKEN_REGEX = Regex("""[A-Za-z0-9_-]{8,128}""")

    /**
     * 解析用户粘贴或剪贴板读取的原始文本，返回拆填后的目标票据/节点标识与 6 位验证码。
     */
    fun parse(rawText: String): ParsedAssistInputUi {
        val trimmed = rawText.trim()
        if (trimmed.isEmpty()) {
            return ParsedAssistInputUi()
        }

        val ticketMatch = TICKET_REGEX.find(trimmed)
        if (ticketMatch != null) {
            val ticket = ticketMatch.value
            val remainder = trimmed.removeRange(ticketMatch.range)
            val pin = extractSixDigitPin(remainder)
            val decoded = decodeShareTicket(ticket)
            return ParsedAssistInputUi(
                targetTicketOrEndpoint = ticket,
                endpointId = decoded?.endpointId,
                pin = pin,
                deviceHint = decoded?.deviceName,
                osHint = decoded?.os ?: DeviceOsKind.UNKNOWN,
                validTarget = decoded != null,
            )
        }

        val pin = extractSixDigitPin(trimmed)
        val withoutPin = removeMatchedPin(trimmed)
        val candidateEndpoint = ENDPOINT_TOKEN_REGEX.findAll(withoutPin)
            .map { it.value }
            .firstOrNull { token -> isValidEndpointId(token) && !token.all(Char::isDigit) }
            ?: ENDPOINT_TOKEN_REGEX.find(withoutPin)?.value?.takeIf(::isValidEndpointId)

        if (candidateEndpoint != null) {
            val normalized = candidateEndpoint.lowercase()
            return ParsedAssistInputUi(
                targetTicketOrEndpoint = normalized,
                endpointId = normalized,
                pin = pin,
                validTarget = true,
            )
        }

        return ParsedAssistInputUi(
            targetTicketOrEndpoint = withoutPin.trim(),
            pin = pin,
            validTarget = false,
        )
    }

    /**
     * 校验字符串是否满足领域层 `EndpointIdentity::parse` 的长度（8..128）与字符集约束。
     */
    fun isValidEndpointId(raw: String): Boolean {
        val s = raw.trim()
        if (s.length !in 8..128) return false
        return s.all { ch ->
            (ch in 'a'..'z') || (ch in 'A'..'Z') || (ch in '0'..'9') || ch == '-' || ch == '_'
        }
    }

    private data class DecodedTicket(
        val endpointId: String,
        val deviceName: String?,
        val os: DeviceOsKind,
    )

    private fun decodeShareTicket(ticket: String): DecodedTicket? {
        if (!ticket.startsWith(TICKET_PREFIX)) return null
        val encoded = ticket.removePrefix(TICKET_PREFIX).trim()
        if (encoded.isEmpty()) return null
        return runCatching {
            val bytes = Base64.getUrlDecoder().decode(encoded)
            val root = JSONObject(bytes.decodeToString())
            val address = root.optJSONObject("address") ?: return null
            val endpointId = address.optString("endpoint_id", "").trim().lowercase()
            if (!isValidEndpointId(endpointId)) return null
            val deviceName = root.optString("device_name", "").trim().ifEmpty { null }
            val osRaw = root.optString("os", "").trim().lowercase()
            val os = when (osRaw) {
                "windows" -> DeviceOsKind.WINDOWS
                "macos", "mac_os" -> DeviceOsKind.MACOS
                "linux" -> DeviceOsKind.LINUX
                else -> DeviceOsKind.UNKNOWN
            }
            DecodedTicket(endpointId = endpointId, deviceName = deviceName, os = os)
        }.getOrNull()
    }

    private fun extractSixDigitPin(text: String): String {
        GROUPED_PIN_REGEX.find(text)?.let { match ->
            return match.groupValues[1] + match.groupValues[2]
        }
        SIX_DIGIT_PIN_REGEX.find(text)?.let { match ->
            return match.groupValues[1]
        }
        return ""
    }

    private fun removeMatchedPin(text: String): String {
        GROUPED_PIN_REGEX.find(text)?.let { return text.removeRange(it.range) }
        SIX_DIGIT_PIN_REGEX.find(text)?.let { return text.removeRange(it.range) }
        return text
    }
}
