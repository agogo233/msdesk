// @author kongweiguang
package com.nndesk.mobile.bridge

import com.nndesk.mobile.bridge.RustCoreMappers.readableError
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** 在端点上合并并发请求，先发布可重试的错误，再通知授权层撤销凭据。 */
internal fun refreshDeviceCatalog(
    scope: CoroutineScope,
    state: MutableStateFlow<ConsoleUiState>,
    device: DeviceCardUi,
    fetch: suspend () -> List<RemoteAppItemUi>,
    onFailure: (Throwable) -> Unit,
) {
    val key = device.endpointId.trim().lowercase()
    if (key.isEmpty()) return
    while (true) {
        val current = state.value
        val previous = current.deviceApps[key] ?: DeviceAppsSectionUi()
        if (previous.loading) return
        val reachable = device.reachable(device.ownsSession(current.activeSessionEndpointId))
        val next = if (reachable) previous.copy(loading = true, errorMessage = null)
        else previous.copy(errorMessage = "电脑当前离线，上线后可刷新应用列表")
        if (state.compareAndSet(current, current.copy(deviceApps = current.deviceApps + (key to next)))) {
            if (!reachable) return
            break
        }
    }
    scope.launch {
        val result = runCatching { fetch() }
        state.update { current ->
            val previous = current.deviceApps[key] ?: DeviceAppsSectionUi()
            val next = result.fold(
                onSuccess = { previous.copy(loading = false, hasLoadedOnce = true, remoteApps = it, errorMessage = null) },
                onFailure = { previous.copy(loading = false, errorMessage = readableError(it)) },
            )
            current.copy(deviceApps = current.deviceApps + (key to next))
        }
        result.exceptionOrNull()?.let(onFailure)
    }
}
