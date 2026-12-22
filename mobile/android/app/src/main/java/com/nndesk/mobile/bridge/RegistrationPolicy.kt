// @author kongweiguang
package com.nndesk.mobile.bridge

/** 自建服务器注册策略（与 Rust `normalize_registration_mode` 的 wire 值严格一致）。 */
enum class RegistrationModeUi(val wireValue: String) {
    OPEN("open"),
    INVITE("invite"),
    CLOSED("closed"),
    UNKNOWN("unknown");

    companion object {
        /** 未知/旧版服务端一律归为 UNKNOWN，保留邀请码可选输入并依赖结构化错误兜底。 */
        fun from(raw: String?): RegistrationModeUi = when (raw?.trim()?.lowercase()) {
            "open" -> OPEN
            "invite", "invite_code", "invite-only", "invite_only" -> INVITE
            "closed", "disabled", "registration_closed", "registration_disabled" -> CLOSED
            else -> UNKNOWN
        }
    }
}

/** 注册结构化错误码与面向用户的恢复文案，避免把策略失败显示成通用网络错误。 */
object RegistrationPolicy {
    const val INVITE_CODE_INVALID = "invite_code_invalid"
    const val REGISTRATION_CLOSED = "registration_closed"

    fun recoveryMessage(code: String?, detail: String): String = when (code) {
        INVITE_CODE_INVALID -> "邀请码无效，请检查后重试，或联系管理员获取新邀请码。${detail.takeIf { it.isNotBlank() }?.let { "（$it）" }.orEmpty()}"
        REGISTRATION_CLOSED -> "该服务器已关闭注册，请登录已有账号或联系管理员。${detail.takeIf { it.isNotBlank() }?.let { "（$it）" }.orEmpty()}"
        else -> detail
    }
}

/** 注册策略与错误必须作为同一个快照提交，防止 URL、策略和错误来自不同次探测。 */
data class RegistrationPolicyStateUi(
    val normalizedUrl: String = "",
    val mode: RegistrationModeUi = RegistrationModeUi.UNKNOWN,
    val errorCode: String? = null,
    val generation: Long = 0L,
) {
    fun matches(candidate: String): Boolean =
        normalizedUrl.isNotEmpty() && normalizedUrl == normalizeServerUrl(candidate)
}

/** 所有注册策略比较共用同一份 URL 归一化，避免尾斜杠导致旧结果误匹配。 */
fun normalizeServerUrl(raw: String): String = raw.trim().trimEnd('/')

/** 只有探测结果与当前输入 URL 一致时才应用策略，避免切换服务器后误用旧策略。 */
fun AccountStateUi.registrationModeFor(serverUrl: String): RegistrationModeUi {
    if (!registration.matches(serverUrl)) return RegistrationModeUi.UNKNOWN
    return registration.mode
}

fun AccountStateUi.registrationErrorCodeFor(serverUrl: String): String? =
    if (registration.matches(serverUrl)) registration.errorCode else null

/** 探测完成仅在“最新代次 + 当前 URL + 原子快照代次”三者同时匹配时允许提交。 */
fun AccountStateUi.canApplyRegistrationProbe(
    normalizedUrl: String,
    generation: Long,
    latestGeneration: Long,
): Boolean =
    generation == latestGeneration &&
        registration.generation == generation &&
        registration.normalizedUrl == normalizedUrl &&
        normalizeServerUrl(serverUrl) == normalizedUrl

/** open 不上传邀请码；invite/unknown/legacy保留裁剪后的可选值。 */
fun RegistrationModeUi.sanitizeInviteCode(raw: String?): String? =
    if (this == RegistrationModeUi.OPEN) null else raw?.trim()?.ifEmpty { null }
