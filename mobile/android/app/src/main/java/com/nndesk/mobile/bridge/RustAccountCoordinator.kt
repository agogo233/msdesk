// @author kongweiguang
package com.nndesk.mobile.bridge

import com.nndesk.mobile.bridge.RustCoreMappers.readableError
import com.nndesk.mobile.bridge.RustCoreMappers.toUiAccount
import com.nndesk.mobile.core.MobileCoreRuntime
import com.nndesk.mobile.core.MobileException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * 自建 `nndesk-server` 账号探测、登录、注册、同步与吊销协调器，
 * 从 `RustMobileCoreBackend` 拆分以保持单文件清晰精简。
 */
internal class RustAccountCoordinator(
    private val runtime: MobileCoreRuntime,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<ConsoleUiState>,
    private val reloadSnapshot: (autoSelectFirstOnline: Boolean) -> Unit,
    private val emitBanner: (message: String, isError: Boolean) -> Unit,
) {

    /** 探测、登录、注册共用同一代次；任一新操作都使之前的异步结果失效。 */
    private val accountOpGeneration = AtomicLong(0L)
    @Volatile
    private var serverDraftUrl: String = ""

    /** 已登录态下的 60s 周期静默同步任务（外部中继地址变化时自动跟随）。 */
    @Volatile
    private var periodicSyncJob: Job? = null

    /** 连接失败触发的静默同步冷却基线（60s 内至多触发一次，避免失败风暴）。 */
    @Volatile
    private var lastFailureSyncAtMs: Long = 0L

    companion object {
        /** 周期静默同步间隔（毫秒）。 */
        private const val PERIODIC_SYNC_INTERVAL_MS = 60_000L
    }

    /** 连接失败触发的静默同步冷却基线（60s 冷却去重，原子 CAS 防并发双触发）。 */
    private val lastFailureSyncAtMs = AtomicLong(0L)

    /** 静默同步在途标志：防止周期任务与失败触发并发重叠执行。 */
    private val silentSyncInFlight = AtomicBoolean(false)

    /**
     * 执行一次静默设备同步（不置 `syncing`、不弹横幅），同一时刻至多一个在途。
     *
     * 周期任务与连接失败触发共用本入口：准入检查（已登录、无在途）通过后才执行，
     * 避免与手动同步及彼此重叠。
     */
    private fun silentSyncNow() {
        if (silentSyncInFlight.getAndSet(true)) return
        scope.launch {
            try {
                if (state.value.account.loggedIn) {
                    runCatching { runtime.syncAccountDevices() }.onSuccess {
                        reloadSnapshot(false)
                    }
                }
            } finally {
                silentSyncInFlight.set(false)
            }
        }
    }

    /** 登录成功后启动 60s 周期静默同步；幂等（已在运行时直接返回）。 */
    internal fun startPeriodicSync() {
        if (periodicSyncJob?.isActive == true) return
        periodicSyncJob = scope.launch {
            while (isActive) {
                delay(PERIODIC_SYNC_INTERVAL_MS)
                val account = state.value.account
                if (account.loggedIn && !account.syncing) {
                    silentSyncNow()
                }
            }
        }
    }

    /** 登出或切换账号时停止周期静默同步。 */
    internal fun stopPeriodicSync() {
        periodicSyncJob?.cancel()
        periodicSyncJob = null
    }

    /**
     * 连接失败时立即触发一次静默同步刷新中继元数据（60s 冷却去重）。
     *
     * 外部中继随机端口变化后旧 hint 失效会直接表现为连接失败，本次同步在
     * health 恢复后最快补齐新地址；失败本身不弹横幅、不改变 UI 状态。
     * 冷却时间戳在准入检查通过后才记录，避免忙时触发被白白消耗冷却窗口。
     */
    internal fun triggerSilentSyncOnFailure() {
        val now = System.currentTimeMillis()
        if (now - lastFailureSyncAtMs.get() < PERIODIC_SYNC_INTERVAL_MS) return
        val account = state.value.account
        if (!account.loggedIn || account.syncing) return
        // CAS 去重：并发失败回调只有第一个把冷却基线推进到当前时间的会真正触发同步。
        if (!lastFailureSyncAtMs.compareAndSet(
                lastFailureSyncAtMs.get(),
                now,
            )
        ) {
            return
        }
        silentSyncNow()
    }

    /** 草稿 URL 一变化就使旧探测/认证失效，并原子清除旧 URL 的策略与错误。 */
    fun onServerUrlDraftChanged(serverUrl: String) {
        val clean = normalizeServerUrl(serverUrl)
        if (clean == serverDraftUrl) return
        serverDraftUrl = clean
        val generation = accountOpGeneration.incrementAndGet()
        state.update {
            it.copy(
                account = it.account.copy(
                    serverUrl = clean,
                    probing = false,
                    probeLatencyMs = null,
                    probeRelayReady = null,
                    probeMessage = null,
                    authenticating = false,
                    errorMessage = null,
                    registration = RegistrationPolicyStateUi(
                        normalizedUrl = clean,
                        generation = generation,
                    ),
                ),
            )
        }
    }

    /** 异步探测自建服务器延迟与中继服务就绪状态。 */
    fun probeServer(serverUrl: String) {
        val clean = normalizeServerUrl(serverUrl)
        val generation = accountOpGeneration.incrementAndGet()
        serverDraftUrl = clean
        if (clean.isEmpty()) {
            state.update {
                it.copy(
                    account = it.account.copy(
                        probing = false,
                        authenticating = false,
                        probeMessage = "请输入服务器地址",
                        probeLatencyMs = null,
                        errorMessage = null,
                        registration = RegistrationPolicyStateUi(generation = generation),
                    ),
                )
            }
            return
        }
        state.update {
            it.copy(
                account = it.account.copy(
                    serverUrl = clean,
                    probing = true,
                    authenticating = false,
                    probeMessage = null,
                    errorMessage = null,
                    registration = RegistrationPolicyStateUi(
                        normalizedUrl = clean,
                        generation = generation,
                    ),
                ),
            )
        }
        scope.launch {
            val result = runCatching { runtime.probeServer(clean) }
            state.update { current ->
                val account = current.account
                val superseded = !account.canApplyRegistrationProbe(
                    clean,
                    generation,
                    accountOpGeneration.get(),
                )
                if (superseded) {
                    current
                } else {
                    result.fold(
                        onSuccess = { probe ->
                            current.copy(
                                account = account.copy(
                                    probing = false,
                                    probeLatencyMs = probe.latencyMs,
                                    probeRelayReady = probe.relayUrl != null,
                                    probeMessage = "连通正常 · ${probe.latencyMs} ms（${probe.relayStatus}）",
                                    errorMessage = null,
                                    registration = RegistrationPolicyStateUi(
                                        normalizedUrl = clean,
                                        mode = RegistrationModeUi.from(probe.registrationMode),
                                        generation = generation,
                                    ),
                                ),
                            )
                        },
                        onFailure = { err ->
                            current.copy(
                                account = account.copy(
                                    probing = false,
                                    probeLatencyMs = null,
                                    probeMessage = "探测失败：${readableError(err)}",
                                    registration = RegistrationPolicyStateUi(
                                        normalizedUrl = clean,
                                        generation = generation,
                                    ),
                                ),
                            )
                        },
                    )
                }
            }
        }
    }

    /** 登录自建服务器并同步受控主机列表。 */
    fun loginAccount(serverUrl: String, username: String, password: String) {
        val cleanUrl = normalizeServerUrl(serverUrl)
        serverDraftUrl = cleanUrl
        val generation = accountOpGeneration.incrementAndGet()
        state.update { current ->
            val previous = current.account.registration
            val base = if (previous.matches(cleanUrl)) {
                previous
            } else {
                RegistrationPolicyStateUi(normalizedUrl = cleanUrl)
            }
            current.copy(
                account = current.account.copy(
                    serverUrl = cleanUrl,
                    probing = false,
                    authenticating = true,
                    errorMessage = null,
                    registration = base.copy(errorCode = null, generation = generation),
                ),
            )
        }
        scope.launch {
            val result = runCatching { runtime.loginAccount(cleanUrl, username.trim(), password) }
            var applied = false
            state.update { current ->
                if (accountOpGeneration.get() != generation ||
                    normalizeServerUrl(current.account.serverUrl) != cleanUrl
                ) {
                    current
                } else {
                    applied = true
                    result.fold(
                        onSuccess = { snap ->
                            val mapped = snap.toUiAccount(current.account)
                            current.copy(
                                account = mapped.copy(
                                    registration = mapped.registration.copy(
                                        normalizedUrl = cleanUrl,
                                        errorCode = null,
                                        generation = generation,
                                    ),
                                ),
                            )
                        },
                        onFailure = { err ->
                            current.copy(
                                account = current.account.copy(
                                    authenticating = false,
                                    errorMessage = readableError(err),
                                ),
                            )
                        },
                    )
                }
            }
            if (applied) {
                result.onSuccess {
                    startPeriodicSync()
                    reloadSnapshot(true)
                    emitBanner("登录成功，已同步 ${it.syncedHostCount} 台受控电脑", false)
                }
            }
        }
    }

    /** 注册自建服务器账号并自动完成登录与同步。 */
    fun registerAccount(
        serverUrl: String,
        username: String,
        password: String,
        inviteCode: String?,
    ) {
        val cleanUrl = normalizeServerUrl(serverUrl)
        serverDraftUrl = cleanUrl
        val generation = accountOpGeneration.incrementAndGet()
        val policy = state.value.account.registrationModeFor(cleanUrl)
        if (policy == RegistrationModeUi.CLOSED) {
            state.update {
                it.copy(
                    account = it.account.copy(
                        serverUrl = cleanUrl,
                        probing = false,
                        authenticating = false,
                        errorMessage = RegistrationPolicy.recoveryMessage(
                            RegistrationPolicy.REGISTRATION_CLOSED,
                            "服务端健康探测已声明关闭注册",
                        ),
                        registration = RegistrationPolicyStateUi(
                            normalizedUrl = cleanUrl,
                            mode = RegistrationModeUi.CLOSED,
                            errorCode = RegistrationPolicy.REGISTRATION_CLOSED,
                            generation = generation,
                        ),
                    ),
                )
            }
            return
        }
        if (policy == RegistrationModeUi.INVITE && inviteCode.isNullOrBlank()) {
            state.update { current ->
                val previous = current.account.registration
                val base = if (previous.matches(cleanUrl)) {
                    previous
                } else {
                    RegistrationPolicyStateUi(normalizedUrl = cleanUrl)
                }
                current.copy(
                    account = current.account.copy(
                        serverUrl = cleanUrl,
                        probing = false,
                        authenticating = false,
                        errorMessage = "该服务器要求邀请码，请输入后重试",
                        registration = base.copy(errorCode = null, generation = generation),
                    ),
                )
            }
            return
        }
        val requestInvite = policy.sanitizeInviteCode(inviteCode)
        state.update { current ->
            val previous = current.account.registration
            val base = if (previous.matches(cleanUrl)) {
                previous
            } else {
                RegistrationPolicyStateUi(normalizedUrl = cleanUrl)
            }
            current.copy(
                account = current.account.copy(
                    serverUrl = cleanUrl,
                    probing = false,
                    authenticating = true,
                    errorMessage = null,
                    registration = base.copy(errorCode = null, generation = generation),
                ),
            )
        }
        scope.launch {
            val result = runCatching {
                runtime.registerAccount(cleanUrl, username.trim(), password, requestInvite)
            }
            var applied = false
            state.update { current ->
                if (accountOpGeneration.get() != generation ||
                    normalizeServerUrl(current.account.serverUrl) != cleanUrl
                ) {
                    current
                } else {
                    applied = true
                    result.fold(
                        onSuccess = { snap ->
                            val mapped = snap.toUiAccount(current.account)
                            current.copy(
                                account = mapped.copy(
                                    registration = mapped.registration.copy(
                                        normalizedUrl = cleanUrl,
                                        errorCode = null,
                                        generation = generation,
                                    ),
                                ),
                            )
                        },
                        onFailure = { err ->
                            val errorCode = when (err) {
                                is MobileException.InviteCodeInvalid -> RegistrationPolicy.INVITE_CODE_INVALID
                                is MobileException.RegistrationClosed -> RegistrationPolicy.REGISTRATION_CLOSED
                                else -> null
                            }
                            val detail = readableError(err)
                            val previous = current.account.registration
                            val mode = when (errorCode) {
                                RegistrationPolicy.INVITE_CODE_INVALID -> RegistrationModeUi.INVITE
                                RegistrationPolicy.REGISTRATION_CLOSED -> RegistrationModeUi.CLOSED
                                else -> if (previous.matches(cleanUrl)) previous.mode else RegistrationModeUi.UNKNOWN
                            }
                            current.copy(
                                account = current.account.copy(
                                    authenticating = false,
                                    errorMessage = RegistrationPolicy.recoveryMessage(errorCode, detail),
                                    registration = RegistrationPolicyStateUi(
                                        normalizedUrl = cleanUrl,
                                        mode = mode,
                                        errorCode = errorCode,
                                        generation = generation,
                                    ),
                                ),
                            )
                        },
                    )
                }
            }
            if (applied) {
                result.onSuccess {
                    startPeriodicSync()
                    reloadSnapshot(true)
                    emitBanner("注册并登录成功", false)
                }
            }
        }
    }

    /** 手动拉取最新同账号受控电脑列表。 */
    fun syncAccountDevices() {
        state.update { it.copy(account = it.account.copy(syncing = true, errorMessage = null)) }
        scope.launch {
            runCatching { runtime.syncAccountDevices() }
                .onSuccess {
                    reloadSnapshot(false)
                    emitBanner("已同步最新电脑列表", false)
                }
                .onFailure { err ->
                    state.update { it.copy(account = it.account.copy(syncing = false)) }
                    emitBanner(readableError(err), true)
                }
        }
    }

    /** 退出登录并从服务端解绑本手机免密信任凭证。 */
    fun logoutAccount() {
        scope.launch {
            runCatching { runtime.logoutAccount() }
                .onSuccess {
                    stopPeriodicSync()
                    reloadSnapshot(true)
                    emitBanner("已退出登录并从服务端解绑本机免密信任", false)
                }
                .onFailure { emitBanner(readableError(it), true) }
        }
    }
}
