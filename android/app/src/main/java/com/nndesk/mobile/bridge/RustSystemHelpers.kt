// @author kongweiguang
package com.nndesk.mobile.bridge

import android.content.Context
import android.os.Build
import android.view.WindowManager
import com.nndesk.mobile.bridge.RustCoreMappers.resolveAuthKind
import com.nndesk.mobile.bridge.RustCoreMappers.toCoreMode
import com.nndesk.mobile.bridge.RustCoreMappers.toCorePower
import com.nndesk.mobile.core.MobileAuthKind
import com.nndesk.mobile.core.MobileConnectRequest
import com.nndesk.mobile.core.MobileCoreRuntime
import com.nndesk.mobile.core.MobileCursorSnapshot
import com.nndesk.mobile.core.MobileQualityPreset
import com.nndesk.mobile.core.MobileSessionListener
import com.nndesk.mobile.core.MobileSessionSnapshot
import kotlin.math.roundToInt

/**
 * Rust 运行时系统屏幕刷新率查询与一次性电源指令执行辅助函数。
 */
internal object RustSystemHelpers {

    /**
     * 读取手机物理屏幕支持的最高刷新率并夹紧至 `30..120Hz` 安全档位。
     */
    @Suppress("DEPRECATION")
    fun queryScreenMaxRefreshRate(context: Context): Int =
        runCatching {
            val wm = context.getSystemService(Context.WINDOW_SERVICE) as? WindowManager
            val display = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                context.display ?: wm?.defaultDisplay
            } else {
                wm?.defaultDisplay
            }
            val hz = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: display?.refreshRate ?: 60f
            hz.roundToInt().coerceIn(30, 120)
        }.getOrDefault(60)

    /**
     * 建立短生命周期控制连接并执行一次性电源指令（锁屏/重启/关机），透传完整直连地址、单设备中继提示与鉴权凭据。
     *
     * 约束：被控端 `control_router` 对 `PowerAction` 强制校验 `FullControl`，绝不可使用 `VIEW_ONLY` 握手。
     * 已确认的鉴权模式优先于位数推断，避免 6 位密码被改写成 PIN。
     * 仅指令成功后把快照中的获胜模式写回凭据缓存，失败路径不记录新模式。
     */
    suspend fun executeOneShotPower(
        runtime: MobileCoreRuntime,
        device: DeviceCardUi,
        command: RemotePowerCommand,
        pinOrPassword: String = "",
        credentialCache: DeviceCredentialCache? = null,
    ) {
        val req = buildOneShotPowerRequest(
            device = device,
            pinOrPassword = pinOrPassword,
            savedAuthKind = credentialCache?.authKind(device.deviceId, device.endpointId),
        )
        val oneShot = runtime.connectSession(req, NoOpSessionListener)
        try {
            oneShot.sendPowerAction(command.toCorePower())
            // 仅指令成功后记录获胜模式；失败路径仍由调用方按原始提交值撤销凭据。
            credentialCache?.confirmed(device, pinOrPassword, oneShot.snapshot().authKind)
        } finally {
            runCatching { oneShot.disconnect("power_command_done") }
            runCatching { oneShot.close() }
        }
    }

    /** 构造一次性电源请求；仅无显式模式的推断 PIN 允许回退，保存的密码模式保持不变。 */
    fun buildOneShotPowerRequest(
        device: DeviceCardUi,
        pinOrPassword: String = "",
        savedAuthKind: MobileAuthKind? = null,
    ): MobileConnectRequest {
        val cleanCred = pinOrPassword.trim()
        val resolvedAuthKind = resolveAuthKind(cleanCred, savedAuthKind)
        return MobileConnectRequest(
            ticketOrEndpoint = device.endpointId,
            deviceId = device.deviceId,
            directAddrs = device.lanAddresses,
            relayUrl = device.relayUrl?.trim()?.ifEmpty { null },
            authKind = resolvedAuthKind,
            credential = cleanCred,
            initialInteractionMode = SessionInteractionMode.POINTER.toCoreMode(),
            qualityPreset = MobileQualityPreset.SMOOTH,
            targetFps = 30,
            audioEnabled = false,
            maxScreenFps = 60,
            allowUnattendedFallback = savedAuthKind == null &&
                resolvedAuthKind == MobileAuthKind.TEMPORARY_PIN,
        )
    }

    private object NoOpSessionListener : MobileSessionListener {
        override fun onSessionSnapshotChanged(snapshot: MobileSessionSnapshot) = Unit
        override fun onVideoSizeChanged(displayId: Int, width: Int, height: Int) = Unit
        override fun onCursorUpdated(cursor: MobileCursorSnapshot) = Unit
        override fun onRemoteClipboardText(text: String) = Unit
        override fun onSystemControlAck(action: String, accepted: Boolean, detail: String?) = Unit
        override fun onSessionError(message: String) = Unit
    }
}

/**
 * 仅未手工修改且与票据完全匹配的 PIN 使用显式 PIN 模式；手工编辑或值不匹配都恢复智能推断。
 * 规范化票据再次解析时没有 PIN，因此回退读取自动填充时保存的来源，避免丢失显式 PIN 语义。
 */
internal fun resolveAssistAuthKind(
    credential: String,
    parsedTicketPin: String,
    manuallyEdited: Boolean,
    autoFilledTicketPin: String = "",
): MobileAuthKind? {
    val normalize: (String) -> String = { raw ->
        raw.trim().filter { !it.isWhitespace() && it != '-' }
    }
    val submitted = normalize(credential)
    val extracted = normalize(parsedTicketPin.ifEmpty { autoFilledTicketPin })
    return if (!manuallyEdited && extracted.isNotEmpty() && submitted == extracted) {
        MobileAuthKind.TEMPORARY_PIN
    } else {
        null
    }
}

/**
 * 将 UI 发起的建连参数与已匹配设备卡片组装为 Rust 内核 [MobileConnectRequest]。
 *
 * 设计原因：把全部候选直连地址（`directAddrs = matchedCard.lanAddresses`）与单设备中继提示（`relayUrl`）
 * 完整透传至内核，与 iOS `AppContainer.makeDeviceConnectRequest` 保持 1:1 对齐；拆为纯函数便于 JVM 单测直接覆盖。
 * 显式模式优先，fallback 标志只给未显式指定模式的推断 PIN，避免非法的“明确 PIN 又自动改密码”组合。
 */
internal fun buildMobileConnectRequest(
    params: ConnectSessionParams,
    matchedCard: DeviceCardUi?,
    preferences: MobilePreferencesUi,
    maxScreenFps: Int,
    savedAuthKind: MobileAuthKind? = null,
): MobileConnectRequest {
    val initialMode = params.initialMode ?: preferences.defaultInteractionMode
    val safeMaxHz = maxScreenFps.coerceIn(30, 120)
    val explicitAuthKind = params.authKind ?: savedAuthKind
    val resolvedAuthKind = resolveAuthKind(params.pinOrPassword, explicitAuthKind)
    return MobileConnectRequest(
        ticketOrEndpoint = params.targetTicketOrEndpoint.trim(),
        deviceId = params.deviceId ?: matchedCard?.deviceId,
        directAddrs = matchedCard?.lanAddresses.orEmpty(),
        relayUrl = matchedCard?.relayUrl?.trim()?.ifEmpty { null },
        authKind = resolvedAuthKind,
        credential = params.pinOrPassword.trim(),
        initialInteractionMode = initialMode.toCoreMode(),
        qualityPreset = MobileQualityPreset.AUTO,
        targetFps = 60.coerceAtMost(safeMaxHz),
        audioEnabled = preferences.defaultAudioEnabled,
        maxScreenFps = safeMaxHz,
        allowUnattendedFallback = explicitAuthKind == null &&
            resolvedAuthKind == MobileAuthKind.TEMPORARY_PIN,
    )
}
