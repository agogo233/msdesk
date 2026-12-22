// @author kongweiguang
package com.nndesk.mobile.bridge

import com.nndesk.mobile.core.MobileAuthKind
import com.nndesk.mobile.core.MobileException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** 控制器与界面共享内存缓存，让导航离开详情页后的认证错误仍能撤销凭据。 */
class DeviceCredentialCache {
    private val entries = MutableStateFlow<Map<Pair<String, String>, String>>(emptyMap())
    private val authKinds = MutableStateFlow<Map<Pair<String, String>, MobileAuthKind>>(emptyMap())
    val credentials = entries.asStateFlow()

    /** 空输入清除凭据及旧模式；新手工输入不传模式，允许重新智能推断。 */
    @Synchronized
    fun remember(device: DeviceCardUi, credential: String, authKind: MobileAuthKind? = null) {
        val key = device.deviceId to device.endpointId.trim().lowercase()
        val value = credential.trim()
        entries.update { if (value.isEmpty()) it - key else it + (key to value) }
        authKinds.update { current ->
            if (value.isEmpty() || authKind == null) current - key else current + (key to authKind)
        }
    }

    /** 按设备和端点共同读取已确认模式，null 表示本次应重新协商。 */
    @Synchronized
    fun authKind(deviceId: String?, endpoint: String): MobileAuthKind? {
        if (deviceId == null) return null
        return authKinds.value[deviceId to endpoint.trim().lowercase()]
    }

    /** 仅在提交值仍未变化时记录获胜模式，迟到的旧会话不能污染新凭据。 */
    @Synchronized
    fun confirmed(device: DeviceCardUi, submitted: String, authKind: MobileAuthKind) {
        val key = device.deviceId to device.endpointId.trim().lowercase()
        if (entries.value[key] != submitted.trim()) return
        authKinds.update { it + (key to authKind) }
    }

    /** 设备簿和 LAN 发现共同决定有效键，删除或端点替换会回收旧条目。 */
    @Synchronized
    fun retain(devices: List<DeviceCardUi>) {
        val valid = devices.mapTo(HashSet()) { it.deviceId to it.endpointId.trim().lowercase() }
        entries.update { map -> map.filterKeys(valid::contains) }
        authKinds.update { map -> map.filterKeys(valid::contains) }
    }

    /** 只移除本次实际提交的凭据及模式，迟到的旧错误不会覆盖用户刚输入的新密码。 */
    @Synchronized
    fun rejected(deviceId: String?, endpoint: String, submitted: String, error: Throwable) {
        if (deviceId == null || submitted.isBlank() || !isDeviceAuthenticationError(error)) return
        val key = deviceId to endpoint.trim().lowercase()
        val matches = entries.value[key] == submitted.trim()
        entries.update { if (matches) it - key else it }
        if (matches) authKinds.update { it - key }
    }
}

/** 首选 UniFFI 分类；握手监听器只提供文本，因此只识别明确的认证拒绝。 */
internal fun isDeviceAuthenticationError(error: Throwable): Boolean =
    generateSequence(error) { it.cause }.any { problem ->
        problem is MobileException.AuthFailed || deviceAuthRejection.containsMatchIn(problem.message.orEmpty())
    }

private val deviceAuthRejection = Regex(
    "认证或准入失败|(?:认证|鉴权|身份验证)(?:失败|被拒绝)|拒绝接入|鉴权拒绝|认证拒绝|PIN\\s*(?:无效|错误|过期)|(?:密码|验证码|口令|凭据)(?:无效|错误|不正确|不匹配|已过期|过期)|" +
        "(?:invalid|incorrect|wrong|expired) (?:pin|password|credential)|(?:pin|password|credential) (?:invalid|expired|mismatch)|auth(?:entication)? (?:failed|denied|rejected)",
    RegexOption.IGNORE_CASE,
)
