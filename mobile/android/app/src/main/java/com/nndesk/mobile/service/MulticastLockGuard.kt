// @author kongweiguang
package com.nndesk.mobile.service

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager

/**
 * Wi-Fi 局域网组播锁（`WifiManager.MulticastLock`）按需生命周期守卫。
 *
 * 严格遵循省电铁律：仅在「远程协助」页前台可见且当前网络具备 Wi-Fi 传输时申请组播锁，
 * 切离页面、关闭局域网发现或应用退至后台时立即幂等释放，绝不常驻耗电。
 */
class MulticastLockGuard(context: Context) {
    private val appContext = context.applicationContext
    private val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private val connectivityManager =
        appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private val lock = Any()
    private var multicastLock: WifiManager.MulticastLock? = null

    /**
     * 返回当前是否正在持有活跃的 Wi-Fi 组播锁。
     */
    val isHeld: Boolean
        get() = synchronized(lock) { multicastLock?.isHeld == true }

    /**
     * 按页面可见性、用户开关与当前 Wi-Fi 连接态同步组播锁持有状态。
     */
    fun updateDesiredState(shouldHold: Boolean): Boolean = synchronized(lock) {
        if (!shouldHold || !isWifiConnected()) {
            releaseInternal()
            return false
        }
        return runCatching {
            val instance = multicastLock ?: wifiManager
                ?.createMulticastLock("nndesk:mdns-lan-discovery")
                ?.also {
                    it.setReferenceCounted(false)
                    multicastLock = it
                }
            if (instance != null && !instance.isHeld) {
                instance.acquire()
            }
            instance?.isHeld == true
        }.getOrDefault(false)
    }

    /**
     * 立即释放已持有的组播锁（退后台或销毁时调用）。
     */
    fun release() = synchronized(lock) {
        releaseInternal()
    }

    /**
     * 查询当前默认活跃网络是否通过 Wi-Fi 承载。
     */
    fun isWifiConnected(): Boolean {
        val cm = connectivityManager ?: return false
        val activeNetwork = cm.activeNetwork ?: return false
        val caps = cm.getNetworkCapabilities(activeNetwork) ?: return false
        return caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
    }

    private fun releaseInternal() {
        runCatching {
            val current = multicastLock
            if (current != null && current.isHeld) {
                current.release()
            }
        }
    }
}
